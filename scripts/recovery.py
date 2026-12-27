#!/usr/bin/env python3
"""Exercise overlapping events and process recovery with the bundled test provider."""
from contextlib import closing, contextmanager
from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
import plistlib
import socket
import sqlite3
import tempfile
import uuid

from fixture import BUNDLE, call, launch, wait_for


@contextmanager
def service(home):
    process = launch(home, "helix-service")

    def ready():
        if process.poll() is not None:
            raise RuntimeError("Service exited before startup")
        try:
            return call(home, "snapshot", draft=True, windowed=True).get("fixture") is True
        except (FileNotFoundError, ConnectionRefusedError):
            return False

    try:
        wait_for(ready, "Isolated service unavailable")
        yield process
        call(home, "stop")
        assert process.wait(timeout=15) == 0
    finally:
        if process.poll() is None:
            process.terminate()
            process.wait(timeout=10)


def tool(name, **args):
    return {"name": name, "args": args}


def scripted(home, project, *turns):
    thread = call(home, "thread.create", project=project)["id"]
    prompt = "fixture:" + json.dumps(turns)
    run = call(home, "send", thread=thread, text=prompt)
    return thread, run["run"]


@contextmanager
def subscription(home, thread):
    request = dict(cmd="snapshot.subscribe", id=str(uuid.uuid4()), args=dict(thread=thread))
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
        client.settimeout(15)
        client.connect(str(home / "control.sock"))
        client.sendall(json.dumps(request).encode() + b"\n")
        with client.makefile("rb") as feed:
            ready = json.loads(feed.readline())
            assert ready.get("type") == "ready", ready
            yield ready, feed


def live_reply(home, project):
    thread = call(home, "thread.create", project=project)["id"]
    answer = "The café 🌍 is open.\n" * 5
    with subscription(home, thread) as (ready, feed):
        sent = call(home, "send", thread=thread, text="fixture:" + json.dumps([[answer]]))
        cursor, text = ready["cursor"], bytearray()
        expected = answer.encode()
        while len(text) < len(expected):
            frame = json.loads(feed.readline())
            if frame["type"] == "delta":
                assert frame["run"] == sent["run"] and frame["offset"] == len(text)
                text.extend(frame["text"].encode())
            elif "cursor" in frame:
                assert frame["cursor"] == cursor + 1
                cursor += 1
        assert text.decode() == call(home, "thread.wait", thread=thread)["text"] == answer
    print("Live UTF-8 fragments matched the finished reply byte for byte")


def until(home, thread, status, condition=lambda snapshot: True, timeout=12):
    def check():
        snapshot = call(home, "snapshot", thread=thread)
        state = snapshot["runs"][0]["status"]
        if state == "failed":
            raise RuntimeError(snapshot["runs"][0]["error"])
        return state == status and condition(snapshot)
    wait_for(check, f"Expected {status} in the original thread", timeout=timeout)
    return call(home, "snapshot", thread=thread)


def project_servers(home):
    project = call(home, "project.create", name="Servers")
    root = Path(project["path"])
    fixture = Path(__file__).resolve().parents[1] / "crates/extensions/tests/fixtures/report-mcp"
    options = {"command": "/bin/sh", "args": [str(fixture), "persistent"], "persistent": True}
    (root / ".mcp.json").write_text(json.dumps({"mcpServers": {"test": options}}))
    (root / ".gitignore").write_text("calls.txt\nclosed.txt\n")
    query = "return tool('extensions',{op:'call',server:'test',tool:'status'}).text[0]"
    thread, _ = scripted(home, project["id"], [tool("workspace", op="code", script=query)], ["Ready"])
    until(home, thread, "completed")
    [first] = (root / "calls.txt").read_text().splitlines()
    script = """
        const code = (fork) => tool('workspace',{op:'code',script:%s,fork}).preview.trim();
        const main = code();
        const {fork} = tool('workspace',{op:'fork',action:'create'});
        const other = code(fork);
        tool('workspace',{op:'fork',action:'discard',fork});
        return {main, other, forks:tool('workspace',{op:'fork',action:'list'}).forks};
    """ % json.dumps(query)
    # A fresh chat reuses the original process, including nested Code Mode.
    thread, run = scripted(home, project["id"], [tool("workspace", op="code", script=script)], ["Checked"])
    result = until(home, thread, "completed")
    events = [e for e in result["events"] if e["run"] == run]
    operation = next(e["data"]["operation_id"] for e in events if e["kind"] == "tool")
    [report] = [json.loads(e["data"]["output"]) for e in events
                if e["kind"] == "result" and e["data"]["operation_id"] == operation]
    assert first.isdecimal() and report["other"].isdecimal()
    assert report["main"] == first != report["other"] and not report["forks"]
    assert (root / "calls.txt").read_text().splitlines() == [first, first]
    print("Two chats shared one MCP process and the fork used its own")


def code_callbacks(home, project):
    # Hold the script until its owner has entered the wait. A fixture send
    # records the intent, then loses the reply. The second call must not send.
    script = """
        bash("while [[ ! -f release-code ]]; do sleep 0.02; done");
        const message = {action:'send', to:['reader@example.invalid'],
                         subject:'Fixture', body:'Test Code Mode'};
        let original;
        try { tool('gmail', message) } catch (error) {
            if (!error.message.includes('Outcome unknown')) throw error;
            original = error.operation_id;
        }
        const repeat = tool('gmail', message);
        if (!original || repeat.operation_id !== original) throw new Error('Lost operation ID');
        return repeat;
    """
    thread, run = scripted(home, project["id"], [
        tool("workspace", op="code", script=script, background=True),
        tool("wait", **{"for": "job"})], ["Recorded"])
    until(home, thread, "waiting")
    Path(project["path"], "release-code").touch()
    result = until(home, thread, "completed")
    [reply] = [e["data"] for e in result["events"]
               if e["kind"] == "job" and e["data"].get("status") == "success"]
    blocked = json.loads(reply["output"])
    assert blocked["retry_allowed"] is False and blocked["state"] == "unknown"
    with closing(sqlite3.connect(home / "history.sqlite3")) as db:
        assert db.execute("SELECT id, status FROM effects WHERE run=?", [run]).fetchall() == [
            (blocked["operation_id"], "unknown")]
    print("Background Code Mode preserved the original mailbox intent and blocked redelivery")

    # More nested scripts than CPU slots must still reach the innermost
    # command, and cancellation must propagate all the way down the stack.
    script = """return tool('workspace', {op:'bash', command:'touch code-started; exec sleep 60'})"""
    for _ in range(3):
        script = "return tool('workspace', {op:'code', script:" + json.dumps(script) + "})"
    thread, run = scripted(home, project["id"], [tool("workspace", op="code", script=script)])
    wait_for(lambda: Path(project["path"], "code-started").exists(), "Nested command never ran", 8)
    call(home, "cancel", run=run)
    until(home, thread, "cancelled", lambda snap: sum(
        e["kind"] == "result" and e["data"].get("status") == "cancelled"
        for e in snap["events"]) == 5)
    print("Cancelling nested Code Mode stopped every command")

    # A script can watch a job and then wait for another one. The first event
    # stays in the chat's inbox and must not satisfy both script waits.
    script = """
        const watch = tool('workspace', {op:'wait_file', path:'code-signal'});
        const source = 'job:' + watch.job;
        if (tool('wait', {for:source}).source !== source) throw new Error('Wrong event');
        return tool('wait', {for:'job', seconds:600});
    """
    thread, run = scripted(home, project["id"], [
        tool("workspace", op="code", script=script, background=True),
        tool("wait", **{"for": "timer", "seconds": 600})])

    def waits(count):
        return until(home, thread, "waiting", lambda snap: sum(
            e["kind"] == "tool" and e["data"]["tool"] == "wait"
            for e in snap["events"]) == count)["runs"][0]

    owner = waits(2)
    Path(project["path"], "code-signal").touch()
    pending = waits(3)
    assert pending["wait_for"] == "timer" and owner["wait_id"] == pending["wait_id"]
    with closing(sqlite3.connect(home / "history.sqlite3")) as db:
        assert db.execute("SELECT kind,consumed FROM inbox WHERE run=?", [run]).fetchall() == [("job", 0)]
    call(home, "cancel", run=run)
    until(home, thread, "cancelled", lambda snap: any(
        e["kind"] == "job" and e["data"].get("status") == "cancelled"
        for e in snap["events"]))
    print("A background script observed its own event without changing the chat's wait")


def versioned_workspace(home):
    project = call(home, "project.create", name="Forks")
    candidate = Path(project["path"], "candidate.txt")
    candidate.write_text("best\n")
    # Neither child can finish its edit until both reach the same FIFO outside the clones.
    gate = home / "agents.pipe"
    os.mkfifo(gate)
    script = """
        const trial = ms => tool('workspace', {op:'snapshot', action:'create', metadata:{metrics:{ms}}});
        const expected = trial(5).id;
        bash('echo current > candidate.txt');
        trial(13);
        const {snapshots} = tool('workspace', {op:'snapshot', action:'list', format:'json', metadata:true});
        const [best] = snapshots.filter(s => s.metadata?.metrics)
            .sort((a,b) => a.metadata.metrics.ms - b.metadata.metrics.ms);
        const agents = ['left','right'].map((side,i) => {
            const workspace = i ? 'fork' : {mode:'fork', from:best.id};
            const command = `test "$(cat candidate.txt)" = ${i ? 'current' : 'best'}
                echo ${side} > candidate.txt
                ${i ? 'echo ready >' : 'cat'} "%s"`;
            const task = 'fixture:' + JSON.stringify([[{name:'workspace',
                args:{op:'bash', command, timeout_secs:15}}], [side]]);
            return tool('agent', {task, workspace});
        });
        const {job} = tool('workspace', {op:'code', fork:agents[0].fork, background:true,
            script:`return [bash('pwd -P').trim(), tool('workspace',{op:'bash',command:'pwd -P'}).preview.trim()]`});
        return {expected, agents, job, fork:tool('jobs').jobs.find(j => j.id === job).fork};
    """ % gate
    thread, run = scripted(home, project["id"], [
        tool("workspace", op="code", script=script), tool("wait", **{"for": "child"})], ["Checked"])
    result = until(home, thread, "completed", timeout=30)
    events = result["events"]
    assert all(e["data"].get("status") != "failed" for e in events), events
    operation = next(e["data"]["operation_id"] for e in events if e["kind"] == "tool")
    [report] = [json.loads(e["data"]["output"]) for e in events
                if e["kind"] == "result" and e["data"]["operation_id"] == operation]
    agents = report["agents"]
    assert agents[0]["base_snapshot"] == report["expected"]
    assert agents[0]["fork"] == report["fork"] != agents[1]["fork"]
    cwd = {r["id"]: r["cwd"] for r in result["runs"]}
    assert len(set(cwd.values())) == 3 and candidate.read_text() == "current\n"
    jobs = [e["data"] for e in events if e["run"] == run and e["kind"] == "job"]
    [probe] = [j for j in jobs if j.get("job") == report["job"] and j["status"] == "success"]
    assert json.loads(probe["output"]) == [cwd[agents[0]["child"]]] * 2
    for agent, side in zip(agents, ("left", "right")):
        assert Path(cwd[agent["child"]], candidate.name).read_text() == side + "\n"
        [done] = [j for j in jobs if j.get("child") == agent["child"]]
        assert done["fork"] == agent["fork"] and done["base_snapshot"] == agent["base_snapshot"]
        assert done["result_snapshot"] and done["files"] == [candidate.name]
        assert done["insertions"] == done["deletions"] == 1
    print("Code Mode selected a snapshot by metric, forked agents edited in parallel and a nested job kept its fork")


def scenario(home):
    database = home / "history.sqlite3"
    with service(home):
        project = call(home, "project.create", name="Race")
        # Stop with an active process. Its interruption must reach the waiting owner.
        stopped, _ = scripted(home, project["id"], [
            tool("workspace", op="bash", command="sleep 60", background=True),
            tool("wait", **{"for": "job"})], ["Interruption observed"])
        waiting = until(home, stopped, "waiting")
        with subscription(home, stopped) as (before, _):
            assert before["instance"] == waiting["instance"]
    with service(home):
        with subscription(home, stopped) as (after, _):
            assert after["instance"] != before["instance"]
            until(home, stopped, "completed", timeout=4)
            resumed = call(home, "snapshot", thread=stopped, windowed=True, run_deltas=True,
                           cursor=waiting["cursor"], lists_after=waiting["cursor"],
                           after_event=waiting["events"][-1]["id"])
            assert resumed["instance"] == after["instance"]
            assert all(resumed[k] is None for k in ("events_after", "runs_after", "lists_after"))
        assert sum(e["kind"] == "assistant" for e in resumed["events"]) == 1
        print("Service restart delivered the interrupted job once")
        live_reply(home, project["id"])
        a, run = scripted(home, project["id"], [
            tool("ask", questions=[{"id": "focus", "title": "What is the focus?"}]),
            tool("workspace", op="wait_file", path="ready.txt"),
            tool("wait", **{"for": "any"})], ["A only"])
        pending = until(home, a, "waiting")
        question = pending["questions"][0]["id"]
        call(home, "pause", run=run)
        other = call(home, "schedule.create", project=project["id"], title="Other task",
                     prompt="B only", account="fixture", mode="local", repeat="daily",
                     zone="UTC", date=(datetime.now(timezone.utc) + timedelta(days=1)).date().isoformat(),
                     time="09:00")
        Path(project["path"], "ready.txt").write_text("complete\n")
        call(home, "answer", question=question, answers={"focus": "private choice A"})
        until(home, a, "paused", lambda snap: any(
            e["kind"] == "job" and e["data"].get("source_id") for e in snap["events"]))
    # Deliver B's deadline at the same recovery boundary as A's two unconsumed signals.
    with closing(sqlite3.connect(database)) as db:
        assert db.execute("SELECT count(*) FROM inbox WHERE run=? AND NOT consumed", [run]).fetchone() == (2,)
        due = datetime.now(timezone.utc).replace(second=0, microsecond=0) - timedelta(minutes=1)
        task = json.loads(db.execute("SELECT task FROM calendar_tasks WHERE id=?", [other["id"]]).fetchone()[0])
        task.update(date=due.date().isoformat(), time=due.strftime("%H:%M"), next_due=int(due.timestamp()))
        db.execute("UPDATE calendar_tasks SET task=? WHERE id=?", [json.dumps(task), other["id"]])
        db.commit()
    with service(home):
        wait_for(lambda: len(call(home, "schedule.history", id=other["id"])) == 1, "B missing")
        b_run = call(home, "schedule.history", id=other["id"])[0]["run_id"]
        b = call(home, "run.thread", run=b_run)["thread"]
        other_chat = until(home, b, "completed")
        assert not any("private choice A" in str(e) for e in other_chat["events"])
        assert until(home, a, "paused")["runs"][0]["usage"]["input"] == 100
        call(home, "resume", run=run)
        result = until(home, a, "completed")
        assert result["runs"][0]["usage"]["input"] == 200
        assert [e["text"] for e in result["events"] if e["kind"] == "answer"] == ["private choice A"]
        assert not any(e["text"] == "Tool error" for e in result["events"])
        print("A received its file and answer once, B ran separately, no model calls while paused")
        children = [tool("agent", task=name, budget=3) for name in ("Inspect one", "Inspect two")]
        parent, _ = scripted(home, project["id"], children + [tool("wait", **{"for": "child"})],
                             [tool("jobs")], ["Parent complete"])
        result = until(home, parent, "completed")
        assert len(result["runs"]) == 3 and all(r["status"] == "completed" for r in result["runs"])
        assert {r["root_run"] for r in result["runs"]} == {result["runs"][0]["id"]}
        assert all(r["usage"]["input"] == 200 for r in result["runs"][1:])
        assert len([e for e in result["events"] if e["data"].get("child")]) == 2
        assert {c["title"] for c in result["subagents"]} == {"Inspect one", "Inspect two"}
        assert all(c["status"] == "completed" and c["summary"] for c in result["subagents"])
        assert not call(home, "snapshot", thread=a)["subagents"]
        assert {r["cwd"] for r in result["runs"]} == {project["path"]}
        print("Two child agents used the shared project and returned separate results")
        check, _ = scripted(home, project["id"], [
            tool("workspace", op="code", script="bash('printf 42 > answer'); return bash('cat answer')"),
            tool("workspace", op="bash", command="rg '42' answer")], ["Checked"])
        result = until(home, check, "completed")
        results = [e["data"] for e in result["events"] if e["kind"] == "result"]
        assert len(results) == 2 and all("42" in (r["output"] or "") and r["exit_code"] == 0 for r in results)
        print("Bundled Code Mode edited and checked a file, bundled rg found the saved value")
        versioned_workspace(home)
        code_callbacks(home, project)
        project_servers(home)


if __name__ == "__main__":
    with (BUNDLE / "Contents/Info.plist").open("rb") as stream:
        if plistlib.load(stream).get("HelixFixture") is not True:
            raise SystemExit("Build the isolated test bundle first")
    with tempfile.TemporaryDirectory(prefix="helix-recovery-", dir="/tmp") as directory:
        scenario(Path(directory).resolve())
