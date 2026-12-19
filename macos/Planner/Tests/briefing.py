#!/usr/bin/env python3
"""Exercise the bundled interface and service in a disposable, offline fixture."""

import datetime as dt
import json
from pathlib import Path
import plistlib
import shutil
import sqlite3
import subprocess
import sys
import tempfile
from contextlib import closing, contextmanager

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "scripts"))
import load as fixture

TOPIC = "Public transit updates"
VIEWS = {
    "chart": dict(version=1, series=0, start=1, end=1, index=1),
    "diagram": dict(version=1, node=1),
    "simulation": dict(version=1, tick=12, index=6),
    "mockup": dict(version=1, action=0, fields=["Reykjavik"]),
}


@contextmanager
def service(home):
    process = fixture.launch(home, "helix-service")

    def connected():
        if process.poll() is not None:
            raise RuntimeError("The test service exited before connecting")
        try:
            if fixture.call(home, "snapshot").get("fixture") is not True:
                raise RuntimeError("Refusing to use a live service")
            return True
        except (FileNotFoundError, ConnectionRefusedError):
            return False

    try:
        fixture.wait_for(connected, "The test service did not start")
        yield
        fixture.call(home, "stop")
        if process.wait(timeout=10) != 0:
            raise RuntimeError("The test service did not stop cleanly")
    finally:
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


def interface(home, *steps):
    script = home / "smoke.json"
    script.write_text(json.dumps([*steps, dict(cmd="quit")]))
    process = fixture.launch(home, "Helix", HELIX_UI_SMOKE=str(script))
    try:
        status = process.wait(timeout=50)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()
        raise
    results = json.loads((home / "smoke-results.json").read_text())
    if status != 0 or len(results) != len(steps) + 1:
        raise RuntimeError(f"Interface check failed at step {len(results)}")
    return results[:-1]


def ready(home):
    snapshot = fixture.call(home, "snapshot")
    return (len(snapshot["runs"]) == 1 and snapshot["runs"][0]["status"] == "waiting"
            and len(snapshot["artifacts"]) == 4 and len(snapshot["questions"]) == 1)


def seed_missed(database, task_id):
    # The service has exited. Backdate only our temporary task, never the system clock.
    latest = (dt.datetime.now(dt.timezone.utc) - dt.timedelta(minutes=17)).replace(second=0, microsecond=0)
    first = latest - dt.timedelta(days=2)
    with closing(sqlite3.connect(database)) as db:
        row = db.execute("SELECT task FROM calendar_tasks WHERE id = ?", [task_id]).fetchone()
        task = json.loads(row[0])
        task.update(date=first.date().isoformat(), time=first.strftime("%H:%M"), next_due=int(first.timestamp()))
        db.execute("UPDATE calendar_tasks SET task = ? WHERE id = ?", [json.dumps(task), task_id])
        db.commit()
    return int(latest.timestamp())


def verify_mail_and_search(database):
    # Inspect only our stopped fixture. Assert the actual calls, independent of the answer text.
    with closing(sqlite3.connect(database)) as db:
        assert db.execute("SELECT COUNT(*) FROM effects").fetchone() == (0,)
        assert db.execute("SELECT topic,status FROM research").fetchall() == [(TOPIC, "done")]
        blocks = db.execute("SELECT items FROM memory_blocks WHERE kind='exchange'")
        items = [item for row in blocks for item in json.loads(row[0])]
        messages = [item for item in items if item.get("name") == "gmail"]
        assert len(messages) == 1 and json.loads(messages[0]["arguments"])["action"] == "search"
        reply = next(item["output"] for item in items if item.get("type") == "function_call_output"
                     and item["call_id"] == messages[0]["call_id"])
        assert json.loads(reply)["messages"][0]["id"] == "message-1"


def run(home):
    database = home / "history.sqlite3"
    with service(home):
        tomorrow = dt.datetime.now(dt.timezone.utc).date() + dt.timedelta(days=1)
        task = dict(title="Briefing", prompt="Morning briefing", date=tomorrow.isoformat(),
                    time="09:00", zone="UTC", repeat="daily", wake=True, mode="local",
                    grants=["workspace", "gmail", "search"], gmail="test@example.invalid", topic=TOPIC)
        _, created, paused = interface(home, dict(cmd="project.create", args=dict(name="Research")),
                                       dict(cmd="schedule.create", args=task), dict(cmd="schedule.pause"))
        assert paused["status"] == "paused"
        task.update(project=created["project"], account=created["account"], title="Morning briefing")
        edited, active = interface(home, dict(cmd="schedule.update", args=task), dict(cmd="schedule.resume"))
        assert edited["status"] == "paused" and active["status"] == "active"
        fixture.wait_for(lambda: fixture.call(home, "snapshot")["wake"].get("at") == active["next_due"] - 60,
                         "The simulated wake did not follow the resumed task")

    latest = seed_missed(database, active["id"])
    with service(home):
        # No interface is running. The pending question must not block the independent work.
        fixture.wait_for(lambda: ready(home), "The morning briefing did not reach Ask with four artifacts")
        snapshot = fixture.call(home, "snapshot")
        question = snapshot["questions"][0]
        assert question["status"] == "open" and not question["approval"]
        events = snapshot["events"]
        assert any(e["data"].get("citations") for e in events if e["kind"] == "commentary")
        queries = [e["data"]["action"]["query"] for e in events
                   if e["kind"] == "activity" and e["data"].get("tool") == "web_search"]
        assert queries == [TOPIC], "Only the designated public topic belongs in the search"
        output = next(e for e in events if e["kind"] == "result" and e["data"]["tool"] == "workspace")
        assert output["data"]["exit_code"] == 0
        source = dict(run=output["run"], source_id=output["data"]["source_id"])
        history = fixture.call(home, "schedule.history", id=active["id"])
        assert len(history) == 1 and history[0]["count"] == 3
        run = history[0]
        assert run["latest_due"] == latest and run["first_due"] == latest - 2 * 86400
        assert run["late_by"] == run["actual"] - latest
        changes = [dict(cmd="artifact_state", args=dict(artifact_id=obj["artifact_id"], revision=obj["revision"],
                                                       state=VIEWS[obj["manifest"]["type"]]))
                   for obj in snapshot["artifacts"]]
        interface(home, *changes, dict(cmd="show", page="scheduled"),
                  dict(cmd="capture", name="waiting", width=1060, height=690))
        assert fixture.call(home, "snapshot")["questions"][0]["id"] == question["id"]

    with service(home):
        restored = fixture.call(home, "snapshot")
        assert restored["questions"][0]["id"] == question["id"]
        assert {obj["manifest"]["type"]: obj["state"] for obj in restored["artifacts"]} == VIEWS
        assert fixture.call(home, "source", **source)["text"].splitlines() == ["Source 1: 17", "Source 2: 11"]
        interface(home, dict(cmd="show", thread=restored["thread"]),
                  dict(cmd="answerFirst", answers=dict(range="Last 7 days", focus="Counts")),
                  dict(cmd="wait", status="completed", timeout=20), dict(cmd="show", page="scheduled"),
                  dict(cmd="capture", name="complete", width=760, height=630, dark=True))
        fixture.wait_for(lambda: fixture.call(home, "schedule.history", id=active["id"])[0]["status"] == "completed",
                         "The calendar did not record the final result")
        history, cancelled = interface(home, dict(cmd="schedule.history"), dict(cmd="schedule.cancel"))
        assert len(history) == 1 and history[0]["run_id"] == run["run_id"]
        assert "17 and 11" in history[0]["result"] and "Last 7 days" in history[0]["result"]
        assert cancelled["status"] == "cancelled"
        fixture.wait_for(lambda: fixture.call(home, "snapshot")["wake"]["status"] == "clear",
                         "Cancellation left a simulated wake")
    verify_mail_and_search(database)
    print(f"Three deadlines, one run, {run['late_by']}s late. Ask, four views, source and result restored. "
          "One fixture mail search, no sends. Simulated wake cleared.")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run with Python assertions enabled.")
    with tempfile.TemporaryDirectory(prefix=".helix-planner-", suffix=".noindex", dir="/tmp") as directory:
        private = Path(directory).resolve()
        # Both processes must use the same build, even if another build replaces dist.
        fixture.BUNDLE = Path(shutil.copytree(fixture.BUNDLE, private / "Helix.app"))
        info = plistlib.loads((fixture.BUNDLE / "Contents/Info.plist").read_bytes())
        if info.get("HelixFixture") is not True or info.get("CFBundleIdentifier") != "org.helix.desktop.fixture":
            raise SystemExit("Build the isolated app with scripts/build.sh --fixture first.")
        home = private / "home"
        home.mkdir(mode=0o700)
        run(home)
