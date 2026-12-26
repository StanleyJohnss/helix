#!/usr/bin/env python3
"""Profile tool calls of the fixture service and check their isolation and
cleanup. Uses temporary homes, a local MCP server and no provider calls.
See docs/token-audit.md."""

import argparse
import json
import math
import os
import plistlib
import statistics
import subprocess
import time

from load import BUNDLE, wait_for
from load_baseline import Baseline, parse_args
from payload_audit import bash, isolated, tool


def summary(values):
    values = sorted(values)
    at = lambda share: values[max(0, math.ceil(len(values) * share) - 1)]
    return dict(n=len(values), median=round(statistics.median(values), 1), p95=round(at(.95), 1),
                worst=round(values[-1], 1))


def results(chats, run, kind="result"):
    rows = chats.query("SELECT data FROM events WHERE run=? AND kind=? ORDER BY id", run, kind)
    return [json.loads(row[0]) for row in rows]


def durations(chats, run):
    return [r["duration_ms"] for r in results(chats, run) if r.get("duration_ms") is not None]


def gaps(chats, run):
    """Milliseconds between one answer and the next request. Includes the tool,
    its archive, SQLite, dispatch and the rebuilt request."""
    rows = chats.query("SELECT started_ms,duration_ms FROM requests WHERE run=? ORDER BY rowid", run)
    return [b[0] - a[0] - a[1] for a, b in zip(rows, rows[1:])]


def alive(marker):
    # `marker` is a random number that only this check's commands contain.
    found = subprocess.run(["/usr/bin/pgrep", "-f", marker], capture_output=True, text=True).stdout.split()
    return [pid for pid in found if int(pid) != os.getpid()]


def marker():
    return str(10_000_000 + int.from_bytes(os.urandom(3), "big"))


def short(chats):
    project, _ = chats.project("Short")
    out = {}
    for name, make in dict(
            bash=lambda i: bash(f"echo {i}"),
            code=lambda i: tool("workspace", op="code", script=f"return {i}"),
            code_with_5_commands=lambda i: tool("workspace", op="code", script=f"for (let k=0;k<5;k++) bash('echo {i}'); return {i}"),
            memory=lambda i: tool("memory", op="search", query=f"echo {i}")).items():
        thread = chats.thread(project)
        run = chats.ask(thread, *[[make(i)] for i in range(25)], ["Done."])
        out[name] = dict(call_ms=summary(durations(chats, run)[:25]), between_requests_ms=summary(gaps(chats, run)))
    return out


def projects(chats):
    """First and later commands in folders of 2,000 and 20,000 small files."""
    out = {}
    for count in (2000, 20000):
        project, folder = chats.project(f"Files {count}")
        for i in range(count):
            directory = folder / f"d{i // 100}"
            if i % 100 == 0:
                directory.mkdir()
            (directory / f"f{i}.txt").write_text(f"file {i}\n" * 20)
        time.sleep(1.1)  # The service compares change times in whole seconds.
        thread = chats.thread(project)
        first = durations(chats, chats.ask(thread, *[[bash(f"echo {i}")] for i in range(6)], ["Done."], ))
        second = []
        for i in range(5):
            second.append(durations(chats, chats.ask(thread, [bash(f"echo again {i}")], ["Done."]))[0])
        out[f"{count} files"] = dict(first_ms=first[0], same_message_ms=summary(first[1:]),
                                     first_of_next_message_ms=summary(second))
    return out


def output(chats):
    project, _ = chats.project("Output")
    out = {}
    # Bash runs with errexit and pipefail, and head stops yes with a signal.
    for name, command, size in (
            ("stdout 64 MiB", "/usr/bin/yes 0123456789abcde | /usr/bin/head -c 67108864 || true", 64 << 20),
            ("stdout and stderr 32 MiB each",
             "(/usr/bin/yes 0123456789abcde | /usr/bin/head -c 33554432 >&2 || true) & /usr/bin/yes fedcba9876543210 | /usr/bin/head -c 33554432 || true; wait", 64 << 20),
            ("over the 128 MiB cap", "/usr/bin/yes 0123456789abcde | /usr/bin/head -c 200000000 || true", 128 << 20)):
        thread = chats.thread(project)
        before = set((chats.home / "evidence").glob("*"))
        started = time.monotonic()
        run = chats.ask(thread, [bash(command)], ["Done."])
        wall = time.monotonic() - started
        [reply] = results(chats, run)
        archived = max(f.stat().st_size for f in set((chats.home / "evidence").glob("*")) - before)
        # The archive may add a short header, but must not lose output.
        if not size <= archived <= size + 65536:
            raise RuntimeError(f"{name}: archived {archived} of {size} bytes")
        out[name] = dict(wall_s=round(wall, 2), call_ms=reply["duration_ms"], archived=archived,
                         status=reply["status"], error=reply["error"])
    return out


def cancellation(chats):
    """Time until every process has ended, except one that left on purpose."""
    project, folder = chats.project("Cancel")
    seconds = marker()
    # One descendant starts its own session and drops its parent.
    detach = (f"/usr/bin/python3 -c 'import os\nif os.fork()==0:\n os.setsid()\n"
              f" open(\"detached\",\"w\").write(str(os.getpid()))\n"
              f" os.execv(\"/bin/sleep\",[\"sleep\",\"{seconds}\"])'")
    thread = chats.thread(project)
    jobs = [bash(f"{detach}; touch started; sleep {seconds}", background=True)]
    jobs += [bash(f"sleep {seconds} # {i}", background=True) for i in range(40)]
    run = chats.send(thread, jobs + [tool("wait", **{"for": "job"})], ["Never."])

    def state():
        return dict(chats.query("SELECT status,count(*) FROM jobs WHERE run=? GROUP BY status", run))
    try:
        # 32 commands run at once, and the detached process makes 33.
        wait_for(lambda: (folder / "started").exists() and state().get("running") == 32
                 and len(alive(seconds)) > 32, "Commands did not start")
        before, processes = state(), len(alive(seconds))
        detached = {(folder / "detached").read_text()}
        started = time.monotonic()
        chats("cancel", run=run)
        wait_for(lambda: not set(alive(seconds)) - detached, "A cancelled command is still running", 10)
        ended = round((time.monotonic() - started) * 1000)
        chats.until(thread, run, "cancelled")
        # A queued command must not start later.
        time.sleep(.5)
        if late := set(alive(seconds)) - detached:
            raise RuntimeError(f"{len(late)} processes started after cancellation")
        return dict(before=before, processes=processes, processes_ended_ms=ended,
                    detached_left=len(alive(seconds)))
    finally:
        for pid in alive(seconds):
            subprocess.run(["/bin/kill", pid])


def code_mode(chats):
    project, _ = chats.project("Code Mode")
    thread = chats.thread(project)
    script = """
        const out = [];
        try { bash('echo partial; exit 7') } catch (e) { out.push('caught') }
        try { tool('document', {op:'read', path:'missing.md'}) } catch (e) { out.push('missing') }
        out.push(bash('echo after').trim());
        return out;"""
    run = chats.ask(thread, [tool("workspace", op="code", script=script)], ["Done."])
    top = results(chats, run)[-1]
    if json.loads(top["output"]) != ["caught", "missing", "after"]:
        raise RuntimeError(f"A failed step broke the chain: {top}")
    seconds = marker()
    run = chats.send(thread, [tool("workspace", op="code", script=f"bash('sleep {seconds}'); return bash('touch late')")], ["Never."])
    wait_for(lambda: alive(seconds), "Nested command did not start")
    started = time.monotonic()
    chats("cancel", run=run)
    chats.until(thread, run, "cancelled")
    wait_for(lambda: not alive(seconds), "A nested command survived cancellation", 10)
    return dict(chain="ok", cancel_ms=round((time.monotonic() - started) * 1000))


SERVER = r"""import json, sys, time
open("starts.txt", "a").write("x")
time.sleep(float(sys.argv[1]))
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m: continue
    method = m["method"]
    if method == "initialize": r = {"protocolVersion":"2025-11-25","serverInfo":{"name":"p","version":"1"},"capabilities":{"tools":{}}}
    elif method == "tools/list":
        open("lists.txt", "a").write("x")
        r = {"tools":[{"name":"text","description":"Return text","inputSchema":{"type":"object","properties":{"bytes":{"type":"integer"}}}}]}
    elif method == "tools/call": r = {"content":[{"type":"text","text":"x" * m["params"]["arguments"]["bytes"]}]}
    else:
        print(json.dumps({"jsonrpc":"2.0","id":m["id"],"error":{"code":-32601,"message":"Unknown"}}), flush=True); continue
    print(json.dumps({"jsonrpc":"2.0","id":m["id"],"result":r}), flush=True)
"""


def mcp(chats):
    out = {}
    for name, delay, persistent in (("per run", 0, False), ("persistent", 0, True), ("slow start", 2, False)):
        project, folder = chats.project("MCP " + name)
        (folder / "server.py").write_text(SERVER)
        options = dict(command="/usr/bin/python3", args=["-B", str(folder / "server.py"), str(delay)],
                       persistent=persistent, cwd=".")
        (folder / ".mcp.json").write_text(json.dumps(dict(mcpServers=dict(local=options))))

        def ask(size):
            return [tool("extensions", op="call", server="local", tool="text", arguments=dict(bytes=size + i)) for i in (0,)]
        thread = chats.thread(project)
        # A slow server must not hold up another chat's command.
        other = chats.thread(project)
        run = chats.send(thread, *[ask(100 + i) for i in range(6)], ask(2_000_000), ["Done."])
        parallel = durations(chats, chats.ask(other, *[[bash(f"echo {i}")] for i in range(4)], ["Done."]))
        chats.until(thread, run)
        calls = durations(chats, run)
        errors = [r for r in results(chats, run) if r.get("status") == "failed" or r.get("error")]
        if errors:
            raise RuntimeError(f"MCP call failed: {errors[0]}")
        out[name] = dict(first_ms=calls[0], next_ms=summary(calls[1:6]), reply_2mb_ms=calls[6],
                         starts=len((folder / "starts.txt").read_text()), lists=len((folder / "lists.txt").read_text()),
                         bash_in_another_chat_ms=summary(parallel[1:]))
    return out


def parents(chats):
    """Three parents with several children each. Every result stays in its own tree."""
    project, folder = chats.project("Parents")
    chats.ask(chats.thread(project), [tool("config", op="set", max_subagents=20)], ["Set."])
    runs = {}
    for lane in ("alpha", "bravo", "charlie"):
        task = "fixture:" + json.dumps([[bash(f"echo secret-{lane}")], [f"Finished {lane}."]])
        script = ("const ids = Array.from({length:7}, () => tool('agent', {task:%s, budget:3}).child);"
                  "for (const id of ids) tool('wait', {for:'child:' + id}); return ids.length" % json.dumps(task))
        thread = chats.thread(project)
        runs[lane] = thread, chats.send(thread, [tool("workspace", op="code", script=script, background=True),
                                                 tool("wait", **{"for": "job"})], [f"Parent {lane}."])
    started = time.monotonic()
    for thread, run in runs.values():
        chats.until(thread, run)
    wall = round(time.monotonic() - started, 2)
    for lane, (thread, run) in runs.items():
        events = json.dumps(chats("snapshot", thread=thread)["events"])
        foreign = [other for other in runs if other != lane and f"secret-{other}" in events]
        done = chats.query("SELECT count(*) FROM inbox WHERE run=? AND kind='child'", run)[0][0]
        if foreign or done != 7:
            raise RuntimeError(f"{lane}: {done} child results, foreign events from {foreign}")
    return dict(parents=3, children=21, wall_s=wall)


def contention(chats):
    """Snapshots, Changes and Rewind previews while three chats keep writing."""
    folder = chats.home.parent / "linked"
    folder.mkdir()
    for i in range(2000):
        (folder / f"f{i}.txt").write_text(f"file {i}\n")
    for args in (["init", "-q"], ["add", "."], ["-c", "user.name=t", "-c", "user.email=t@localhost", "commit", "-qm", "base"]):
        subprocess.run(["/usr/bin/git", "-C", folder, *args], check=True)
    project = chats("project.create", name="Contention", folders=[str(folder)])["id"]
    threads = [chats.thread(project) for _ in range(3)]
    old = chats.ask(threads[0], [bash("echo changed > f1.txt")], ["Changed."])
    event = chats.query("SELECT id FROM events WHERE run=? AND kind='user'", old)[0][0]
    runs = [(t, chats.send(t, *[[bash(f"/usr/bin/seq 1 3000 > out-{n}-{i % 5}.txt"),
                                 tool("memory", op="search", query="seq")] for i in range(25)], ["Done."]))
            for n, t in enumerate(threads)]
    requests = dict(snapshot=lambda: chats("snapshot", thread=threads[0]),
                    changes=lambda: chats("project.changes", project=project, folder=str(folder)))
    times = {name: [] for name in requests}
    while any(chats.status(t, r)["status"] not in ("completed", "failed", "cancelled") for t, r in runs):
        for name, request in requests.items():
            started = time.monotonic()
            request()
            times[name].append((time.monotonic() - started) * 1000)
        time.sleep(.02)
    for thread, run in runs:
        chats.until(thread, run)
    started = time.monotonic()
    chats("rewind.preview", thread=threads[0], event=event)
    preview = round((time.monotonic() - started) * 1000)
    calls = {"workspace": [], "memory": []}
    for _, run in runs:
        for r in results(chats, run):
            calls[r["tool"]].append(r["duration_ms"])
    return dict(bash_ms=summary(calls["workspace"]), search_ms=summary(calls["memory"]), rewind_preview_ms=preview,
                **{f"{k}_ms": summary(v) for k, v in times.items()})


CHECKS = {f.__name__: f for f in (short, projects, output, cancellation, code_mode, mcp, parents, contention)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checks", nargs="*", choices=[[], *CHECKS], default=[])
    args = parse_args(parser)
    checks = args.checks or list(CHECKS)
    baseline = Baseline(args, "tool_profile", checks=checks)
    with (BUNDLE / "Contents/Info.plist").open("rb") as f:
        if plistlib.load(f).get("HelixFixture") is not True:
            raise SystemExit("Build the fixture bundle first")
    # One at a time, because these are timings.
    for name in checks:
        with isolated() as chats:
            result = CHECKS[name](chats)
            print(json.dumps({name: result}), flush=True)
            baseline.record(name, result)
    baseline.finish()


if __name__ == "__main__":
    main()
