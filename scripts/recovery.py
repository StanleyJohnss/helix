#!/usr/bin/env python3
"""Exercise overlapping events and process recovery with the bundled test provider."""
from contextlib import closing, contextmanager
from datetime import datetime, timedelta, timezone
import json
from pathlib import Path
import plistlib
import sqlite3
import tempfile

from load import BUNDLE, call, launch, wait_for


@contextmanager
def service(home):
    process = launch(home, "helix-service")

    def ready():
        if process.poll() is not None:
            raise RuntimeError("Service exited before startup")
        try:
            return call(home, "snapshot").get("fixture") is True
        except (FileNotFoundError, ConnectionRefusedError):
            return False

    try:
        wait_for(ready, "Isolated service unavailable")
        yield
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
    run = call(home, "send", thread=thread, text=prompt, grants=["workspace"])
    return thread, run["run"]


def until(home, thread, status, condition=lambda snapshot: True, timeout=12):
    def check():
        snapshot = call(home, "snapshot", thread=thread)
        state = snapshot["runs"][0]["status"]
        if state == "failed":
            raise RuntimeError(snapshot["runs"][0]["error"])
        return state == status and condition(snapshot)
    wait_for(check, f"Expected {status} in the original thread", timeout=timeout)
    return call(home, "snapshot", thread=thread)


def scenario(home):
    database = home / "history.sqlite3"
    with service(home):
        project = call(home, "project.create", name="Race")
        # Stop with an active process. Its interruption must reach the waiting owner.
        stopped, _ = scripted(home, project["id"], [
            tool("workspace", op="bash", command="sleep 60", background=True),
            tool("wait", **{"for": "job"})], ["Interruption observed"])
        until(home, stopped, "waiting")
    with service(home):
        resumed = until(home, stopped, "completed", timeout=4)
        assert sum(e["kind"] == "assistant" for e in resumed["events"]) == 1
        print("Service restart delivered the interrupted job once")
        a, run = scripted(home, project["id"], [
            tool("ask", questions=[{"id": "focus", "title": "What is the focus?"}]),
            tool("workspace", op="wait_file", path="ready.txt"),
            tool("wait", **{"for": "any"})], ["A only"])
        pending = until(home, a, "waiting")
        question = pending["questions"][0]["id"]
        call(home, "pause", run=run)
        other = call(home, "schedule.create", project=project["id"], title="Other task",
                     prompt="B only", account="fixture", grants=[], mode="local", repeat="daily",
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
        assert all(r["usage"]["input"] == 200 for r in result["runs"][1:])
        assert len([e for e in result["events"] if e["data"].get("child")]) == 2
        assert {c["title"] for c in result["subagents"]} == {"Inspect one", "Inspect two"}
        assert all(c["status"] == "completed" and c["summary"] for c in result["subagents"])
        assert not call(home, "snapshot", thread=a)["subagents"]
        assert len(list((home / "children").iterdir())) == 2
        print("Two child agents used independent workspaces and returned two results")
        check, _ = scripted(home, project["id"], [
            tool("workspace", op="code", script="bash('printf 42 > answer'); return bash('cat answer')"),
            tool("workspace", op="bash", command="rg '42' answer")], ["Checked"])
        result = until(home, check, "completed")
        results = [e["data"] for e in result["events"] if e["kind"] == "result"]
        assert len(results) == 2 and all("42" in (r["output"] or "") and r["exit_code"] == 0 for r in results)
        print("Bundled Code Mode edited and checked a file, bundled rg found the saved value")


if __name__ == "__main__":
    with (BUNDLE / "Contents/Info.plist").open("rb") as stream:
        if plistlib.load(stream).get("HelixFixture") is not True:
            raise SystemExit("Build the isolated test bundle first")
    with tempfile.TemporaryDirectory(prefix="helix-recovery-", dir="/tmp") as directory:
        scenario(Path(directory).resolve())
