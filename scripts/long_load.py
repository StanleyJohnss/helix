#!/usr/bin/env python3
"""Measure windowed IPC and live child runs on a large isolated fixture history."""
import argparse
from contextlib import closing
import json
from pathlib import Path
import plistlib
import sqlite3
import statistics
import tempfile
import time

from load import BUNDLE, Monitor, call, children, wait_for
from load_baseline import Baseline, parse_args
from recovery import service, tool


def seed(home):
    with service(home):
        project = call(home, "project.create", name="History")
        thread = call(home, "thread.create", project=project["id"])["id"]
    # Only seed the closed fixture store. The workload itself uses normal IPC.
    with closing(sqlite3.connect(home / "history.sqlite3")) as db, db:
        db.executemany("""
            INSERT INTO runs(id,thread,parent,root_run,cwd,account,mode,grants,status,started,ended,budget,instructions)
            VALUES(?,?,?,'old0',?,'fixture','local','[]','completed',1,2,10,'')""",
            ((f"old{i}", thread, "old0" if i else None, project["path"]) for i in range(1000)))
        db.executescript("""
            WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<100)
            INSERT INTO events(run,kind,at,revision,text,data)
            SELECT id,CASE WHEN x=1 AND parent IS NULL THEN 'user' WHEN x=1 THEN 'activity'
                            WHEN x=100 THEN 'assistant' ELSE 'commentary' END,
                1,1,'Sample event '||x,CASE WHEN x=1 AND parent IS NOT NULL THEN '{"tool":"agent"}' ELSE '{}' END
            FROM runs CROSS JOIN n;
            INSERT INTO requests(id,run,revision,kind,started_ms,status,input)
            SELECT 'q'||id,run,1,'model',id,'completed',100 FROM events WHERE id%10=0;
            INSERT INTO jobs(id,run,revision,args,status,started)
            SELECT 'j'||id,run,1,'{"op":"bash"}','completed',1 FROM events WHERE id%20=0;
            INSERT INTO inbox(run,source,kind,payload,consumed)
            SELECT run,id,'job','{}',1 FROM jobs;
        """)
    return thread


def measure(home, parallel, baseline):
    thread = seed(home)
    with service(home) as process:
        def snapshot(**args):
            return call(home, "snapshot", thread=thread, windowed=True, **args)

        first = snapshot()
        assert first["has_earlier"] and len(first["runs"]) == 1000
        previous = first["cursor"]
        last = first["events"][-1]["id"]
        latencies = []
        with Monitor([process]) as polls:
            for i in range(40):
                # Advance the service cursor without changing the visible event tail.
                call(home, "thread.rename", thread=thread, title=f"Trial {i}")
                start = time.monotonic()
                delta = snapshot(cursor=previous, after_event=last, run_deltas=True)
                latencies.append(1000 * (time.monotonic() - start))
                assert delta["events_after"] == last and not delta["events"]
                assert delta["threads"][0]["title"] == f"Trial {i}"
                previous = delta["cursor"]

        tasks = [tool("agent", task=f"Inspect {i}", budget=4) for i in range(20)]
        # The default limit is lower than the 20 agents of this workload.
        limit = [tool("config", op="set", max_subagents=20)]
        prompt = "fixture:" + json.dumps([limit, tasks + [tool("wait", **{"for": "child"})], ["Done"]])
        threads = [thread]
        if parallel:
            for i in range(4):
                threads.append(call(home, "thread.create", project=first["projects"][0]["id"],
                                    title=f"Lane {i + 2}")["id"])
        phases = [("40 updates", polls)]
        for wave in range(3 if parallel else 1):
            with Monitor([process]) as agents:
                runs = [call(home, "send", thread=t, text=prompt, mode="local")["run"] for t in threads]
                current = {}

                def finished():
                    nonlocal previous, last
                    page = snapshot(cursor=previous, after_event=last, run_deltas=True)
                    if page.get("unchanged"):
                        return False
                    previous = page["cursor"]
                    if page["events"]:
                        last = max(last, page["events"][-1]["id"])
                    current.update((r["id"], r) for r in page["runs"]
                                   if r["id"] == runs[0] or r["parent"] == runs[0])
                    states = {r["status"] for r in [*page["threads"], *current.values()]}
                    if states & {"failed", "cancelled", "paused"}:
                        raise RuntimeError("One of the fixture runs stopped before completion")
                    return len(current) == 21 and states == {"completed"}

                wait_for(finished, "Children did not finish", timeout=90)
                wait_for(lambda: not children(process.pid), "Workers did not drain")
            phases.append((f"{20 * len(threads)} children, wave {wave + 1}", agents))
            assert list(current.values()) == snapshot()["runs"][-21:]
            for t, run in zip(threads[1:], runs[1:]):
                page = call(home, "snapshot", thread=t, windowed=True)
                children_in_chat = [r for r in page["runs"] if r["parent"] == run]
                assert len(children_in_chat) == 20 and all(r["status"] == "completed" for r in children_in_chat)
    with closing(sqlite3.connect(home / "history.sqlite3")) as db:
        assert db.execute("PRAGMA quick_check").fetchone() == ("ok",)
        assert db.execute("PRAGMA foreign_key_check").fetchone() is None
    for phase, monitor in phases:
        result = monitor.results()
        assert not result["remaining"]
        if monitor is polls:
            result["median_ms"] = round(statistics.median(latencies), 2)
        print(json.dumps(dict(phase=phase, **result)), flush=True)
        baseline.record(phase, result)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--parallel", action="store_true", help="run three waves of five chats")
    args = parse_args(parser)
    baseline = Baseline(args, "long_load", parallel=args.parallel)
    with (BUNDLE / "Contents/Info.plist").open("rb") as stream:
        if plistlib.load(stream).get("HelixFixture") is not True:
            raise SystemExit("Build the isolated test bundle first")
    with tempfile.TemporaryDirectory(prefix="hl-long-", dir="/tmp") as directory:
        measure(Path(directory).resolve(), args.parallel, baseline)
    baseline.finish()
