#!/usr/bin/env python3
"""Measure the fixture service on seeded histories of any size. See docs/load.md.

Rows go straight into a closed, disposable database. Every measurement then
uses normal IPC, so two builds can be compared with the same commands."""
import argparse
from contextlib import closing, contextmanager
import ctypes as c
import json
import math
import os
from pathlib import Path
import socket
import sqlite3
import statistics
import subprocess
import tempfile
import time
import uuid

from load import LIBC, LIBPROC, MIB, wait_for
from load_baseline import Baseline, parse_args

BUNDLE = Path(__file__).resolve().parents[1] / "dist/.fixture.noindex/Helix Fixture.app"


def chat(i):
    return str(uuid.UUID(int=i + 1))


def rusage(pid):
    # sys/resource.h rusage_info_v6: a 16-byte UUID, then 64-bit counters.
    raw = (c.c_uint64 * 64)()
    if LIBPROC.proc_pid_rusage(pid, 6, c.byref(raw)):
        raise RuntimeError("The service is not running")
    base = (c.c_uint32 * 2)()
    LIBC.mach_timebase_info(c.byref(base))
    v = raw[2:]
    return dict(cpu=(v[0] + v[1]) * base[0] / base[1] / 1e9, wakeups=v[2] + v[3],
                footprint=v[7], read=v[16], written=v[17], peak=v[28], energy=v[40] / 1e6)


def exchange(home, cmd, **args):
    """Return the parsed reply, its size on the wire and the time to receive it."""
    start = time.perf_counter()
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sock:
        sock.settimeout(120)
        sock.connect(str(home / "control.sock"))
        sock.sendall(json.dumps(dict(id=str(uuid.uuid4()), cmd=cmd, args=args)).encode() + b"\n")
        data = bytearray()
        while not data.endswith(b"\n"):
            part = sock.recv(1 << 20)
            if not part:
                raise RuntimeError("The service closed the connection")
            data += part
    elapsed = 1000 * (time.perf_counter() - start)
    reply = json.loads(data)
    if reply.get("ok") is not True:
        raise RuntimeError(f"{cmd} failed: {reply.get('error')}")
    return reply["data"], len(data), elapsed


@contextmanager
def service(home, bundle, timings=None):
    env = dict(HELIX_HOME=str(home), HELIX_FIXTURE="1", HOME=str(home),
               PATH="/usr/bin:/bin:/usr/sbin:/sbin", LANG="en_US.UTF-8")
    start = time.perf_counter()
    process = subprocess.Popen([Path(bundle) / "Contents/MacOS/helix-service"], cwd=home, env=env,
                               stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)
    try:
        while True:
            try:
                _, size, _ = exchange(home, "snapshot", windowed=True)
                break
            except (FileNotFoundError, ConnectionRefusedError):
                if process.poll() is not None:
                    raise RuntimeError("The service exited before startup")
                time.sleep(0.001)
        if timings is not None:
            timings.append(1000 * (time.perf_counter() - start))
        yield process
        exchange(home, "stop")
        process.wait(timeout=30)
    finally:
        if process.poll() is None:
            process.kill()
            process.wait()


def seed(home, bundle, chats, projects, events, single):
    with service(home, bundle):
        pass
    root = home / "seeded"
    root.mkdir()
    # One chat holds every event, or each chat has an equal share.
    per_run = 100
    runs = max(chats, events // per_run)
    with closing(sqlite3.connect(home / "history.sqlite3")) as db, db:
        db.execute("PRAGMA synchronous=OFF")
        db.executemany("INSERT INTO projects(id,name,path,created) VALUES(?,?,?,?)",
                       ((f"p{i}", f"Project {i}", str(root / f"p{i}"), i) for i in range(projects)))
        db.executemany("INSERT INTO threads(id,project,title,updated) VALUES(?,?,?,?)",
                       ((chat(i), f"p{i % projects}" if projects and i % 3 else None,
                         f"Investigate the settings window, part {i}", 1_700_000_000 + i) for i in range(chats)))
        db.executemany("""INSERT INTO runs(id,thread,parent,root_run,cwd,account,mode,grants,status,started,ended,budget,instructions)
                          VALUES(?,?,NULL,?,?,'fixture','local','[]','completed',1,2,10,'')""",
                       ((f"r{i}", chat(chats - 1 if single and i >= chats else i % chats), f"r{i}", str(root))
                        for i in range(runs)))
        db.execute("""
            WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<?1)
            INSERT INTO events(run,kind,at,revision,text,data)
            SELECT id,CASE x WHEN 1 THEN 'user' WHEN ?1 THEN 'assistant' WHEN 2 THEN 'status' ELSE 'commentary' END,
                1,1,'Sample event '||x||' '||hex(randomblob(40)),'{}'
            FROM runs CROSS JOIN n""", (max(2, events // runs),))
        db.executescript("""
            INSERT INTO requests(id,run,revision,kind,started_ms,status,input,output,cached)
            SELECT 'q'||id,run,1,'model',id,'completed',100,10,50 FROM events WHERE id%10=0;
            INSERT INTO jobs(id,run,revision,args,status,started)
            SELECT 'j'||id,run,1,'{"op":"bash"}','completed',1 FROM events WHERE id%20=0;
            INSERT INTO calls(id,run,turn,call_id,name,args,revision,status,result)
            SELECT 'c'||id,run,'x'||id,'c'||id,'workspace','{"op":"bash"}',1,'completed','{}' FROM events WHERE id%20=0;
            INSERT INTO inbox(run,source,kind,payload,consumed) SELECT run,id,'job','{}',1 FROM jobs;
            INSERT INTO questions(id,run,revision,items,status,answers)
            SELECT 'a'||rowid,id,1,'[{"id":"x","title":"Choose"}]','answered','{"x":"Yes"}' FROM runs WHERE rowid%5=0;
            INSERT INTO memory_blocks(id,project,thread,run,event_key,kind,label,items,bytes,digest,binary,redacted)
            SELECT 'm'||e.id,'chat:'||r.thread,r.thread,e.run,'e'||e.id,'exchange','Output',
                '["'||hex(randomblob(200))||'"]',400,'0',0,0 FROM events e JOIN runs r ON r.id=e.run WHERE e.id%10=0;
        """)
        assert db.execute("PRAGMA foreign_key_check").fetchone() is None
    # The first start registers the seeded evidence for replay, once.
    with service(home, bundle):
        pass
    with closing(sqlite3.connect(home / "history.sqlite3")) as db:
        db.execute("PRAGMA wal_checkpoint(TRUNCATE)")


def summary(values):
    values = sorted(values)
    at = lambda q: values[math.ceil(q * len(values)) - 1]  # nearest rank
    return dict(median=round(statistics.median(values), 2), p95=round(at(.95), 2),
                p99=round(at(.99), 2), max=round(values[-1], 2), n=len(values))


def measure(home, bundle, chats, repeat, idle):
    result, start = {}, []
    for _ in range(3):
        with service(home, bundle, start):
            pass
    result["service_start_ms"] = summary(start)
    with service(home, bundle) as process:
        busiest = chat(chats - 1)
        window = dict(windowed=True)

        def phase(name, call):
            before, times, sizes = rusage(process.pid), [], []
            for i in range(repeat):
                times_size = call(i)
                times.append(times_size[1])
                sizes.append(times_size[0])
            after = rusage(process.pid)
            result[name] = dict(ms=summary(times), bytes=int(statistics.median(sizes)),
                                cpu_ms=round(1000 * (after["cpu"] - before["cpu"]) / repeat, 2))

        phase("open_chat", lambda i: exchange(home, "snapshot", thread=busiest, **window)[1:])
        # The interface keeps its lists when it opens another chat.
        known = exchange(home, "snapshot", thread=busiest, **window)[0]["cursor"]
        phase("switch_chat", lambda i: exchange(home, "snapshot", thread=chat(i * 7 % chats),
                                                lists_after=known, **window)[1:])
        state = exchange(home, "snapshot", thread=busiest, **window)[0]
        cursor, last = state["cursor"], state["events"][-1]["id"]
        phase("unchanged", lambda i: exchange(home, "snapshot", thread=busiest, cursor=cursor, **window)[1:])

        def update(i):
            nonlocal cursor
            exchange(home, "thread.rename", thread=busiest, title=f"Trial {i}")
            # An older service ignores fields it does not know.
            page, size, ms = exchange(home, "snapshot", thread=busiest, cursor=cursor, after_event=last,
                                      run_deltas=True, lists_after=cursor, **window)
            cursor = page["cursor"]
            assert any(t["title"] == f"Trial {i}" for t in page["threads"])
            return size, ms
        phase("one_change", update)
        first = state["events"][0]["id"]
        phase("earlier_page", lambda i: exchange(home, "history.before", thread=busiest, before=first)[1:])
        if idle:
            time.sleep(2)
            before = rusage(process.pid)
            time.sleep(idle)
            after = rusage(process.pid)
            result["idle"] = dict(wakeups_per_min=round((after["wakeups"] - before["wakeups"]) * 60 / idle, 1),
                                  cpu_ms_per_min=round((after["cpu"] - before["cpu"]) * 60_000 / idle, 2),
                                  energy_mj_per_min=round((after["energy"] - before["energy"]) * 60 / idle, 2))
        usage = rusage(process.pid)
        result["footprint_mib"] = round(usage["footprint"] / MIB, 1)
        result["peak_mib"] = round(usage["peak"] / MIB, 1)
    result["database_mib"] = round((home / "history.sqlite3").stat().st_size / MIB, 1)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--bundle", nargs="+", default=[str(BUNDLE)], help="fixture bundles to compare")
    parser.add_argument("--chats", type=int, default=1000)
    parser.add_argument("--projects", type=int, default=20)
    parser.add_argument("--events", type=int, default=100_000)
    parser.add_argument("--single", action="store_true", help="put the events beyond one task per chat in one chat")
    parser.add_argument("--repeat", type=int, default=30)
    parser.add_argument("--pairs", type=int, default=1, help="alternate the order of the bundles")
    parser.add_argument("--idle", type=float, default=0, help="seconds to observe an idle service with no client")
    args = parse_args(parser)
    if min(args.chats, args.pairs, args.repeat) < 1 or min(args.projects, args.events) < 0:
        parser.error("chats, pairs and repeat must be positive, projects and events nonnegative")
    if not math.isfinite(args.idle) or args.idle < 0:
        parser.error("--idle must be a finite nonnegative duration")
    baseline = Baseline(args, "scale_load", chats=args.chats, projects=args.projects, events=args.events,
                        single=args.single, repeat=args.repeat, pairs=args.pairs, idle=args.idle,
                        bundles=len(args.bundle))
    bundles = [(i, Path(path).resolve()) for i, path in enumerate(args.bundle)]
    with tempfile.TemporaryDirectory(prefix="hl-scale-", dir="/tmp") as directory:
        origin = Path(directory).resolve() / "seed"
        origin.mkdir(mode=0o700)
        seed(origin, bundles[0][1], args.chats, args.projects, args.events, args.single)
        for pair in range(args.pairs):
            order = bundles if pair % 2 == 0 else bundles[::-1]
            for index, bundle in order:
                home = Path(directory).resolve() / "h"
                # APFS clones share the blocks, so each trial gets a fresh copy.
                subprocess.run(["/bin/cp", "-Rc", origin, home], check=True)
                try:
                    result = measure(home, bundle, args.chats, args.repeat, args.idle)
                finally:
                    subprocess.run(["/bin/rm", "-rf", home], check=True)
                print(json.dumps(dict(bundle=index, pair=pair, chats=args.chats,
                                      projects=args.projects, events=args.events, single=args.single, **result)),
                      flush=True)
                baseline.record(f"bundle[{index}]", result)
    baseline.finish()


if __name__ == "__main__":
    main()
