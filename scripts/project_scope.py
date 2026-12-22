#!/usr/bin/env python3
"""Exercise a temporary project containing a copy of its own app bundle."""
import json
import os
from pathlib import Path
import plistlib
import shutil
import tempfile

import load
from load import call, launch, wait_for
from recovery import scripted, service, tool, until
from update_smoke import inspect


def restart_interface(home, chat):
    draft = "Привет · 明日"
    unsent = "First message · こんにちは"
    after = [{"cmd": "editor", "expect": unsent}, {"cmd": "inspect"},
             {"cmd": "show", "thread": chat}, {"cmd": "editor", "expect": draft},
             {"cmd": "inspect"}, {"cmd": "quit"}]
    before = [
        {"cmd": "show", "thread": chat},
        {"cmd": "compose", "draft": True, "text": draft},
        {"cmd": "inspect"},
        {"cmd": "newChat"},
        {"cmd": "compose", "draft": True, "text": unsent, "effort": "persistent"},
        {"cmd": "inspect"},
        {"cmd": "restartInterface", "after": after},
    ]
    script = home / "smoke.json"
    script.write_text(json.dumps(before))
    socket = (home / "control.sock").stat()
    ui = launch(home, "Helix", HELIX_UI_SMOKE=str(script))
    try:
        result = ui.wait(timeout=30)
        if result:
            for name in ["smoke-before.json", "smoke-results.json"]:
                inspect(home, name, lambda rows: False)
            raise RuntimeError(f"The original interface exited with status {result}")
        assert inspect(home, "smoke-before.json", lambda steps: len(steps) == len(before))
        wait_for(lambda: inspect(home, "smoke-results.json", lambda steps: len(steps) == len(after)),
                 "The replacement window did not finish restoring the draft")
        original = json.loads((home / "smoke-before.json").read_text())[-2]
        results = json.loads((home / "smoke-results.json").read_text())
        pending, restored = results[1], results[4]
        assert pending["unsent"] and pending["thread"] == original["thread"]
        assert pending["effort"] == "persistent"
        assert not pending["events"] and pending["chats"] == original["chats"]
        assert pending["thread"] not in {item["id"] for item in call(home, "snapshot")["threads"]}
        assert restored["mac_controls"] and restored["standalone"] and restored["thread"] == chat
        assert restored["interface_pid"] != ui.pid and restored["healthy"]
        assert not (home / "ui-restart.json").exists()
        assert os.path.samestat(socket, (home / "control.sock").stat())
        assert call(home, "service.status")["running"]
        assert len(call(home, "snapshot", thread=chat)["runs"]) == 1
        wait_for(lambda: load.usage(restored["interface_pid"]) is None, "Fixture interface still running")
        print("Reopened the interface with the original service, existing draft and unsent chat")
    finally:
        if ui.poll() is None:
            ui.terminate()
            ui.wait(timeout=10)


def check(scratch):
    project = scratch / "Local projects" / "Helix"
    app = project / "dist" / "Helix.app"
    home = scratch / "Service"
    home.mkdir(mode=0o700)
    shutil.copytree(load.BUNDLE, app)
    load.BUNDLE = app
    (project / "sample.txt").write_text("Example project\n")
    update_file = app.parent / "Updates" / "test.txt"
    update_file.parent.mkdir(mode=0o700)
    update_file.write_text("Update fixture")
    with service(home):
        selected = call(home, "project.create", name="Helix", path=str(project))
        assert selected["path"] == str(project)
        bound, _ = scripted(home, selected["id"], [
            tool("workspace", op="bash", command="cat sample.txt > result.txt")
        ], ["Done"])
        until(home, bound, "completed")
        # An external project starts in a reviewed working copy.
        assert not (project / "result.txt").exists()
        changes = call(home, "project.changes", project=selected["id"])
        assert changes["copy"] is True
        [result] = [file for file in changes["files"] if file["path"] == "result.txt"]
        applied = call(home, "project.apply", project=selected["id"],
                       files=[{"path": result["path"], "digest": result["digest"]}])
        assert applied["applied"] == ["result.txt"]
        assert (project / "result.txt").read_text() == "Example project\n"
        try:
            call(home, "send", thread=bound, text="Check scope", files=[str(update_file)])
        except RuntimeError as error:
            assert "outside the app" in str(error)
        else:
            raise AssertionError("Update material reached the attachment reader")
        print("Selected and used the project containing dist/Helix.app")

        standalone = call(home, "thread.create")
        chat = standalone["id"]
        assert standalone["project"] is None and standalone["standalone"]
        directory = home / "chats" / chat / "workspace"
        assert not directory.exists()
        job = tool("workspace", op="bash", command="test ! -e sample.txt && printf private > result.txt")
        call(home, "send", thread=chat, text="fixture:" + json.dumps([[job], ["Done"]]),
             project=None)
        until(home, chat, "completed")
        assert (directory / "result.txt").read_text() == "private"
        assert (project / "result.txt").read_text() == "Example project\n"
        linked = call(home, "thread.assign", thread=chat, project=selected["id"], from_project=None)
        assert linked["id"] == chat and not linked["standalone"]
        detached = call(home, "thread.assign", thread=chat, project=None, from_project=selected["id"])
        assert detached["id"] == chat and detached["standalone"]
    with service(home):
        current = call(home, "snapshot", thread=chat)
        assert current["thread"] == chat and current["events"][-1]["text"] == "Done"
        assert len(current["projects"]) == 1
        assert next(t for t in current["threads"] if t["id"] == chat)["project"] is None
        assert (directory / "result.txt").read_text() == "private"
        print("Standalone work retained its original folder and chat across attach, detach and restart")
        restart_interface(home, chat)


if __name__ == "__main__":
    with (load.BUNDLE / "Contents/Info.plist").open("rb") as stream:
        meta = plistlib.load(stream)
    if not meta.get("HelixFixture") or meta["CFBundleIdentifier"] != "org.helix.desktop.fixture":
        raise SystemExit("Build the isolated test bundle first")
    with tempfile.TemporaryDirectory(prefix=".helix-project-", suffix=".noindex", dir="/private/tmp") as path:
        check(Path(path).resolve())
