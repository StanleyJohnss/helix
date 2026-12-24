#!/usr/bin/env python3
"""Repeat fixture work in one service and look for growth or lost work.

Series: `pool` keeps ten chats, `new` adds a chat every cycle and `deleted`
also deletes it, so growth left in `deleted` is a leak. `--faults` kills the
service at random moments instead and checks what it recovers.
"""
import argparse
from collections import Counter
from contextlib import closing
import ctypes as c
import json
from pathlib import Path
import random
import signal
import sqlite3
import tempfile
import time

import load
from load import LIBPROC, MIB, call, children, usage, wait_for
from recovery import service, tool

TASKS = 3
ENDED = {"completed", "cancelled", "failed"}
QUERY = "return tool('extensions',{op:'call',server:'test',tool:'status'}).text[0]"
FORK = """
    const {fork} = tool('workspace',{op:'fork',action:'create'});
    tool('workspace',{op:'fork',action:'discard',fork});
"""


def rows(home, sql, args=()):
    with closing(sqlite3.connect(home / "history.sqlite3", timeout=10)) as db:
        return db.execute(sql, args).fetchall()


def sizes(home):
    """Bytes and files per folder of the service, without the projects."""
    out = {}
    for top in home.iterdir():
        files = [top] if top.is_file() else [p for p in top.rglob("*") if p.is_file()]
        if top.name != "projects":
            out[top.name] = (len(files), sum(p.stat().st_blocks * 512 for p in files))
    return out


def sample(home, pid):
    descriptors = (c.c_byte * 65536)()
    count = LIBPROC.proc_pidinfo(pid, 1, c.c_uint64(0), descriptors, len(descriptors)) // 8
    task = (c.c_int * 24)()
    LIBPROC.proc_pidinfo(pid, 4, c.c_uint64(0), task, c.sizeof(task))
    with closing(sqlite3.connect(home / "history.sqlite3", timeout=10)) as db:
        names = [n for n, in db.execute("SELECT name FROM sqlite_master WHERE type='table'")
                 if not n.startswith("sqlite_")]
        table = {}
        for name in names:
            try:
                table[name] = db.execute(f'SELECT count(*) FROM "{name}"').fetchone()[0]
            except sqlite3.OperationalError:
                pass  # a module only the service has
    return dict(footprint=usage(pid)[9], descriptors=count, threads=task[21],
                children=len(children(pid)), rows=table, disk=sizes(home))


def finished(home, run):
    [(status,)] = rows(home, "SELECT status FROM runs WHERE id=?", [run]) or [("missing",)]
    return status


def settled(home):
    busy = rows(home, """SELECT id FROM runs WHERE status IN ('ready','running','waiting')
        UNION ALL SELECT id FROM jobs WHERE status IN ('queued','running')""")
    return not busy


def turns(n, name):
    first = [tool("workspace", op="bash", command=f"echo call-{name} >> calls.log; echo {name} > note.md; seq 200")]
    if n % 10 == 0:
        first.append(tool("workspace", op="code", script=FORK))
    if n % 3 == 0:
        first.append(tool("workspace", op="code", script=QUERY))
    return [first, [tool("workspace", op="bash", background=True,
                         command=f"echo job-{name} >> calls.log; seq 200"),
                    tool("wait", **{"for": "job"})], ["Done."]]


def idle_call(home, command, **args):
    """Repeat a command while the ended task still releases its processes."""
    reply = []

    def accepted():
        try:
            reply.append(call(home, command, **args))
        except RuntimeError as error:
            if "Stop active work" not in str(error):
                raise
        return reply

    wait_for(accepted, "The chat stays busy")
    return reply[0]


def cycle(home, project, n, series, pool):
    if series == "pool" and len(pool) == 10:
        thread = pool[n % 10]
    else:
        thread = call(home, "thread.create", project=project["id"])["id"]
        pool.append(thread)
    script = turns(n, n)
    if n % 4 == 0:
        script = [[tool("workspace", op="bash", command="touch started; exec sleep 60")]]
    started = Path(project["path"], "started")
    started.unlink(missing_ok=True)
    run = call(home, "send", thread=thread, text="fixture:" + json.dumps(script))["run"]
    if n % 4 == 0:
        wait_for(started.exists, "The command did not start")
        if n % 5 == 0:
            [(revision, account)] = rows(home, "SELECT revision,account FROM runs WHERE id=?", [run])
            owner = dict(run=run, revision=revision, account=account)
            queued = call(home, "followup.queue", text="Later", **owner)
            call(home, "followup.retract", id=queued["id"], **owner)
        call(home, "cancel", run=run)
    wait_for(lambda: finished(home, run) in ENDED and settled(home), f"Cycle {n} did not end")
    expected = "cancelled" if n % 4 == 0 else "completed"
    assert finished(home, run) == expected, (n, finished(home, run))
    if n % 20 == 1:
        event = rows(home, "SELECT min(id) FROM events WHERE run=? AND kind='user'", [run])[0][0]
        done = idle_call(home, "rewind.apply", thread=thread, event=event, files=True)
        assert done["files"] == ["note.md"] and not done["errors"], done
        idle_call(home, "rewind.undo", id=done["id"])
    if series == "deleted":
        idle_call(home, "thread.delete", thread=thread)


def prepare(home, mcp=True):
    project = call(home, "project.create", name="Soak")
    root = Path(project["path"])
    (root / ".gitignore").write_text("*.log\n*.txt\nstarted\n")
    fixture = Path(__file__).resolve().parents[1] / "crates/extensions/tests/fixtures/report-mcp"
    options = {"command": "/bin/sh", "args": [str(fixture), "persistent"], "persistent": True}
    (root / ".mcp.json").write_text(json.dumps({"mcpServers": {"test": options}}))
    return project


def soak(home, series, cycles, every):
    with service(home) as process:
        project, pool, samples = prepare(home), [], []
        start = time.monotonic()
        for n in range(1, cycles + 1):
            cycle(home, project, n, series, pool)
            if n % every == 0:
                time.sleep(0.5)
                samples.append(dict(cycle=n, **sample(home, process.pid)))
                last = samples[-1]
                print(f"{series} {n:5} {last['footprint'] / MIB:6.1f} MiB  "
                      f"{last['descriptors']} fds  {last['threads']} threads  "
                      f"{last['children']} children  {time.monotonic() - start:.0f} s", flush=True)
    report(samples)


def report(samples):
    half = samples[len(samples) // 2:]
    if len(half) < 2:
        return
    first, last = half[0], half[-1]
    span = last["cycle"] - first["cycle"]
    print(f"Growth per cycle from cycle {first['cycle']} to {last['cycle']}:")
    print(f"  footprint {(last['footprint'] - first['footprint']) / span / 1024:.2f} KiB")
    for name in sorted(last["rows"]):
        change = last["rows"][name] - first["rows"].get(name, 0)
        if change:
            print(f"  rows {name} {change / span:.2f}")
    for name in sorted(last["disk"]):
        files, size = (b - a for a, b in zip(first["disk"].get(name, (0, 0)), last["disk"][name]))
        if files or size:
            print(f"  disk {name} {files / span:.2f} files {size / span / 1024:.2f} KiB")


def alive(processes):
    return [p for p, birth in processes if (u := usage(p)) is not None and u[10] == birth]


def tree(pid):
    found, todo = set(), [pid]
    while todo:
        pid = todo.pop()
        if (u := usage(pid)) is not None:
            found.add((pid, u[10]))
            todo.extend(children(pid))
    return found


def faults(home, cycles, seed):
    pick, accepted = random.Random(seed), set()
    with service(home):
        project = prepare(home)
    for n in range(1, cycles + 1):
        process = load.launch(home, "helix-service")
        try:
            wait_for(lambda: answers(home), "Isolated service unavailable")
            for task in range(TASKS):
                script = "fixture:" + json.dumps(turns(n, f"{n}-{task}"))
                thread = call(home, "thread.create", project=project["id"])["id"]
                accepted.add(call(home, "send", thread=thread, text=script)["run"])
            time.sleep(pick.uniform(0, 0.4))
            before = tree(process.pid)
        finally:
            process.kill()
            process.wait()
        wait_for(lambda: not alive(before), "A process outlived the service", 15)
        with service(home):
            wait_for(lambda: settled(home), f"Work stays open after kill {n}")
            assert rows(home, "PRAGMA integrity_check") == [("ok",)]
            assert not rows(home, "PRAGMA foreign_key_check")
            states = dict(rows(home, "SELECT id,status FROM runs"))
            open_runs = [r for r in accepted if states.get(r) not in ENDED]
            assert not open_runs, (n, [states.get(r) for r in open_runs])
        if n % 10 == 0:
            print(f"{n} kills: {Counter(states.values())}", flush=True)
    log = Counter(Path(project["path"], "calls.log").read_text().split())
    repeated = {name: count for name, count in log.items() if count > 1}
    assert not repeated, repeated
    print(f"{cycles} kills, {len(accepted)} accepted tasks: none lost, no command repeated")


def answers(home):
    try:
        return call(home, "snapshot", draft=True, windowed=True).get("fixture") is True
    except (FileNotFoundError, ConnectionRefusedError):
        return False


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--series", choices=("pool", "new", "deleted"), default="deleted")
    parser.add_argument("--cycles", type=int, default=500)
    parser.add_argument("--sample-every", type=int, default=50)
    parser.add_argument("--faults", action="store_true")
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--binaries", type=Path, help="folder with helix-service and helix-worker")
    options = parser.parse_args()
    if options.binaries:
        load.BINARIES = options.binaries.resolve()
    with tempfile.TemporaryDirectory(prefix="helix-soak-", dir="/tmp") as directory:
        home = Path(directory).resolve()
        if options.faults:
            faults(home, options.cycles, options.seed)
        else:
            soak(home, options.series, options.cycles, options.sample_every)
