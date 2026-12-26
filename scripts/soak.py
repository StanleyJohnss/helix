#!/usr/bin/env python3
"""Repeat fixture work in one service and look for growth or lost work.

Series: `pool` keeps ten chats, `new` adds a chat every cycle and `deleted`
also deletes it. Check the remaining data against the retention policy.
`--faults` interrupts the service and its workers in isolated fixtures.
"""
import argparse
from collections import Counter
from contextlib import ExitStack, closing, contextmanager
import ctypes as c
import json
import os
from pathlib import Path
import random
import signal
import socket
import sqlite3
import subprocess
import tempfile
import time
import uuid

import load
from load import LIBPROC, MIB, call, children, usage, wait_for
from recovery import scripted, service, tool

TASKS = 3
IGNORE = "*.log\n*.txt\nstarted\n"
FINAL_REPLY = "Checking " * 50 + "Done."
ENDED = {"completed", "cancelled", "failed"}
QUERY = "return tool('extensions',{op:'call',server:'test',tool:'status'}).text[0]"
FORK = """
    const {fork} = tool('workspace',{op:'fork',action:'create'});
    tool('workspace',{op:'fork',action:'discard',fork});
"""


# A cancelled command may leave a historical result. Nothing should still be active.
OPEN_ROWS = {
    "runs": "status IN ('ready','running','waiting','paused') OR fork_pending",
    "jobs": "status IN ('queued','running','approval')",
    "calls": "status IN ('pending','executing')",
    "requests": "status='pending'",
    "turns": "run IN (SELECT id FROM runs WHERE status='completed')",
    "workspace_edits": "1",
    "questions": "status='open'",
    "approvals": "status IN ('pending','approved')",
    "effects": "status='executing'",
    "hook_runs": "status='running'",
    "scratch_spaces": "run IS NULL AND retired IS NULL",
    "workspace_forks": "pending IS NOT NULL OR discarded IS NULL",
    "workspace_snapshots": "pinned <> 0",
}


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def rows(home, sql, args=()):
    with closing(sqlite3.connect(home / "history.sqlite3", timeout=10)) as db:
        return db.execute(sql, args).fetchall()


def sizes(home):
    """Bytes and files per folder of the service, without the projects."""
    out = {}
    for top in home.iterdir():
        if top.name == "projects":
            continue
        files = [top] if top.is_file() else [p for p in top.rglob("*") if p.is_file()]
        out[top.name] = (len(files), sum(p.stat().st_blocks * 512 for p in files))
    return out


def sample(home, pid):
    descriptors = (c.c_byte * 65536)()
    count = LIBPROC.proc_pidinfo(pid, 1, c.c_uint64(0), descriptors, len(descriptors)) // 8
    task = (c.c_int * 24)()
    length = LIBPROC.proc_pidinfo(pid, 4, c.c_uint64(0), task, c.sizeof(task))
    require(count > 0 and length == c.sizeof(task), "Could not read service resources")
    with closing(sqlite3.connect(home / "history.sqlite3", timeout=10)) as db:
        names = [n for n, in db.execute("SELECT name FROM sqlite_master WHERE type='table'")
                 if not n.startswith("sqlite_")]
        table = {name: db.execute(f'SELECT count(*) FROM "{name}"').fetchone()[0] for name in names}
        pending = {name: db.execute(f"SELECT count(*) FROM {name} WHERE {condition}").fetchone()[0]
                   for name, condition in OPEN_ROWS.items()}
    resources = usage(pid)
    require(resources is not None, "The fixture service disappeared")
    return dict(footprint=resources[9], descriptors=count, threads=task[21],
                children=len(children(pid)), rows=table, pending=pending, disk=sizes(home))


def finished(home, run):
    [(status,)] = rows(home, "SELECT status FROM runs WHERE id=?", [run]) or [("missing",)]
    return status


def settled(home):
    busy = rows(home, """SELECT id FROM runs WHERE status IN ('ready','running','waiting') OR fork_pending
        UNION ALL SELECT id FROM jobs WHERE status IN ('queued','running')
        UNION ALL SELECT id FROM calls WHERE status='executing'
        UNION ALL SELECT id FROM requests WHERE status='pending'""")
    return not busy


def turns(n, name, note="note.md"):
    first = [tool("workspace", op="bash",
                  command=f"echo {name} > {note}; seq 200; echo call-{name} >> calls.log")]
    if n % 10 == 0:
        first.append(tool("workspace", op="code", script=FORK))
    if n % 3 == 0:
        first.append(tool("workspace", op="code", script=QUERY))
    return [first, [tool("workspace", op="bash", background=True,
                         command=f"seq 200; echo job-{name} >> calls.log"),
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
    status = finished(home, run)
    require(status == expected, f"Cycle {n}: expected {expected}, got {status}")
    if expected == "completed":
        errors = rows(home, """SELECT text FROM events WHERE run=? AND kind IN ('result','job')
            AND json_extract(data,'$.status')='failed'""", [run])
        require(not errors, f"Cycle {n}: failed tools {errors}")
    if n % 20 == 1:
        event = rows(home, "SELECT min(id) FROM events WHERE run=? AND kind='user'", [run])[0][0]
        done = idle_call(home, "rewind.apply", thread=thread, event=event, files=True)
        require(done["files"] == ["note.md"] and not done["errors"], f"Rewind failed: {done}")
        idle_call(home, "rewind.undo", id=done["id"])
    if series == "deleted":
        idle_call(home, "thread.delete", thread=thread)


def prepare(home):
    project = call(home, "project.create", name="Soak")
    root = Path(project["path"])
    (root / ".gitignore").write_text(IGNORE)
    fixture = Path(__file__).resolve().parents[1] / "crates/extensions/tests/fixtures/report-mcp"
    options = {"command": "/bin/sh", "args": [str(fixture), "persistent"], "persistent": True}
    (root / ".mcp.json").write_text(json.dumps({"mcpServers": {"test": options}}))
    return project


def regressions(series, initial, current):
    """Bound growth from a fresh service even when --cycles is shorter than one interval."""
    n = current["cycle"]
    errors = []
    # One persistent project MCP process plus its pipes, and Tokio blocking workers.
    for key, allowance in (("descriptors", 4), ("threads", 3), ("children", 1)):
        growth = current[key] - initial[key]
        if growth > allowance:
            errors.append(f"{key} grew by {growth} (budget {allowance})")
    for table, pending in current["pending"].items():
        if pending:
            errors.append(f"{table} has {pending} unfinished rows")
    if series == "deleted":
        # Deleted histories should plateau after allocator and SQLite warm-up.
        if current["footprint"] - initial["footprint"] > 16 * MIB:
            errors.append("Service footprint grew by more than 16 MiB")
        # One scratch allocation and baseline per task. Rewind and undo each
        # take a safety snapshot. A fork can add a base and a discarded row.
        forks = (n + 10) // 20
        retained = dict(receipts=3 * n + n // 4 + 2 * (n // 20), scratch_spaces=n,
                        workspace_snapshots=n + 2 * ((n + 19) // 20) + forks,
                        workspace_forks=forks)
        for table, count in current["rows"].items():
            # FTS5 stores segments and tombstones here until it merges them.
            # Count live documents in message_fts and charge segments to disk.
            if table in ("message_fts_data", "message_fts_idx"):
                continue
            limit = initial["rows"].get(table, 0) + retained.get(table, 0)
            if count > limit:
                errors.append(f"{table} kept {count} rows (budget {limit})")
        # SQLite reuses its WAL after ~1000 pages. Bound that high-water mark
        # separately so its warm-up cannot hide leaked files in a short run.
        def durable(sample):
            return sum(size for name, (_, size) in sample["disk"].items()
                       if name != "history.sqlite3-wal")

        growth = durable(current) - durable(initial)
        limit = MIB + 32 * 1024 * n
        if growth > limit:
            errors.append(f"disk grew by {growth} bytes (budget {limit})")
        if current["disk"].get("history.sqlite3-wal", (0, 0))[1] > 8 * MIB:
            errors.append("SQLite WAL exceeded 8 MiB")
    return errors


def soak(home, series, cycles, every):
    with service(home) as process:
        project, pool = prepare(home), []
        wait_for(lambda: rows(home, "SELECT 1 FROM workspace_maintenance"), "Startup cleanup did not finish")
        initial = dict(cycle=0, **sample(home, process.pid))
        samples = [initial]
        start = time.monotonic()
        for n in range(1, cycles + 1):
            cycle(home, project, n, series, pool)
            if n % every == 0 or n == cycles:
                last = dict(cycle=n, **sample(home, process.pid))
                samples.append(last)
                print(f"{series} {n:5} {last['footprint'] / MIB:6.1f} MiB  "
                      f"{last['descriptors']} fds  {last['threads']} threads  "
                      f"children {last['children']}  {time.monotonic() - start:.0f} s", flush=True)
                errors = regressions(series, initial, last)
                require(not errors, f"{series} cycle {n}: " + "; ".join(errors))
    report(samples)


def report(samples):
    first, last = samples[min(len(samples) // 2, len(samples) - 2)], samples[-1]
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


def answers(home):
    try:
        return call(home, "snapshot", draft=True, windowed=True).get("fixture") is True
    except (FileNotFoundError, ConnectionRefusedError):
        return False


@contextmanager
def crash(home, **env):
    """Kill only the service this context started, before releasing any barrier."""
    process = load.launch(home, "helix-service", **env)

    def ready():
        require(process.poll() is None, "Fixture service did not start")
        return answers(home)

    try:
        wait_for(ready, "Isolated service unavailable")
        yield
    finally:
        before = tree(process.pid)
        process.kill()
        status = process.wait(timeout=10)
        wait_for(lambda: not alive(before), "A process outlived the service", 15)
    require(status == -signal.SIGKILL, f"Unexpected service exit: {status}")


def snapshots(home):
    return dict(rows(home, "SELECT id,tree FROM workspace_snapshots"))


def verify(home, root, expected, saved, safety=None):
    """Check durable data as well as SQLite's references to private Git objects."""
    for name, content in {".gitignore": IGNORE, **expected}.items():
        require((root / name).read_text() == content, f"Unexpected contents of {name}")
    for check in ("quick_check", "integrity_check", "foreign_key_check"):
        result = rows(home, f"PRAGMA {check}")
        require(result == ([] if check == "foreign_key_check" else [("ok",)]), f"{check}: {result}")
    [repo] = (home / "workspaces").glob("*.git")

    def git(*args):
        return subprocess.check_output(["/usr/bin/git", "--git-dir", repo, *args],
                                       cwd=home, text=True, stderr=subprocess.PIPE)

    current = snapshots(home)
    require(current and saved.items() <= current.items(), "A saved snapshot changed or disappeared")
    refs = git("for-each-ref", "--format=%(refname:strip=2) %(objectname) %(objecttype)", "refs/helix")
    trees = {name: oid for name, oid, kind in map(str.split, refs.splitlines()) if kind == "tree"}
    require(current.items() <= trees.items(), "A snapshot is missing its Git tree")
    git("fsck", "--full", "--no-dangling", "--no-progress")
    if safety:
        tree_id, files = safety
        for name, content in files.items():
            require(git("cat-file", "blob", f"{tree_id}:{name}") == content, "Wrong safety snapshot")


def completed(home, run):
    wait_for(lambda: finished(home, run) in ENDED and settled(home), f"Run {run} did not finish")
    status = finished(home, run)
    require(status == "completed", f"Run {run} ended as {status}")


def worker_kill(home):
    with service(home) as process:
        project = prepare(home)
        root = Path(project["path"])
        marker = root / "worker.pid"
        script = 'echo started >> calls.log; echo "$PPID" > worker.pid; exec sleep 60'
        _, run = scripted(home, project["id"], [
            tool("workspace", op="bash", command=script, background=True),
            tool("wait", **{"for": "job"})],
            [tool("workspace", op="bash", command="echo resumed >> calls.log")], ["Done."])
        wait_for(lambda: marker.exists() and marker.stat().st_size and finished(home, run) == "waiting",
                 "Worker did not start")
        saved = snapshots(home)
        pid = int(marker.read_text())
        executable = c.create_string_buffer(4096)
        helper = (load.BINARIES or load.BUNDLE / "Contents/MacOS") / "helix-worker"
        require(pid in children(process.pid)
                and LIBPROC.proc_pidpath(pid, executable, len(executable)) > 0
                and Path(os.fsdecode(executable.value)).samefile(helper), "Not the fixture worker")
        spawned = tree(pid)
        os.kill(pid, signal.SIGKILL)
        wait_for(lambda: not alive(spawned), "Worker left descendants alive", 15)
        completed(home, run)
        require(process.poll() is None and answers(home), "Worker kill stopped the service")
        result = rows(home, "SELECT status,result FROM jobs WHERE run=?", [run])
        require(len(result) == 1 and result[0][0] == "failed"
                and json.loads(result[0][1])["signal"] == signal.SIGKILL,
                "The service lost the worker failure")
        verify(home, root, {"calls.log": "started\nresumed\n"}, saved)
    print("Worker killed, service stayed up and ran the next command once", flush=True)


def migration_kill(home):
    with service(home):
        project = prepare(home)
        root = Path(project["path"])
        (root / "note.md").write_text("original\n")
        _, run = scripted(home, project["id"], [
            tool("workspace", op="bash", command="echo saved > note.md")], ["Saved."])
        completed(home, run)
    saved = snapshots(home)
    version = rows(home, "PRAGMA user_version")
    history = rows(home, "SELECT id,kind,text FROM events ORDER BY id")
    # The experimental v7 workspace schema had snapshots but no settings
    # or approvals. Reconstruct it only in this closed, disposable database.
    with closing(sqlite3.connect(home / "history.sqlite3")) as db:
        # Undo migration 10 as well. Its indexes and stream journal did
        # not exist yet, and edit cursors were persistent until version 9.
        db.executescript("""
            BEGIN;
            DROP TRIGGER index_message;
            DROP TRIGGER replace_message;
            DROP TRIGGER forget_message;
            DROP VIEW searchable;
            DROP TABLE message_fts;
            DROP TABLE stream_chunks;
            DROP INDEX message_nul;
            DROP INDEX questions_by_run;
            DROP INDEX unfinished_messages;
            DROP INDEX unfinished_searches;
            DROP INDEX memory_event;
            DROP INDEX requests_started;
            DROP INDEX memory_age;
            DROP INDEX threads_project;
            DROP INDEX runs_root;
            DROP INDEX runs_ended;
            DROP INDEX forks_run;
            DROP INDEX forks_agent;
            DROP INDEX effects_run;
            DROP INDEX artifacts_run;
            CREATE TABLE event_edits(
                event INTEGER PRIMARY KEY REFERENCES events(id) ON DELETE CASCADE,
                cursor INTEGER NOT NULL
            );
            CREATE INDEX event_cursor ON event_edits(cursor);
            CREATE TRIGGER record_edit AFTER UPDATE OF text, kind, data ON events
            BEGIN
                INSERT OR REPLACE INTO event_edits VALUES(new.id,-1);
            END;
            DROP TABLE service_settings;
            DROP TABLE approvals;
            DROP TABLE audit;
            PRAGMA user_version=7;
            COMMIT;
        """)
    # A replacement process exposes a snapshot but cannot commit migrations
    # before the UI acknowledges health. No UI or installer is started here.
    with crash(home, HELIX_UPDATE_PENDING="1"):
        require(rows(home, "PRAGMA user_version") == [(7,)], "Migration committed prematurely")
    require(rows(home, "PRAGMA user_version") == [(7,)], "Migration did not roll back")
    require(rows(home, "SELECT name FROM sqlite_master WHERE name IN ('record_edit','message_fts')")
            == [("record_edit",)], "Rollback left a partial search migration")
    with service(home):
        require(rows(home, "PRAGMA user_version") == version, "Migration did not finish")
        require(rows(home, "SELECT protected FROM service_settings") == [(1,)],
                "Lost the v7 settings default")
        require(rows(home, "SELECT id,kind,text FROM events ORDER BY id") == history, "History changed")
        require(not rows(home, "SELECT id FROM searchable EXCEPT SELECT rowid FROM message_fts"),
                "Migrated messages are missing from search")
        verify(home, root, {"note.md": "saved\n"}, saved)
    print("Killed an open migration, checked rollback and migrated v7 workspace data", flush=True)


def transfer_kill(home, rewind):
    operation = "rewind.apply" if rewind else "fork apply"
    original = {"a": "one\n", "b": "two\n"}
    edited = {"a": "ONE\n", "b": "TWO\n"}
    with service(home):
        project = prepare(home)
        root = Path(project["path"])
        for name, contents in original.items():
            (root / name).write_text(contents)
        change = (tool("workspace", op="bash", command="echo ONE > a; echo TWO > b") if rewind
                  else tool("workspace", op="fork", action="create"))
        thread, run = scripted(home, project["id"], [change], ["Ready."])
        completed(home, run)
        if rewind:
            [(event,)] = rows(home, "SELECT id FROM events WHERE run=? AND kind='user'", [run])
        else:
            [(fork,)] = rows(home, "SELECT id FROM workspace_forks WHERE run=?", [run])
            clone = home / "forks.noindex" / fork / "workspace"
            for name, contents in edited.items():
                (clone / name).write_text(contents)
    # Keep the client and the first-write barrier open until SIGKILL. Waiting
    # for a file or a fixed delay can miss the entire transfer on fast disks.
    address = str(home / "first-write.sock")
    with ExitStack() as sockets:
        listener = sockets.enter_context(socket.socket(socket.AF_UNIX))
        listener.bind(address)
        listener.listen(1)
        listener.settimeout(15)
        with crash(home, HELIX_SOAK_TRANSFER=address):
            if rewind:
                client = sockets.enter_context(socket.socket(socket.AF_UNIX))
                client.connect(str(home / "control.sock"))
                request = dict(id=str(uuid.uuid4()), cmd="rewind.apply",
                               args=dict(thread=thread, event=event, files=True))
                client.sendall(json.dumps(request).encode() + b"\n")
            else:
                action = tool("workspace", op="fork", action="apply", fork=fork)
                _, run = scripted(home, project["id"], [action], ["Checked."])
            try:
                sockets.enter_context(listener.accept()[0])
            except socket.timeout as error:
                raise RuntimeError(f"{operation} missed the first write. Rebuild the fixture.") from error
    saved = snapshots(home)
    before, after = (edited, original) if rewind else (original, edited)
    partial = {name: (root / name).read_text() for name in before}
    require(partial in (dict(before, a=after["a"]), dict(before, b=after["b"])),
            f"{operation} was not interrupted between two intact writes")
    [(safety, tree_id)] = rows(home, "SELECT id,tree FROM workspace_snapshots WHERE kind='safety'")
    with service(home):
        completed(home, run)
        verify(home, root, partial, saved, safety=(tree_id, before))
        if rewind:
            record = call(home, "snapshot", thread=thread)["rewind"]
            undo = idle_call(home, "rewind.undo", id=record["id"])
            require(not undo["conflicts"] and call(home, "run.thread", run=run)["thread"] == thread,
                    "Undo did not restore the original chat")
        else:
            require(rows(home, "SELECT status FROM calls WHERE run=?", [run]) == [("unknown",)],
                    "The interrupted fork apply was not recorded as uncertain")
            for name, content in edited.items():
                require((clone / name).read_text() == content, "Fork content changed")
            restore = tool("workspace", op="snapshot", action="restore", id=safety)
            _, restored = scripted(home, project["id"], [restore], ["Restored."])
            completed(home, restored)
        verify(home, root, before, saved)
    print(f"Killed {operation} after the first write and restored both files", flush=True)


def fault_turns(n, task, phase):
    script = turns(n, f"{n}-{task}", f"note-{task}.md")
    # Finish any Code Mode calls first. Recovery intentionally skips calls
    # that depended on the outcome of an interrupted foreground command.
    if phase == "call":
        foreground = script[0].pop(0)
        foreground["args"]["command"] += "; exec sleep 60"
        script[0].append(foreground)
    elif phase == "job":
        script[1][0]["args"]["command"] += "; exec sleep 60"
    elif phase == "start":
        summary = dict(type="summary_text", text="Preparing " * 50)
        script[0].insert(0, dict(type="reasoning", summary=[summary]))
    else:
        script[-1] = [FINAL_REPLY]
    return script


def await_phase(home, root, n, phase, pick):
    # Never require replay of an uncertain operation. Interrupt the live
    # process after its intended writes and before it can return a result.
    if phase != "start":
        prefix = "call" if phase == "call" else "job"
        markers = {f"{prefix}-{n}-{task}" for task in range(TASKS)}
        log = root / "calls.log"
        wait_for(lambda: log.exists() and markers <= set(log.read_text().split()),
                 f"Kill {n}: missing {prefix} writes")
    if phase in ("call", "job"):
        delay = pick.uniform(0.45, 1.25)
    else:
        stage = "thinking" if phase == "start" else "streaming"
        wait_for(lambda: rows(home, "SELECT 1 FROM requests WHERE stage=? AND status='pending'",
                              [stage]), f"Kill {n}: missed {stage}")
        delay = pick.uniform(0, 0.35)
    if n <= 4:
        print(f"Service kill {n} during {phase}, delay {delay:.3f} s", flush=True)
    time.sleep(delay)


def check_outcomes(home, runs, phase):
    # Only the killed operations may be uncertain. A fixture can answer
    # "Done." even after a tool error, so check both the ledger and files.
    batch = [json.dumps(runs)]
    jobs = rows(home, "SELECT run,status FROM jobs WHERE run IN (SELECT value FROM json_each(?))", batch)
    status = "interrupted" if phase == "job" else "completed"
    require(sorted(jobs) == sorted((run, status) for run in runs), f"Unexpected job outcomes: {jobs}")
    calls = rows(home, """SELECT run,status FROM calls WHERE status<>'done'
        AND run IN (SELECT value FROM json_each(?))""", batch)
    uncertain = sorted((run, "unknown") for run in runs) if phase == "call" else []
    require(sorted(calls) == uncertain, f"Unexpected command outcomes: {calls}")
    failures = rows(home, """SELECT run,text FROM events WHERE kind='result'
        AND json_extract(data,'$.status')='failed' AND json_extract(data,'$.incomplete') IS NOT 1
        AND run IN (SELECT value FROM json_each(?))""", batch)
    require(not failures, f"Tool failed before it finished the planned work: {failures}")
    replies = rows(home, """SELECT run,text FROM events WHERE kind='assistant'
        AND run IN (SELECT value FROM json_each(?))""", batch)
    expected = FINAL_REPLY if phase == "reply" else "Done."
    require(sorted(replies) == sorted((run, expected) for run in runs), "Partial, missing or repeated reply")
    if phase in ("start", "reply"):
        interrupted = rows(home, """SELECT run FROM requests WHERE status='interrupted'
            AND run IN (SELECT value FROM json_each(?))""", batch)
        require(interrupted, f"Missed the {phase} interruption")


def service_kills(home, cycles, seed):
    print(f"Testing {cycles} service kills with seed {seed}", flush=True)
    pick = random.Random(seed)
    accepted, expected = {}, Counter()
    with service(home):
        project = prepare(home)
        root = Path(project["path"])
        (root / "keep").write_text("unchanged\n")
    for n in range(1, cycles + 1):
        phase = ("job", "reply", "call", "start")[(n - 1) % 4]
        runs = []
        with crash(home):
            for task in range(TASKS):
                script = fault_turns(n, task, phase)
                _, run = scripted(home, project["id"], *script)
                runs.append(run)
                accepted[run] = "completed"
                expected.update([f"call-{n}-{task}", f"job-{n}-{task}"])
            await_phase(home, root, n, phase, pick)
            saved = snapshots(home)
        with service(home):
            wait_for(lambda: settled(home), f"Work stays open after kill {n}")
            states = dict(rows(home, "SELECT id,status FROM runs"))
            require(states == accepted,
                    f"Kill {n}: expected {len(accepted)} completions, got {Counter(states.values())}")
            check_outcomes(home, runs, phase)
            actual = Counter((root / "calls.log").read_text().split())
            require(actual == expected, f"Kill {n}: missing {expected - actual}, unexpected {actual - expected}")
            if n % 3 == 0:
                sent = (root / "calls.txt").read_text().splitlines()
                require(len(sent) == TASKS * (n // 3), f"Kill {n}: missing or repeated MCP call")
            if n % 10 == 0:
                forks = rows(home, "SELECT discarded FROM workspace_forks")
                require(len(forks) == TASKS * (n // 10) and all(at for at, in forks),
                        f"Kill {n}: missing, repeated or unfinished fork")
            files = {f"note-{task}.md": f"{n}-{task}\n" for task in range(TASKS)}
            verify(home, root, dict(files, keep="unchanged\n"), saved)
        if n % 10 == 0:
            print(f"{n} service kills: {Counter(states.values())}", flush=True)
    print(f"{cycles} seeded kills, {len(accepted)} completed runs, {sum(expected.values())} commands verified once")


def faults(home, cycles, seed):
    for name in ("worker", "migration", "rewind", "fork", "service"):
        (home / name).mkdir(mode=0o700)
    worker_kill(home / "worker")
    migration_kill(home / "migration")
    transfer_kill(home / "rewind", rewind=True)
    transfer_kill(home / "fork", rewind=False)
    service_kills(home / "service", cycles, seed)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--series", choices=("pool", "new", "deleted"), default="deleted")
    parser.add_argument("--cycles", type=int, default=500)
    parser.add_argument("--sample-every", type=int, default=50)
    parser.add_argument("--faults", action="store_true",
                        help="run four targeted kills plus --cycles seeded kills, four phases per group")
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--binaries", type=Path, help="folder with helix-service and helix-worker")
    options = parser.parse_args()
    if options.cycles < 1 or options.sample_every < 1:
        parser.error("--cycles and --sample-every must be positive")
    if options.binaries:
        load.BINARIES = options.binaries.resolve()
    with tempfile.TemporaryDirectory(prefix="helix-soak-", dir="/tmp") as directory:
        home = Path(directory).resolve()
        if options.faults:
            faults(home, options.cycles, options.seed)
        else:
            soak(home, options.series, options.cycles, options.sample_every)
