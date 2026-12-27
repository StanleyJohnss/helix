#!/usr/bin/env python3
"""Install a staged update into a disposable copy and verify real app relaunch and drafts."""
import argparse
import json
from pathlib import Path
import plistlib
import shutil
import subprocess
import tempfile

from fixture import BUNDLE, call, wait_for


def info(app):
    with (app / "Contents/Info.plist").open("rb") as stream:
        data = plistlib.load(stream)
    assert data.get("HelixFixture") is True and data["CFBundleIdentifier"] == "org.helix.desktop.fixture"
    return data


def inspect(home, filename, predicate):
    try:
        items = json.loads((home / filename).read_text())
    except (FileNotFoundError, json.JSONDecodeError):
        return False
    for item in items:
        if "error" in item:
            raise RuntimeError(item["error"])
    return predicate(items)


def scenario(folder, busy, draft_only=False):
    old = info(BUNDLE)["HelixBuild"]
    feed = BUNDLE.parent / "Updates"
    manifest = json.loads((feed / "latest.json").read_text())
    release = manifest["release"]
    assert release["id"] == "org.helix.desktop.fixture" and release["build"] > old
    assert Path(release["file"]).name == release["file"]
    app = folder / "Helix.app"
    shutil.copytree(BUNDLE, app, symlinks=True)
    home = folder / "Data"
    home.mkdir(mode=0o700)
    channel = folder / "Updates"
    channel.mkdir(mode=0o700)
    shutil.copy2(feed / "latest.json", channel / "latest.json")
    shutil.copy2(feed / release["file"], channel / release["file"])
    draft = "К утру · 明日 · 42"
    before = [
        {"cmd": "project.create", "args": {"name": "Update test"}},
        {"cmd": "newChat"} if draft_only else {"cmd": "thread.create", "args": {"title": "Restart target"}},
        {"cmd": "compose", "draft": True, "text": "", "effort": "persistent"},
        {"cmd": "editor", "text": draft},
        {"cmd": "inspect"},
        {"cmd": "update.check"},
        {"cmd": "installUpdate"},
    ]
    if draft_only:
        # The editor selected the whole draft. Each paste must advance the caret.
        before[-3:-3] = [{"cmd": "pasteImage"}, {"cmd": "pasteImage"}]
        draft += "[Screen 1][Screen 2]"
    if busy:
        # A deliberate dependency holds the installer until we observe a deferred state.
        job = {"name": "workspace", "args": {"op": "bash", "background": True,
               "command": "until test -f resume; do sleep 0.1; done; echo finished >> calls"}}
        wait = {"name": "wait", "args": {"for": "job"}}
        before[1:1] = [{"cmd": "thread.create", "args": {"title": "Running"}},
                       {"cmd": "compose",
                        "text": "fixture:" + json.dumps([[job, wait], ["Complete"]])},
                       {"cmd": "wait", "status": "waiting"}]
    after = [{"cmd": "editor", "expect": draft}, {"cmd": "inspect"}, {"cmd": "quit"}]
    for name, steps in [("smoke.json", before), ("after.json", after)]:
        (home / name).write_text(json.dumps(steps))
    env = dict(HOME=str(home), HELIX_FIXTURE="1", HELIX_HOME=str(home),
               HELIX_UI_SMOKE=str(home / "smoke.json"), HELIX_UPDATE_SMOKE=str(home / "after.json"),
               LANG="en_US.UTF-8", PATH="/usr/bin:/bin:/usr/sbin:/sbin")
    ui = subprocess.Popen([app / "Contents/MacOS/Helix"], env=env, cwd=home)
    try:
        if busy:
            first_report = "smoke-before.json"
            wait_for(lambda: inspect(home, first_report, lambda items: len(items) == len(before) - 1),
                     "The old app did not reach the update action")
            wait_for(lambda: call(home, "snapshot")["update"]["status"] == "deferred",
                     "Installation did not wait for the running command")
            first = json.loads((home / first_report).read_text())
            workspace = Path(first[0]["path"])
            assert workspace.is_relative_to(home) and info(app)["HelixBuild"] == old
            (workspace / "resume").touch()
        code = ui.wait(timeout=90)
        assert inspect(home, "smoke-before.json", lambda items: len(items) == len(before))
        assert code == 0
        wait_for(lambda: inspect(home, "smoke-results.json", lambda items: len(items) == len(after)),
                 "Replacement did not pass the health check", timeout=60)
        initial = json.loads((home / "smoke-before.json").read_text())
        final = json.loads((home / "smoke-results.json").read_text())
        start, end = initial[-3], final[1]
        assert start["build"] == str(old) and int(end["build"]) == release["build"]
        assert start["thread"] == end["thread"]
        if draft_only:
            assert start["unsent"] and end["unsent"] and end["effort"] == "persistent"
            assert start["chats"] == end["chats"] and not end["events"]
            pastes = list((home / "draft-images").glob("*/Pasted image.png"))
            assert start["attachments"] == end["attachments"] == len(pastes) == 2
            for paste in pastes:
                assert paste.read_bytes().startswith(b"\x89PNG") and (paste.stat().st_mode & 0o777) == 0o600
        else:
            assert end["title"] == "Restart target"
        assert start["healthy"] and end["healthy"]
        assert not (home / "ui-restart.json").exists()
        state = call(home, "snapshot", thread=end["thread"], draft=draft_only)
        assert state["fixture"] and state["runs"] == []
        if draft_only:
            assert state["thread"] is None and end["thread"] not in {item["id"] for item in state["threads"]}
        else:
            assert state["thread"] == end["thread"]
        if busy:
            original = initial[1]["id"]
            wait_for(lambda: call(home, "snapshot", thread=original)["runs"][0]["status"] == "completed",
                     "The pending result was not consumed after relaunch")
            assert (workspace / "calls").read_text().splitlines() == ["finished"]
            print("Active command finished once before the swap, and the new service consumed the result.")
        assert state["update"]["build"] == release["build"]
        assert info(app)["HelixBuild"] == release["build"]
        subprocess.run(["/usr/bin/codesign", "--verify", "--deep", "--strict", app], check=True)
        print(f"Updated {old} → {release['build']} and restored the editor.")
        clicked = initial[-1]["install_started_ms"]
        assert clicked <= initial[-1]["exiting_ms"] <= end["healthy_ms"] <= end["observed_ms"]
        record = json.loads((home / "last-update.json").read_text())
        backup = Path(record["backup"])
        assert record["previous"] == old and info(backup)["HelixBuild"] == old
        assert backup.name == "Helix.app.noindex" and backup.parent.parent == folder
        assert not list(backup.parent.glob("*.app"))
        subprocess.run(["/usr/bin/codesign", "--verify", "--deep", "--strict", backup], check=True)
        # The new service should be able to work directly after the handoff.
        project = initial[0]
        chat = call(home, "thread.create", project=project["id"])["id"]
        job = {"name": "workspace", "args": {"op": "bash", "command": "printf restored > status.txt"}}
        call(home, "send", thread=chat, text="fixture:" + json.dumps([[job], ["Done"]]))
        wait_for(lambda: call(home, "snapshot", thread=chat)["runs"][0]["status"] == "completed",
                 "Post-update workspace command did not complete")
        assert (Path(project["path"]) / "status.txt").read_text() == "restored"
        print("Click to healthy app", end["healthy_ms"] - clicked, "ms. Editor checked at",
              end["observed_ms"] - clicked, "ms.")
    finally:
        if ui.poll() is None:
            ui.terminate()
            ui.wait(timeout=8)
        if (home / "control.sock").exists():
            try:
                if call(home, "snapshot").get("fixture"):
                    call(home, "stop")
            except (FileNotFoundError, ConnectionRefusedError):
                pass
            wait_for(lambda: not (home / "control.sock").exists(), "Fixture still running", 15)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--busy", action="store_true", help="exercise restart while a real command is active")
    parser.add_argument("--draft", action="store_true", help="restart from an unsent chat without a database row")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix=".helix-swap-", suffix=".noindex", dir="/private/tmp") as folder:
        scenario(Path(folder).resolve(), args.busy, args.draft)
