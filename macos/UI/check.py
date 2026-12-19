#!/usr/bin/env python3
"""One isolated Mac session covering editor, chat ownership and update handoff."""
import json
from pathlib import Path
import plistlib
import sqlite3
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from load import BUNDLE, call, launch, wait_for


def interface(home, steps):
    script = home / "smoke.json"
    script.write_text(json.dumps(steps + [{"cmd": "quit"}]))
    ui = launch(home, "Helix", HELIX_UI_SMOKE=str(script))
    try:
        status = ui.wait(timeout=45)
    finally:
        if ui.poll() is None:
            ui.terminate()
            ui.wait(timeout=10)
    report = json.loads((home / "smoke-results.json").read_bytes())
    if status or len(report) != len(steps) + 1:
        raise RuntimeError(f"UI stopped at command {len(report)} with exit {status}")
    return report


def standalone(home):
    # The top-level New Chat must never inherit a project or its permissions.
    # Exercise the actual menu action's session path even on an empty account.
    draft = "Keep this draft when I change folders."
    prepare = {"cmd": "compose", "text": draft, "draft": True, "attach": True,
               "topic": "Example", "grants": ["workspace", "search"]}
    (home / "sample.txt").write_text("Local fixture attachment.")
    rows = interface(home, [
        {"cmd": "inspect"},
        {"cmd": "newChat"},
        {"cmd": "inspect"},
        prepare,
        {"cmd": "linkNewProject", "args": {"name": "Linked project"}},
        {"cmd": "editor", "expect": draft},
        {"cmd": "inspect"},
        {"cmd": "newChat"},
        {"cmd": "editor", "expect": ""},
        {"cmd": "inspect"},
        {"cmd": "editor", "text": "Try the local workspace.", "submit": True, "grants": ["workspace"]},
        {"cmd": "wait", "status": "completed"},
        {"cmd": "inspect"},
    ])
    welcome, empty, linked, other, finished = [row for row in rows if "standalone" in row]
    assert welcome["projects"] == welcome["chats"] == 0
    assert empty["editor"] and empty["standalone"] and not empty["private_folder"] and empty["projects"] == 0
    assert linked["thread"] == empty["thread"] and linked["project"] and linked["chats"] == 1
    assert not linked["standalone"] and linked["attachments"] == 1 and not linked["grants"] and not linked["has_topic"]
    assert other["standalone"] and other["thread"] != linked["thread"] and other["attachments"] == 0
    assert not other["grants"] and not other["private_folder"]
    assert finished["standalone"] and finished["private_folder"] and finished["thread"] == other["thread"]
    workspace = home / "chats" / finished["thread"] / "workspace"
    assert workspace.is_dir() and not workspace.is_symlink()
    project = {"project": linked["project"]}
    changed = interface(home, [
        {"cmd": "show", "thread": linked["thread"]},
        prepare,
        {"cmd": "assignProject"},
        {"cmd": "editor", "expect": draft},
        {"cmd": "inspect"},
        {"cmd": "assignProject", "args": project},
        {"cmd": "editor", "expect": draft},
        {"cmd": "inspect"},
        {"cmd": "newChat", "args": project},
        {"cmd": "inspect"},
    ])
    detached, attached, scoped = [row for row in changed if "standalone" in row]
    assert detached["standalone"] and detached["thread"] == linked["thread"]
    assert detached["attachments"] == 1 and not detached["grants"] and not detached["has_topic"]
    assert attached["thread"] == linked["thread"] and attached["project"] == linked["project"]
    assert scoped["project"] == linked["project"] and scoped["thread"] != linked["thread"]
    print("Passed standalone chat creation, private workspace, project changes and access reset")
    # The pin should survive UI relaunch without copying or moving the chat.
    pin = {"cmd": "thread.pin", "args": {"thread": linked["thread"], "pinned": True}}
    fold = {"cmd": "toggleSection", "section": "projects"}
    interface(home, [pin, fold])
    view = {"cmd": "inspect"}
    browser = {"cmd": "toggleBrowser"}
    reopened = interface(home, [
        view, fold, {"cmd": "show", "thread": linked["thread"]},
        {"cmd": "editor", "text": draft}, browser, view, browser, view,
        {"cmd": "editor", "expect": draft}, {"cmd": "thread.pin", "args": {"pinned": False}}, view,
    ])
    old, opened, closed, unpinned = [v for v in reopened if "sidebar_pins" in v]
    assert old["folded"] == ["projects"] and old["sidebar_pins"] == [linked["thread"]]
    assert linked["thread"] not in old["sidebar_nested"] and other["thread"] in old["sidebar_chats"]
    assert opened["browser"] and opened["browser_attached"] and opened["editor"] and not opened["folded"]
    assert closed["tabs"] == 1 and not closed["browser"] and not closed["browser_attached"]
    assert not unpinned["sidebar_pins"] and linked["thread"] in unpinned["sidebar_nested"]
    print("Passed pinned project chat, saved section and right browser panel with draft retention")


def scenario(home):
    # The single native editor must not share marked input between unrelated chats.
    message = "Привет 世界 👋\nOnly for this chat."
    draft = "Unsent update"
    first = interface(home, [
        {"cmd": "project.create", "args": {"name": "UI check"}},
        {"cmd": "thread.create", "args": {"title": "Draft"}},
        {"cmd": "editor", "text": message},
        {"cmd": "thread.create", "args": {"title": "Report"}},
        {"cmd": "editor", "expect": ""},
        {"cmd": "show", "title": "Draft"},
        {"cmd": "editor", "expect": message, "submit": True, "grants": ["workspace"]},
        {"cmd": "wait", "status": "completed"},
        {"cmd": "show", "title": "Report"},
        {"cmd": "compose", "text": "Morning briefing", "grants": ["workspace"]},
        {"cmd": "wait", "status": "waiting"},
        {"cmd": "statusItem"},
        {"cmd": "show", "page": "question"},
        {"cmd": "inspect"},
        {"cmd": "show", "title": "Draft"},
        {"cmd": "show", "title": "Report"},
        {"cmd": "capture", "name": "narrow", "width": 540, "height": 580, "dark": True},
        {"cmd": "inspect"},
        {"cmd": "editor", "text": draft},
        {"cmd": "checkpoint"},
    ])
    menu = next(row for row in first if "template" in row)
    assert menu["visible"] and menu["template"] and set(menu["pixels"]) >= {18, 36}
    assert {"Questions", "Report", "Quit Interface", "Stop Helix Service…"} <= set(menu["titles"])
    before, after = [row for row in first if "editor_label" in row]
    assert before["editor_label"] == "Message Astra"
    assert before["question"] and after["question"] == before["question"]
    for view in [before, after]:
        assert view["pending"] == 1 and not view["open_rows"]
        assert not view["row"].startswith("question-")
        assert view["labels"].count("Which period should I compare?") == 1
    assert after["grants"] == ["workspace"] and not after["sidebar"]
    assert (home / "ui-restart.json").stat().st_mode & 0o777 == 0o600
    assert call(home, "snapshot", thread=after["thread"])["runs"][-1]["status"] == "waiting"
    print("Passed marked input, draft isolation, Return, menu and pinned question")

    # Grow only this isolated database between interface launches. An open
    # decision behind the first page must survive a restart and paging.
    with sqlite3.connect(home / "history.sqlite3") as db:
        db.executemany(
            "INSERT INTO events(run,kind,at,revision,text,data,source) "
            "VALUES(?, 'commentary', CAST(strftime('%s','now') AS INTEGER), 1, ?, '{}', NULL)",
            [(first[10]["run"], f"Sample {index}") for index in range(501)])
    db.close()
    second = interface(home, [
        {"cmd": "editor", "expect": draft},
        {"cmd": "inspect"},
        {"cmd": "history", "level": "turn"},
        {"cmd": "earlier"},
        {"cmd": "inspect"},
        {"cmd": "answerFirst", "answers": {"range": "Last 7 days", "focus": "Changes"}},
        {"cmd": "wait", "status": "completed"},
    ])
    restored, older = second[1], second[4]
    assert restored["healthy"] and not (home / "ui-restart.json").exists()
    assert restored["thread"] == before["thread"] and restored["question"] == before["question"]
    assert restored["earlier"] and restored["events"] == 500 and restored["artifacts"] == 0
    assert not older["earlier"] and older["events"] == older["unique"] == 501 + first[10]["events"]
    assert older["artifacts"] == 4 and older["question"] == restored["question"]
    assert not older["open_rows"] and older["row"] == "run-" + first[10]["run"]
    assert not restored["sidebar"] and restored["grants"] == []
    chat = call(home, "snapshot", thread=restored["thread"])
    assert sum(e["kind"] == "answer" for e in chat["events"]) == 1
    assert len(chat["artifacts"]) == 4 and chat["questions"][0]["status"] == "answered"
    print("Passed restart state, grant reset, paging, service health and answer delivery")
    job_history(home, first[0])


def job_history(home, project):
    # The queued job uses the executor name. Its later receipt must update
    # the same command, without breaking the group or hiding an earlier failure.
    thread = call(home, "thread.create", project=project["id"], title="Job history")["id"]
    prompt = "fixture:" + json.dumps([[
        {"name": "workspace", "args": {"op": "bash", "command": "exit 23"}},
        {"name": "workspace", "args": {
            "op": "bash", "background": True, "timeout_secs": 30,
            "command": "while test ! -f finish; do sleep 0.1; done; printf 'done'"}},
        {"name": "wait", "args": {"for": "job"}},
    ], ["Finished"]])
    call(home, "send", thread=thread, text=prompt, grants=["workspace"])
    show = {"cmd": "show", "thread": thread}
    group = {"cmd": "history", "level": "group"}
    operation = {"cmd": "history", "level": "command", "index": 1}
    pending = interface(home, [show, {"cmd": "wait", "status": "waiting"}, group, operation])
    assert pending[-2]["status"] == "running"
    [live] = call(home, "snapshot", thread=thread)["background_commands"]
    assert live["controllable"] and live["event"]["data"]["job"] == live["id"]
    assert live["title"].startswith("while test") and not live["interactive"]
    (Path(project["path"]) / "finish").touch()
    done = interface(home, [show, {"cmd": "wait", "status": "completed"},
                           {"cmd": "history", "level": "turn"}, group, operation,
                           {"cmd": "history", "level": "command", "index": 0}])
    assert done[-4]["summary"] == "Ran 2 commands"
    assert done[-3]["id"] == pending[-2]["id"] and done[-3]["status"] == "success"
    assert done[-3]["source"] and done[-2]["status"] == "failed" and done[-2]["exit"] == 23
    [finished] = call(home, "snapshot", thread=thread)["background_commands"]
    assert finished["status"] == "completed" and not finished["controllable"]
    assert finished["event"]["data"]["source_id"] == done[-3]["source"]
    print("Passed paired command history across a queued job and a failed command")


def main():
    bundle = plistlib.loads((BUNDLE / "Contents/Info.plist").read_bytes())
    if not bundle.get("HelixFixture") or bundle["CFBundleIdentifier"] != "org.helix.desktop.fixture":
        raise RuntimeError("Use scripts/build.sh --fixture before this check.")
    with tempfile.TemporaryDirectory(prefix="helix-ui-", dir="/tmp") as directory:
        home = Path(directory).resolve()
        service = launch(home, "helix-service")
        try:
            wait_for(lambda: (home / "control.sock").exists(), "Service did not start")
            if call(home, "snapshot").get("fixture") is not True:
                raise RuntimeError("Missing isolated test provider.")
            standalone(home)
            scenario(home)
            call(home, "stop")
            assert service.wait(timeout=15) == 0
        finally:
            if service.poll() is None:
                service.terminate()
                service.wait(timeout=10)


if __name__ == "__main__":
    main()
