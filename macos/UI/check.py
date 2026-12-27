#!/usr/bin/env python3
"""One isolated Mac session covering editor, chat ownership and update handoff."""
import json
from pathlib import Path
import plistlib
import sqlite3
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from load import BUNDLE, call, launch, wait_for


def interface(home, steps, *, accessibility=False, timeout=45, arguments=()):
    script = home / "smoke.json"
    script.write_text(json.dumps(steps + [{"cmd": "quit"}]))
    ui = launch(home, "Helix", arguments=arguments, HELIX_UI_SMOKE=str(script),
                HELIX_UI_CHECK_AX="1" if accessibility else "0")
    try:
        status = ui.wait(timeout=timeout)
    finally:
        if ui.poll() is None:
            ui.terminate()
            ui.wait(timeout=10)
    report = json.loads((home / "smoke-results.json").read_bytes())
    if status or len(report) != len(steps) + 1:
        failure = report[-1].get("error", "no details") if report and isinstance(report[-1], dict) else "no report"
        raise RuntimeError(f"UI stopped at command {len(report)} with exit {status} ({failure})")
    return report


def standalone(home):
    # The top-level New Chat starts without a project.
    # Exercise the actual menu action's session path even on an empty account.
    draft = "Keep this draft when I change folders."
    prepare = {"cmd": "compose", "text": draft, "draft": True, "attach": True}
    (home / "sample.txt").write_text("Local fixture attachment.")
    rows = interface(home, [
        {"cmd": "inspect"},
        {"cmd": "newChat"},
        {"cmd": "inspect"},
        dict(prepare, attach=False, effort="xhigh"),
        {"cmd": "linkNewProject", "args": {"name": "Linked project"}},
        {"cmd": "editor", "expect": draft},
        {"cmd": "inspect"},
        {"cmd": "editor", "text": "Compare the project drafts.", "submit": True},
        {"cmd": "wait", "status": "completed"},
        {"cmd": "inspect"},
        {"cmd": "newChat"},
        {"cmd": "editor", "expect": ""},
        {"cmd": "compose", "draft": True, "mode": "persistent"},
        {"cmd": "compose", "draft": True, "model": "fixture-mini"},
        {"cmd": "inspect"},
        {"cmd": "editor", "text": "Try the local workspace.", "submit": True},
        {"cmd": "wait", "status": "completed"},
        {"cmd": "inspect"},
    ])
    welcome, empty, linked, started, other, finished = [row for row in rows if "standalone" in row]
    assert welcome["projects"] == welcome["chats"] == 0
    assert empty["editor"] and empty["standalone"] and not empty["private_folder"] and empty["projects"] == 0
    assert linked["thread"] == empty["thread"] and linked["project"] and linked["chats"] == empty["chats"] == 0
    assert linked["unsent"] and not linked["standalone"]
    assert not started["unsent"] and started["chats"] == 1 and started["thread"] == linked["thread"]
    assert started["title"] == "Fixture chat title" and started["effort"] == "xhigh"
    assert call(home, "snapshot", thread=started["thread"])["runs"][0]["effort"] == "xhigh"
    assert other["standalone"] and other["thread"] != linked["thread"] and other["attachments"] == 0
    assert other["model"] == "fixture-mini" and other["effort"] == ""
    assert not other["private_folder"] and other["chats"] == 1
    assert finished["standalone"] and finished["private_folder"] and finished["thread"] == other["thread"]
    assert call(home, "snapshot", thread=finished["thread"])["runs"][0]["model"] == "fixture-mini"
    assert not finished["unread"], "An open chat should not gain a completion dot"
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
    assert detached["attachments"] == 1
    assert attached["thread"] == linked["thread"] and attached["project"] == linked["project"]
    assert scoped["project"] == linked["project"] and scoped["thread"] != linked["thread"]
    print("Passed standalone chat creation, private workspace, project changes and draft retention")
    # The pin should survive UI relaunch without copying or moving the chat.
    pin = {"cmd": "thread.pin", "args": {"thread": linked["thread"], "pinned": True}}
    fold = {"cmd": "toggleSection", "section": "projects"}
    interface(home, [pin, fold])
    view = {"cmd": "inspect"}
    browser = {"cmd": "toggleBrowser"}
    reopened = interface(home, [
        view, fold, {"cmd": "show", "thread": linked["thread"]},
        {"cmd": "editor", "text": draft, "focus": True},
        {"cmd": "sidebarShortcut"}, {"cmd": "editor", "expect": draft},
        {"cmd": "sidebarShortcut"}, {"cmd": "editor", "expect": draft},
        {"cmd": "show", "page": "activity"}, browser, view, browser, view,
        {"cmd": "editor", "expect": draft}, {"cmd": "thread.pin", "args": {"pinned": False}}, view,
    ])
    old, opened, closed, unpinned = [v for v in reopened if "sidebar_pins" in v]
    assert old["folded"] == ["projects"] and old["sidebar_pins"] == [linked["thread"]]
    assert not old["sidebar_needs"] and old["order"] == ["needs", "pinned", "projects", "chats"]
    assert linked["thread"] not in old["sidebar_nested"] and other["thread"] in old["sidebar_chats"]
    assert opened["browser"] and opened["workspace_attached"] and opened["editor"] and not opened["folded"]
    assert not opened["web_resident"], "Opening Workspace started WebKit"
    assert closed["tabs"] == 1 and not closed["browser"] and not closed["workspace_attached"]
    assert opened["activity"] and closed["activity"]
    assert not unpinned["sidebar_pins"] and linked["thread"] in unpinned["sidebar_nested"]
    print("Passed pinned project chat, saved section and Workspace with draft retention")
    # A section takes chats from any project, survives a relaunch and gives them back.
    def section(action, **args):
        return {"cmd": "section", "action": action, "args": args}
    made = interface(home, [
        section("add", name="  Launch\nplan ", thread=linked["thread"]), section("add", name="Reading"),
        section("assign", thread=other["thread"], section="Reading"), view,
        {"cmd": "thread.pin", "args": {"thread": other["thread"], "pinned": True}}, view,
        {"cmd": "thread.pin", "args": {"thread": other["thread"], "pinned": False}},
        section("chat", section="Reading"), {"cmd": "assignProject", "args": project}, view,
        # Both the section and the project lead back to the draft, ⌘N does not.
        {"cmd": "newChat"}, view, section("chat", section="Reading"), view,
        {"cmd": "newChat"}, {"cmd": "newChat", "args": project}, view, {"cmd": "assignProject"},
        {"cmd": "compose", "text": "Sort this one"},
        {"cmd": "wait", "status": "completed"}, view,
    ])
    placed, pinned, draft, fresh, again, back, sent = [v for v in made if "sidebar_sections" in v]
    assert draft["thread"] == again["thread"] == back["thread"] == sent["thread"] != fresh["thread"]
    assert [(s["name"], s["chats"]) for s in placed["sidebar_sections"]] == [
        ("Launch plan", [linked["thread"]]), ("Reading", [other["thread"]])]
    assert linked["thread"] not in placed["sidebar_nested"] and other["thread"] not in placed["sidebar_chats"]
    assert pinned["sidebar_pins"] == [other["thread"]] and not pinned["sidebar_sections"][1]["chats"]
    assert sent["standalone"] and set(sent["sidebar_sections"][1]["chats"]) == {other["thread"], sent["thread"]}
    kept, removed = [v for v in interface(home, [
        view, section("remove", section="Launch plan"), section("remove", section="Reading"), view,
    ]) if "sidebar_sections" in v]
    assert kept["sidebar_sections"] == sent["sidebar_sections"] and not removed["sidebar_sections"]
    assert linked["thread"] in removed["sidebar_nested"] and other["thread"] in removed["sidebar_chats"]
    call(home, "thread.delete", thread=sent["thread"])
    print("Passed chat sections across projects, pins, a new chat and a relaunch")
    # The arrangement survives a relaunch, and each chat returns to its own tab.
    def layout(action, **args):
        return {"cmd": "layout", "action": action, "args": args}
    arranged = interface(home, [
        section("add", name="Later"), layout("move", group="projects", to=0), layout("hide", group="pinned"),
        layout("show", group="running"), layout("edit", on=True), {"cmd": "escape"},
        {"cmd": "show", "thread": linked["thread"]}, layout("tab", group="changes"), view,
        {"cmd": "show", "thread": other["thread"]}, view, layout("tab", group="memory"), view,
        {"cmd": "show", "thread": linked["thread"]}, view,
        {"cmd": "assignProject"}, view, {"cmd": "assignProject", "args": project},
        layout("moveTab", group="memory", to=0), layout("hideTab", group="activity"),
    ])
    changes, plain, memory, returned, unlinked = [v for v in arranged if "panel_tabs" in v]
    assert changes["order"][0] == "projects" and changes["order"][2] == "needs" and "running" in changes["order"]
    assert "pinned" not in changes["order"] and len(changes["order"]) == 5
    assert changes["tab"] == returned["tab"] == "changes" and memory["tab"] == "memory"
    assert plain["tab"] not in ("", "changes") and "changes" not in plain["panel_tabs"]
    assert unlinked["tab"] == "activity" and "changes" not in unlinked["panel_tabs"]
    kept, usual = [v for v in interface(home, [
        {"cmd": "show", "thread": other["thread"]}, view, section("remove", section="Later"), layout("reset"),
        layout("moveTab", group="activity", to=0), layout("showTab", group="activity"), view,
    ]) if "panel_tabs" in v]
    assert kept["order"] == changes["order"] and kept["panel_tabs"] == ["memory"]
    assert usual["order"] == ["needs", "pinned", "projects", "chats"]
    # The open chat gives way when it is put away, Undo opens it again, and a new task brings a chat back.
    away = {"cmd": "archive", "args": {"thread": other["thread"]}}
    seen = [v for v in interface(home, [
        {"cmd": "show", "thread": other["thread"]}, away, view, {"cmd": "undoArchive"}, view, away,
    ]) if "sidebar_archived" in v]
    assert seen[0]["sidebar_archived"] == [other["thread"]] and other["thread"] not in seen[0]["sidebar_chats"]
    assert seen[0]["thread"] != other["thread"] and seen[1]["thread"] == other["thread"]
    assert not seen[1]["sidebar_archived"] and other["thread"] in seen[1]["sidebar_chats"]
    kept, back = [v for v in interface(home, [
        view, {"cmd": "show", "thread": other["thread"]}, {"cmd": "compose", "text": "One more thing"},
        {"cmd": "wait", "status": "completed"}, view,
    ]) if "sidebar_archived" in v]
    assert kept["sidebar_archived"] == [other["thread"]] and kept["thread"] != other["thread"], (kept["thread"], kept["sidebar_archived"], other["thread"], linked["thread"])
    assert not back["sidebar_archived"] and other["thread"] in back["sidebar_chats"]
    print("Passed the archive with Undo, a relaunch and a new message")
    assert usual["panel_tabs"] == ["activity", "memory"]
    print("Passed arranged sidebar groups, panel tabs and the tab of each chat")
    # Settings cover the chat in the same window and give it back unchanged.
    covered = interface(home, [
        {"cmd": "show", "thread": linked["thread"]}, {"cmd": "editor", "text": draft},
        {"cmd": "show", "page": "settings", "pane": "instructions"}, view,
        {"cmd": "escape"}, view, {"cmd": "editor", "expect": draft},
        {"cmd": "shortcut", "key": ","}, view,
        {"cmd": "show", "page": "activity"}, view,
        {"cmd": "show", "page": "settings", "pane": "gmail"}, {"cmd": "show", "thread": other["thread"]}, view,
        # A result that arrives behind Settings stays new after moving on.
        {"cmd": "compose", "text": "Check it"}, {"cmd": "show", "page": "settings"},
        {"cmd": "wait", "status": "completed"}, {"cmd": "show", "thread": linked["thread"]}, view,
        # In a narrow window the search field lives in the hidden sidebar.
        {"cmd": "capture", "name": "narrow", "width": 540, "height": 560},
        {"cmd": "show", "page": "settings"}, {"cmd": "shortcut", "key": "f"}, view,
    ])
    shown, left, again, activity, moved, unread, found = [v for v in covered if "settings" in v]
    assert shown["settings"] == "instructions" and not shown["editor"] and shown["thread"] == linked["thread"]
    assert left["settings"] == "" and left["editor"] and left["thread"] == linked["thread"]
    assert again["settings"] == "instructions", "Command-comma should return to the last pane"
    assert activity["settings"] == "" and activity["activity"]
    assert moved["settings"] == "" and moved["thread"] == other["thread"]
    assert unread["settings"] == "" and other["thread"] in unread["unread"]
    assert found["settings"] == ""
    print("Passed settings in the main window, Escape and draft retention")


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
        {"cmd": "editor", "expect": message, "submit": True},
        {"cmd": "wait", "status": "completed"},
        {"cmd": "show", "title": "Report"},
        {"cmd": "compose", "text": "Morning briefing"},
        {"cmd": "wait", "status": "waiting"},
        {"cmd": "statusItem"},
        {"cmd": "show", "page": "question"},
        {"cmd": "inspect"},
        {"cmd": "show", "title": "Draft"},
        {"cmd": "shortcut", "key": "3"},
        {"cmd": "capture", "name": "narrow", "width": 540, "height": 580, "dark": True},
        {"cmd": "inspect"},
        {"cmd": "pressQuestion", "control": "collapse"},
        {"cmd": "editor", "text": draft},
        {"cmd": "pressQuestion", "control": "expand"},
        {"cmd": "pressQuestion", "control": "skip"},
        {"cmd": "checkpoint"},
    ], accessibility=True)
    menu = next(row for row in first if "template" in row)
    assert menu["visible"] and menu["template"] and set(menu["pixels"]) >= {18, 36}
    assert {"Questions", "Report", "Quit Interface", "Stop Helix Service…"} <= set(menu["titles"])
    before, after = [row for row in first if "pending" in row]
    assert not before["editor"] and not after["editor"]
    assert before["question"] and after["question"] == before["question"]
    assert before["order"][0] == "needs"
    assert before["sidebar_needs"] == [before["thread"]] and before["thread"] not in before["sidebar_nested"]
    for view in [before, after]:
        assert view["pending"] == 1 and not view["open_rows"]
        assert not view["row"].startswith("question-")
        assert view["labels"].count("Which period should I compare?") == 1
    assert not after["sidebar"]
    assert (home / "ui-restart.json").stat().st_mode & 0o777 == 0o600
    assert call(home, "snapshot", thread=after["thread"])["runs"][-1]["status"] == "waiting"
    print("Passed marked input, draft isolation, Return, menu and pinned question")

    # Grow only this isolated database between interface launches. An open
    # decision behind the first page must survive a restart and paging.
    with sqlite3.connect(home / "history.sqlite3") as db:
        # The other chat has a single answer taller than the viewport.
        response = ("## Summary\n\n" + "- One item in a long response.\n" * 94
                    + "\n~~~text\nExample\n~~~\n\n| Date | Total |\n| --- | ---: |\n"
                    + "".join(f"| Day {day} | 42 |\n" for day in range(10)))
        db.execute("UPDATE events SET text=? WHERE run=? AND kind='assistant'", (response, first[7]["run"]))
        db.executemany(
            "INSERT INTO events(run,kind,at,revision,text,data,source) "
            "VALUES(?, 'commentary', CAST(strftime('%s','now') AS INTEGER), 1, ?, '{}', NULL)",
            [(first[10]["run"], f"Sample {index}") for index in range(501)])
    db.close()
    second = interface(home, [
        {"cmd": "pressQuestion", "control": "collapse"},
        {"cmd": "editor", "expect": draft},
        {"cmd": "pressQuestion", "control": "expand"},
        {"cmd": "inspect"},
        # The waiting turn has its steps closed. Open them to read through them.
        {"cmd": "history", "level": "turn", "align": False},
        {"cmd": "scrollTranscript", "distance": 600},
        {"cmd": "scrollTranscript", "distance": 0},
        {"cmd": "history", "level": "note", "index": 125},
        {"cmd": "inspect"},
        {"cmd": "earlier"},
        {"cmd": "inspect"},
        {"cmd": "pressQuestion", "control": "back"},
        {"cmd": "pressQuestion", "control": "option-1"},
        {"cmd": "pressQuestion", "control": "submit"},
        {"cmd": "pressQuestion", "control": "skip-last"},
        {"cmd": "wait", "status": "completed"},
        {"cmd": "inspect"},
    ], accessibility=True)
    restored, reading, older, answered = [row for row in second if "pending" in row]
    assert not answered["sidebar_needs"] and before["thread"] in answered["sidebar_nested"]
    above, bottom = [row for row in second if "gap" in row]
    assert not above["pinned"] and above["gap"] > 60, above
    assert bottom["pinned"] and bottom["gap"] <= 60, bottom
    # Showing the jump button must not resize the scrolling surface mid-gesture.
    assert abs(above["height"] - bottom["height"]) < 1, (above, bottom)
    assert restored["healthy"] and not (home / "ui-restart.json").exists()
    assert restored["thread"] == before["thread"] and restored["question"] == before["question"]
    assert "Anything to highlight?" in restored["labels"]
    # The turn's views come with any page of it, however old they are.
    assert restored["earlier"] and restored["events"] == 500 and restored["artifacts"] == 4
    assert not older["earlier"] and older["events"] == older["unique"] == 501 + first[10]["events"]
    assert older["artifacts"] == 4 and older["question"] == restored["question"]
    # The live clock follows the latest step. Loading a page must preserve
    # the actual leading visible row, which can now be a commentary event.
    anchor = next(row["id"] for row in second if row.get("id", "").startswith("event-"))
    assert not older["open_rows"] and older["row"] == reading["row"] == anchor, (
        anchor, reading["row"], older["row"])
    assert not restored["sidebar"]
    chat = call(home, "snapshot", thread=restored["thread"])
    assert sum(e["kind"] == "answer" for e in chat["events"]) == 1
    assert answered["row_kinds"].count("question") == 1 and "said" not in answered["row_kinds"]
    assert len(chat["artifacts"]) == 4 and chat["questions"][0]["status"] == "answered"
    assert chat["questions"][0]["answers"] == {"range": "Last 30 days", "focus": None}
    print("Passed restart state, paging, service health, answer and skip delivery")
    # A small upward movement used to trigger a new height estimate and
    # snap back to the end. Scroll in both directions before returning.
    distances = (0, 22, 430, 90, 0)
    steps = [{"cmd": "show", "title": "Draft"}]
    for distance in distances:
        # Reading selectable cells as they reappear could recurse in AppKit.
        steps.extend([{"cmd": "scrollTranscript", "distance": distance}, {"cmd": "inspect"}])
    scroll = [frame for frame in interface(home, steps, accessibility=True) if "gap" in frame]
    for distance, frame in zip(distances, scroll):
        assert abs(frame["gap"] - distance) < 1, (distance, frame)
    assert not scroll[1]["pinned"] and scroll[-1]["pinned"]
    print("Passed small and large scrolls through a long answer")
    stop_during_question(home)
    tool_history(home, first[0])
    turn_line(home, first[0])
    long_turn(home, first[0])
    paging_out_beside_a_view(home, first[0])
    closing_while_output_arrives(home, first[0])
    compact_steps(home, first[0])
    live_update(home, first[0])
    agent_error(home, first[0])
    job_history(home, first[0])
    collapsed_header_after_followup(home, first[0])
    agent_history(home, first[0])
    agent_steps(home, first[0])
    changes_view(home)
    task_edits(home)


def stop_during_question(home):
    rows = interface(home, [
        {"cmd": "newChat"},
        {"cmd": "compose", "text": "Morning briefing", "mode": "persistent"},
        {"cmd": "wait", "status": "waiting"},
        {"cmd": "inspect"},
        {"cmd": "pressQuestion", "control": "stop"},
        {"cmd": "wait", "status": "cancelled"},
    ])
    before = rows[3]
    assert before["pending"] == 1 and not before["editor"]
    chat = call(home, "snapshot", thread=before["thread"])
    assert chat["questions"][0]["status"] == "obsolete"
    assert not any(item["kind"] == "answer" for item in chat["events"])
    print("Passed Stop with an open question and no implicit answer")


def tool_history(home, project):
    thread = call(home, "thread.create", project=project["id"], title="Tool details")["id"]
    # Keep a foreground tool in flight until the UI has inspected its status.
    script = [[
        {"name": "help", "args": {"name": "workspace"}},
        {"name": "workspace", "args": {"op": "bash", "timeout_secs": 30,
            "command": "while test ! -f inspected; do sleep 0.1; done"}},
    ], ["Ready"]]
    call(home, "send", thread=thread, text="fixture:" + json.dumps(script))
    show = {"cmd": "show", "thread": thread}
    wait_for(lambda: call(home, "snapshot", thread=thread)["runs"][0]["stage"] == "command",
             "Command did not start")
    live = interface(home, [show, {"cmd": "inspect"}])[1]
    (Path(project["path"]) / "inspected").touch()
    assert live["run_status"] == ["Working"], "Show one status in the transcript"
    assert live["row_kinds"] == ["user", "tail"], "Steps of a running turn start closed, under its line"
    result = interface(home, [
        show, {"cmd": "wait", "status": "completed"}, {"cmd": "inspect"},
        {"cmd": "history", "level": "turn", "align": False},
        {"cmd": "history", "level": "group", "align": False},
        {"cmd": "history", "level": "step", "align": False},
        {"cmd": "inspect"}])
    assert result[2]["run_status"] == ["header"]
    detail, chat = result[-3:-1]
    assert detail["id"] in chat["inline_details"] and not chat["inspector"]
    assert "timeout_secs" in detail["output"]
    print("Passed one live status and nested tool details above the completed reply")


def turn_line(home, project):
    """The line at the top of a turn names each stage, with its steps closed until asked."""
    def thought(title):
        return {"type": "reasoning", "summary": [
            {"type": "summary_text", "text": f"**{title}**\n\n" + "Checking the sample again. " * 80}]}

    def command(text, **more):
        return {"name": "workspace", "args": dict(op="bash", command=text, timeout_secs=60, **more)}

    def until(name):
        return f"while test ! -f {name}; do sleep 0.1; done"

    # The first command leaves one running in the background while the model
    # thinks. The second ends it. Each stage lasts until the check has seen it.
    script = [
        [thought("Reading the sample"), command(until("release"), background=True), command(until("first"))],
        [thought("Comparing the runs"), command("touch release; " + until("second"))],
        ["The median of the sample is 659 ms. " * 40],
    ]

    def status(label):
        return {"cmd": "turnStatus", "label": label}

    folder = Path(project["path"])
    for opened in [False, True]:
        for name in ["release", "first", "second"]:
            (folder / name).unlink(missing_ok=True)
        thread = call(home, "thread.create", project=project["id"], title=f"Turn line {opened}")["id"]
        view = {"cmd": "inspect"}
        steps = [{"cmd": "show", "thread": thread}, {"cmd": "compose", "text": "fixture:" + json.dumps(script)},
                 status("Thinking"), view, status("Working")]
        if opened:
            steps.append({"cmd": "history", "level": "turn", "align": False})
        # Reading further up while it works must not open its steps.
        steps += [view, {"cmd": "scrollTranscript", "distance": 300}, {"cmd": "inspect"},
                  {"cmd": "scrollTranscript", "distance": 0}, {"cmd": "touch", "path": str(folder / "first")},
                  status("Thinking"), view, status("Working"), view, {"cmd": "touch", "path": str(folder / "second")},
                  status("Writing a reply"), view, status("header"), view]
        report = interface(home, steps)
        views = [row for row in report if "row_kinds" in row]
        away = next(row for row in report if "gap" in row)
        assert away["gap"] > 60 and not away["pinned"], away
        thinking, working, scrolled, again, _, writing, done = views
        assert thinking["row_kinds"][:2] == ["user", "tail"], thinking["row_kinds"]
        assert again["running"], "A command should still run behind the second thought"
        for seen in views:
            kinds = seen["row_kinds"]
            assert kinds[:2] in (["user", "tail"], ["user", "header"]), kinds
            steps_shown = {"summary", "command", "group"} & set(kinds)
            assert bool(steps_shown) == (opened and seen is not thinking and seen is not done), (opened, kinds)
        assert "answer" in writing["row_kinds"] and "answer" in done["row_kinds"]
        assert done["run_status"] == ["header"]
    print("Passed Thinking, Working, Writing a reply and Worked for on one line, with steps folded on completion")


def long_turn(home, project):
    """A turn of more steps than a page keeps its messages, and opening it stays in place."""
    def command(text):
        return {"name": "workspace", "args": dict(op="bash", command=text, timeout_secs=60)}

    notes = {"type": "message", "role": "assistant", "phase": "commentary", "repeat": 400,
             "content": [{"type": "output_text", "text": "Sample.", "annotations": []}]}
    # Wait on a question so the turn keeps its disclosure while we page through it.
    ask = {"name": "ask", "args": {"questions": [{"id": "range", "title": "Which days?"}]}}
    wait = {"name": "wait", "args": {"for": "answer"}}
    script = [[command("while test ! -f steer; do sleep 0.1; done")],
              [notes, command("true")], [notes, command("true")], [notes, ask, wait]]
    go = Path(project["path"]) / "steer"
    go.unlink(missing_ok=True)
    thread = call(home, "thread.create", project=project["id"], title="Long turn")["id"]
    call(home, "send", thread=thread, text="fixture:" + json.dumps([["Earlier answer. " * 40]]))
    wait_for(lambda: call(home, "snapshot", thread=thread)["runs"][-1]["status"] == "completed",
             "The first turn did not finish")

    view, click = {"cmd": "inspect"}, {"cmd": "clickTurn"}
    steer = "Also check the slowest run."
    # The messages arrive while the chat follows the end, so old steps are paged out.
    followed = interface(home, [
        {"cmd": "show", "thread": thread}, {"cmd": "compose", "text": "fixture:" + json.dumps(script)},
        {"cmd": "turnStatus", "label": "Working"}, {"cmd": "compose", "text": steer}, view,
        {"cmd": "touch", "path": str(go), "after": 2}, {"cmd": "wait", "status": "waiting", "timeout": 120}, view],
        timeout=150)
    queued, trimmed = [row for row in followed if "lines" in row]
    events = call(home, "snapshot", thread=thread)["events"]
    delivered = next(e for e in events if e["kind"] == "user" and e["text"] == steer)
    assert queued["followups"] == 1 and delivered["at"] >= delivered["data"]["sent_at"] + 2, delivered
    reloaded = interface(home, [{"cmd": "show", "thread": thread}, view, click, view, click, view,
                                {"cmd": "earlier"}, view])
    closed, opened, again, older = [row for row in reloaded if "lines" in row]
    for seen in [trimmed, closed]:
        assert seen["earlier"] and seen["events"] < 1000 and seen["kept"], seen["row_kinds"]
        first, sent = [line for line in seen["lines"] if line["at"]][-2:]
        assert first["rewind"] and first["copy"] and first["at"] <= delivered["data"]["sent_at"], first
        assert sent == {"text": steer, "at": delivered["data"]["sent_at"], "rewind": False, "copy": True}
        assert seen["row_kinds"] == ["user", "tail", "user"], seen["row_kinds"]
    assert closed["events"] == 500
    # Both clicks leave the turn's line where it was, though the chat followed its end.
    before, after = [row for row in reloaded if "clicked" in row]
    assert abs(before["before"] - before["after"]) < 2 and not before["clicked"], before
    assert abs(after["before"] - after["after"]) < 2, after
    assert opened["row_kinds"].count("note") > 100 and again["pinned"], (again["row_kinds"], again["pinned"])
    # A closed turn gains nothing from a page of its steps, so paging goes on to the turn before it.
    assert not older["earlier"] and older["events"] == older["unique"] == len(events), older["events"]
    assert older["row_kinds"] == ["user", "header", "answer", "user", "tail", "user"] \
        or older["row_kinds"] == ["user", "answer", "user", "tail", "user"], older["row_kinds"]
    # A passage found by a search from the middle of the steps brings the turn's messages too.
    report = interface(home, [{"cmd": "show", "thread": thread},
                              {"cmd": "openMessage", "event": events[len(events) // 2]["id"]}, view])
    found = [row for row in report if "lines" in row][-1]
    assert found["kept"] and any(line["at"] and line["at"] <= delivered["data"]["sent_at"] and line["rewind"]
                                 for line in found["lines"]), (found["kept"], found["lines"])
    call(home, "cancel", run=call(home, "snapshot", thread=thread)["runs"][-1]["id"])
    print("Passed messages and paging in a turn longer than a page, and steady lines on a click")


def paging_out_beside_a_view(home, project):
    """A reopened long turn goes on paging out old steps with an older view kept beside them."""
    def command(text):
        return {"name": "workspace", "args": dict(op="bash", command=text, timeout_secs=60)}

    notes = {"type": "message", "role": "assistant", "phase": "commentary", "repeat": 400,
             "content": [{"type": "output_text", "text": "Sample.", "annotations": []}]}
    view = {"name": "artifact", "args": {"type": "chart", "title": "Sample", "description": "Sample chart.",
                                         "data": {"labels": ["a"], "series": [{"name": "s", "values": [1]}]}}}
    go = Path(project["path"]) / "more"
    go.unlink(missing_ok=True)
    script = [[view], [notes, command("true")], [notes, command("while test ! -f more; do sleep 0.1; done")],
              [notes, command("true")], [notes, {"name": "wait", "args": {"seconds": 3600, "for": "timer"}}]]
    thread = call(home, "thread.create", project=project["id"], title="Long turn with a view")["id"]
    call(home, "send", thread=thread, text="fixture:" + json.dumps(script))
    wait_for(lambda: len(call(home, "snapshot", thread=thread)["events"]) > 800, "The steps did not arrive")
    report = interface(home, [
        {"cmd": "show", "thread": thread}, {"cmd": "inspect"}, {"cmd": "touch", "path": str(go)},
        {"cmd": "wait", "status": "waiting", "timeout": 120}, {"cmd": "inspect"}], timeout=150)
    opened, later = [row for row in report if "lines" in row]
    total = len(call(home, "snapshot", thread=thread)["events"])
    assert total > 1500 and opened["events"] == 500 and opened["artifacts"] == 1, (total, opened["events"])
    assert later["events"] < 1000 and later["artifacts"] == 1 and later["kept"] >= 2, \
        (later["events"], later["artifacts"], later["kept"])
    call(home, "cancel", run=call(home, "snapshot", thread=thread)["runs"][-1]["id"])
    print("Passed paging out old steps beside a kept view")


def closing_while_output_arrives(home, project):
    """Steps closed at the end of a chat leave it following the reply that goes on."""
    def command(text):
        return {"name": "workspace", "args": dict(op="bash", command=text, timeout_secs=60)}

    thread = call(home, "thread.create", project=project["id"], title="Closing steps")["id"]
    call(home, "send", thread=thread, text="fixture:" + json.dumps([["Earlier answer.\n\n" * 100]]))
    wait_for(lambda: call(home, "snapshot", thread=thread)["runs"][-1]["status"] == "completed",
             "The first turn did not finish")
    script = [[command("sleep 60")]]
    report = interface(home, [
        {"cmd": "show", "thread": thread}, {"cmd": "compose", "text": "fixture:" + json.dumps(script)},
        {"cmd": "turnStatus", "label": "Working"}, {"cmd": "clickTurn"},
        {"cmd": "scrollTranscript", "distance": 0},
        {"cmd": "clickTurn", "grow": True}])
    at_end = next(row for row in report if "gap" in row)
    opened, closed = [row for row in report if "clicked" in row]
    assert at_end["pinned"] and not opened["open"] and closed["open"] and closed["clicked"], (at_end, closed)
    call(home, "cancel", run=call(home, "snapshot", thread=thread)["runs"][-1]["id"])
    print("Passed following new output after steps are closed at the end of a chat")


def compact_steps(home, project):
    """Public summaries share one group with work. An update separates it from a failed command."""
    thread = call(home, "thread.create", project=project["id"], title="Updates")["id"]
    summary = {"type": "reasoning", "summary": [{"type": "summary_text", "text": "**Checking files**"}]}
    command = {"name": "workspace", "args": {"op": "bash", "command": "true"}}
    update = {"type": "message", "role": "assistant", "phase": "commentary",
              "content": [{"type": "output_text", "text": "I found the files.", "annotations": []}]}
    failed = {"name": "workspace", "args": {"op": "bash", "command": "seq 1 5; exit 1", "status": "Check the output"}}
    script = [[summary, command], [summary, command], [update, failed], ["Done."]]
    call(home, "send", thread=thread, text="fixture:" + json.dumps(script))
    wait_for(lambda: call(home, "snapshot", thread=thread)["runs"][0]["status"] == "completed", "No reply")
    view = {"cmd": "inspect"}
    result = interface(home, [
        {"cmd": "show", "thread": thread}, {"cmd": "history", "level": "turn", "align": False}, view,
        {"cmd": "history", "level": "command", "open": False, "align": False},
        {"cmd": "history", "level": "group", "align": False}, view])
    closed, failure, group, opened = result[2:6]
    assert closed["row_kinds"][2:] == ["group", "note", "command", "answer"], closed["row_kinds"]
    assert group["summary"] == "Checking files · 4 steps" and opened["row_kinds"].count("summary") == 2, opened["row_kinds"]
    assert failure["time"] == "exit 1" and failure["summary"] == "Check the output", failure
    [height] = [height for name, _, height in closed["list"]["shown"] if name == failure["id"]]
    assert height <= 26 and not closed["list"]["wrong"], height
    print("Passed mixed steps, commentary and a one-line failed command")


def live_update(home, project):
    """A running command stays in its group across completion and is accessible when expanded."""
    thread = call(home, "thread.create", project=project["id"], title="Live update")["id"]

    def command(text):
        return {"name": "workspace", "args": {"op": "bash", "command": text, "timeout_secs": 60}}

    update = {"type": "message", "role": "assistant", "phase": "commentary",
              "content": [{"type": "output_text", "text": "I found the files.", "annotations": []}]}
    code = {"name": "workspace", "args": {"op": "code", "script": "return 42", "status": "Calculate total"}}
    memory = {"name": "memory", "args": {"op": "search", "query": "total", "status": "Check stored totals"}}
    # The fixture signal must stay outside the observed project. This turn
    # exercises a command with no file edits.
    checked = home / "checked"
    wait = f'while test ! -f "{checked}"; do sleep 0.1; done'
    script = [[code, memory, command("true")], [update, command("exit 1"), command(wait)], ["Done."]]
    call(home, "send", thread=thread, text="fixture:" + json.dumps(script))
    wait_for(lambda: any(wait in (e["data"].get("command") or "")
                         for e in call(home, "snapshot", thread=thread)["events"] if e["kind"] == "tool"),
             "The last command did not start")
    show, view = {"cmd": "show", "thread": thread}, {"cmd": "inspect"}
    group = {"cmd": "history", "level": "group", "align": False}
    result = interface(home, [show, view, group, dict(group, index=1), view,
                              {"cmd": "touch", "path": str(checked)},
                              {"cmd": "wait", "status": "completed"}, view,
                              {"cmd": "history", "level": "turn", "align": False}, view, group, view,
                              {"cmd": "history", "level": "command", "align": False, "open": False}])
    live, first, second, expanded = result[1:5]
    assert live["row_kinds"] == ["user", "tail", "group", "note", "group"], live["row_kinds"]
    assert first["summary"] == "Check stored totals · 3 steps" and second["summary"].endswith(" · 2 steps"), (first, second)
    assert expanded["row_kinds"].count("command") == 4, expanded["row_kinds"]
    done, history, details = result[7:12:2]
    assert done["row_kinds"] == ["user", "header", "answer"], done["row_kinds"]
    assert history["row_kinds"] == ["user", "header", "group", "note", "group", "answer"], history["row_kinds"]
    assert [row for row in live["list"]["rows"] if row.startswith("group-")] == [first["id"], second["id"]]
    assert [row for row in history["list"]["rows"] if row.startswith("group-")] == [first["id"], second["id"]]
    assert result[10]["summary"] == first["summary"]
    assert details["row_kinds"].count("command") == 2, details["row_kinds"]
    assert result[-2]["summary"] == "Calculate total", result[-2]
    print("Passed live progress, automatic collapse on completion and reopening one group")


def agent_error(home, project):
    """An agent's error shows while the turn works, and is a step of it afterwards."""
    wait = {"name": "wait", "args": {"seconds": 3600, "for": "timer"}}
    script = [[{"name": "agent", "args": {"task": "fixture:!", "files": []}},
               {"name": "wait", "args": {"seconds": 3600, "for": "child"}}], [wait]]
    thread = call(home, "thread.create", project=project["id"], title="Agent error")["id"]
    call(home, "send", thread=thread, text="fixture:" + json.dumps(script))
    wait_for(lambda: call(home, "snapshot", thread=thread)["runs"][0]["status"] == "waiting"
             and any(e["kind"] == "error" for e in call(home, "snapshot", thread=thread)["events"]),
             "The agent did not fail")
    view = [{"cmd": "show", "thread": thread}, {"cmd": "inspect"}]
    working = [row for row in interface(home, view) if "row_kinds" in row][-1]
    call(home, "cancel", run=call(home, "snapshot", thread=thread)["runs"][0]["id"])
    done = [row for row in interface(home, view) if "row_kinds" in row][-1]
    assert "error" in working["row_kinds"] and "error" not in done["row_kinds"], \
        (working["row_kinds"], done["row_kinds"])
    print("Passed an agent's error shown while the turn works and closed with its steps afterwards")


def agent_history(home, project):
    thread = call(home, "thread.create", project=project["id"], title="Startup review")["id"]
    call(home, "send", thread=thread, text="Check the five startup times with another agent.",
         model="fixture-mini", effort="high")
    wait_for(lambda: call(home, "snapshot", thread=thread)["runs"][0]["status"] == "completed",
             "The sample did not finish")
    snapshot = call(home, "snapshot", thread=thread)
    [agent] = snapshot["subagents"]
    assert agent["status"] == "completed" and "659 ms" in agent["summary"]
    assert all(item["effort"] == "high" and item["model"] == "fixture-mini" for item in snapshot["runs"])
    view = {"cmd": "inspect"}
    draft = "I’m still writing."
    result = interface(home, [
        view, {"cmd": "show", "thread": thread}, {"cmd": "editor", "text": draft, "focus": True},
        {"cmd": "show", "page": "activity"}, view,
        {"cmd": "show", "page": "subagent"}, view, {"cmd": "toggleBrowser"}, view,
        {"cmd": "toggleBrowser"}, {"cmd": "editor", "expect": draft},
        {"cmd": "newChat"}, view])
    before, panel, transcript, browser, empty = [row for row in result if "activity" in row]
    assert panel["model"] == "fixture-mini" and panel["effort"] == "high"
    assert empty["model"] == "gpt-6.3-astra"
    assert thread in before["unread"] and thread not in panel["unread"] and thread not in empty["unread"]
    assert panel["activity"] and panel["editor_focused"] and transcript["editor_focused"]
    assert panel["inspector"] and transcript["inspector"] and browser["inspector"]
    assert browser["workspace_attached"] and browser["activity_id"] == transcript["activity_id"] == agent["id"]
    assert empty["activity"] and empty["unsent"] and not empty["subagents"] and "activity_id" not in empty
    print("Passed agent, focus, simultaneous browsing and activity isolation in a new draft")

    back = {"cmd": "click", "x": 946, "y": 26}
    def tab(name):
        return {"cmd": "layout", "action": "tab", "args": {"group": name}}

    result = interface(home, [
        {"cmd": "show", "thread": thread}, {"cmd": "capture", "name": "start", "width": 1280, "height": 860, "sidebar": False},
        {"cmd": "history", "level": "turn", "align": False}, view,
        {"cmd": "click", "row": "return-", "x": 65}, view, back, view,
        tab("changes"), view, tab("memory"), view,
        {"cmd": "show", "page": "subagent"}, {"cmd": "escape"}, view,
    ], accessibility=True)
    expanded, detail, activity, changes, memory, escaped = [row for row in result if "row_kinds" in row]
    [height] = [height for name, _, height in expanded["list"]["shown"] if name.startswith("return-")]
    assert height <= 26, height
    assert detail.get("activity_id") == agent["id"] and "activity_id" not in activity
    assert "Back to activity" in detail["labels"]
    # The chat toolbar also has a panel toggle.
    assert detail["labels"].count("Hide panel") + 1 == activity["labels"].count("Hide panel")
    assert [row["tab"] for row in (activity, changes, memory)] == ["activity", "changes", "memory"]
    assert escaped["tab"] == "activity" and "activity_id" not in escaped
    assert "Run timeline" not in activity["labels"]
    print("Passed one-line return, agent detail, Back to the activity list, Changes and Memory")


def agent_steps(home, project):
    """The inspector folds adjacent child steps without swallowing a progress update."""
    thread = call(home, "thread.create", project=project["id"], title="Child steps")["id"]
    command = {"name": "workspace", "args": {"op": "bash", "command": "true", "status": "Check sample files"}}
    update = {"type": "message", "role": "assistant", "phase": "commentary",
              "content": [{"type": "output_text", "text": "Files ready.", "annotations": []}]}
    last = {"name": "memory", "args": {"op": "search", "query": "sample", "status": "Check saved samples"}}
    child = "fixture:" + json.dumps([[command, command], [update, last], ["Checked."]])
    script = [[{"name": "agent", "args": {"task": child, "files": []}},
               {"name": "wait", "args": {"for": "child"}}], ["Done."]]
    call(home, "send", thread=thread, text="fixture:" + json.dumps(script))
    wait_for(lambda: call(home, "snapshot", thread=thread)["runs"][0]["status"] == "completed", "No reply")
    report = interface(home, [{"cmd": "show", "thread": thread}, {"cmd": "keys", "keys": []},
                              {"cmd": "show", "page": "subagent"},
                              {"cmd": "probe", "seconds": 1}, {"cmd": "inspect"}], accessibility=True)
    labels = report[-2]["labels"]
    assert "Check sample files · 2 steps" in labels and "Check saved samples" in labels, labels
    assert "Check sample files" not in labels
    print("Passed grouped subagent steps separated by an update")


def changes_view(home):
    """Automatic Git selection stays local to a folder edited in place."""
    with tempfile.TemporaryDirectory(prefix="helix-review-", dir="/tmp") as directory:
        path = Path(directory).resolve()
        subprocess.run(["git", "init", "-q", str(path)], check=True)
        project = call(home, "project.create", name="Review folder", path=str(path))["id"]
        thread = call(home, "thread.create", project=project, title="Review folder")["id"]
        for trusted in (True, False):
            call(home, "project.trust", project=project, trusted=trusted)
            # AppKit can remember Git from a previous fixture even with a fresh HOME.
            # Start with Review so the trusted folder has to override that choice.
            report = interface(home, [{"cmd": "show", "thread": thread}, {"cmd": "keys", "keys": []},
                                      {"cmd": "layout", "action": "tab", "args": {"group": "changes"}},
                                      {"cmd": "probe", "seconds": 1}, {"cmd": "inspect"}], accessibility=True,
                               arguments=("-HelixChangesView", "review"))
            labels = report[-2]["labels"]
            assert ("Commit" in labels) == trusted and ("Review…" in labels) != trusted, labels
    print("Passed Git in trusted folders and Review with a working copy")


def task_edits(home):
    """A file click follows this task, even in a plain folder edited again after the reply."""
    with tempfile.TemporaryDirectory(prefix="helix-turn-", dir="/tmp") as directory:
        folder = Path(directory).resolve()
        original = "let before = 1\nlet a = 1\nlet b = 2\nlet c = 3\n"
        source = folder / "B.swift"
        source.write_text(original)
        project = call(home, "project.create", name="Task edits", path=str(folder))["id"]
        call(home, "project.trust", project=project, trusted=True)
        thread = call(home, "thread.create", project=project, title="Task edits")["id"]
        command = ("printf 'let after = 1\\nlet extra = 2\\nlet a = 1\\nlet b = 2\\nlet c = 3\\n' > B.swift; "
                   "for file in A C D; do echo 'let value = 1' > \"$file.swift\"; done")
        script = [[{"name": "workspace", "args": {"op": "bash", "command": command}}], ["Updated."]]
        call(home, "send", thread=thread, text="fixture:" + json.dumps(script))

        def run():
            return call(home, "snapshot", thread=thread)["runs"][0]

        wait_for(lambda: run()["status"] == "completed", "No reply")
        summary = run()["changes"]
        assert (summary["count"], summary["added"], summary["removed"]) == (4, 5, 1), summary
        later = "// A later edit\n"
        source.write_text(source.read_text() + later)
        view = {"cmd": "inspect"}
        settle = {"cmd": "probe", "seconds": 1}
        rows = interface(home, [
            # Attach the accessibility client before presenting the transcript's hosted views.
            view, {"cmd": "show", "thread": thread}, {"cmd": "resize", "width": 1420, "height": 880}, view,
            {"cmd": "layout", "action": "tab", "args": {"group": "changes"}}, settle, view,
            {"cmd": "closePanels"}, {"cmd": "pressQuestion", "control": "turn-file-B.swift"}, settle, view,
            {"cmd": "pressQuestion", "control": "task-undo"}, settle, view,
        ], accessibility=True)
        card, inspector, wide, undone = [row for row in rows[1:] if "row_kinds" in row]
        assert card["row_kinds"][-2:] == ["answer", "edits"], card["row_kinds"]
        assert {"Edited 4 files", "5 lines added, 1 line removed", "Show 1 more file"} <= set(card["labels"]), card["labels"]
        assert inspector["tab"] == "changes" and "Unified" in inspector["labels"], inspector["labels"]
        assert "Added D.swift, 1 line added, 0 lines removed" in inspector["labels"], inspector["labels"]
        assert wide["browser"] and "Ask Astra about old line 1" in wide["labels"], wide["labels"]
        assert "Undo file edits" not in undone["labels"], undone["labels"]
        assert run()["changes"]["undone"] and source.read_text() == original + later
        assert not any((folder / name).exists() for name in ("A.swift", "C.swift", "D.swift"))
    print("Passed task edit totals, non-Git inspector, selected workspace diff and file-only undo")


def job_history(home, project):
    # The queued job uses the executor name. Its later receipt must update
    # the same command, without breaking the group or hiding an earlier failure.
    thread = call(home, "thread.create", project=project["id"], title="Job history")["id"]
    prompt = "fixture:" + json.dumps([[
        {"name": "workspace", "args": {"op": "bash", "command": "exit 23"}},
        {"name": "workspace", "args": {
            "op": "bash", "background": True, "timeout_secs": 30,
            "status": "Checking the job history",
            "command": "while test ! -f finish; do sleep 0.1; done; printf 'done'"}},
        {"name": "wait", "args": {"for": "job"}},
    ], ["Finished"]])
    call(home, "send", thread=thread, text=prompt)
    show = {"cmd": "show", "thread": thread}
    group = {"cmd": "history", "level": "group"}
    operation = {"cmd": "history", "level": "command", "index": 1}
    pending = interface(home, [show, {"cmd": "wait", "status": "waiting"}, {"cmd": "inspect"}, group, operation])
    waiting = next(row for row in pending if "row_kinds" in row)
    assert waiting["row_kinds"] == ["user", "group"], waiting["row_kinds"]
    assert pending[-3]["summary"] == "Checking the job history · 2 steps"
    assert pending[-2]["status"] == "running"
    assert not pending[-2]["time"], "The launch receipt must not replace the live clock"
    [live] = call(home, "snapshot", thread=thread)["background_commands"]
    assert live["controllable"] and live["event"]["data"]["job"] == live["id"]
    assert live["event"]["data"]["title"] == "Checking the job history"
    assert live["title"].startswith("while test") and not live["interactive"]
    (Path(project["path"]) / "finish").touch()
    done = interface(home, [show, {"cmd": "wait", "status": "completed"},
                           {"cmd": "history", "level": "turn"}, group, operation,
                           {"cmd": "history", "level": "command", "index": 0}])
    assert done[-4]["summary"] == "Checking the job history · 2 steps"
    assert done[-3]["id"] == pending[-2]["id"] and done[-3]["status"] == "success"
    assert call(home, "snapshot", thread=thread)["runs"][0]["usage"]["requests"] == 2
    assert done[-3]["source"] and done[-2]["status"] == "failed" and done[-2]["exit"] == 23
    [finished] = call(home, "snapshot", thread=thread)["background_commands"]
    assert finished["status"] == "completed" and not finished["controllable"]
    assert finished["event"]["data"]["source_id"] == done[-3]["source"]
    print("Passed paired command history across a queued job and a failed command")


def collapsed_header_after_followup(home, project):
    """A collapsed completed turn keeps its Worked-for line above the final reply, not above a follow-up message."""
    thread = call(home, "thread.create", project=project["id"], title="Follow-up header")["id"]
    script = [
        [{"name": "workspace", "args": {"op": "bash", "command": "echo first"}},
         {"name": "wait", "args": {"seconds": 3600, "for": "timer"}}],
        [{"name": "workspace", "args": {"op": "bash", "command": "echo second"}}],
        ["All stopped."],
    ]
    view, click = {"cmd": "inspect"}, {"cmd": "clickTurn"}
    report = interface(home, [
        {"cmd": "show", "thread": thread},
        {"cmd": "compose", "text": "fixture:" + json.dumps(script)},
        {"cmd": "wait", "status": "waiting"},
        {"cmd": "compose", "text": "Stop it now"},
        {"cmd": "wait", "status": "completed"},
        view, click, view, click, view,
    ])
    closed, opened, again = [row for row in report if "row_kinds" in row]
    assert closed["row_kinds"] == ["user", "user", "header", "answer"], closed["row_kinds"]
    assert opened["row_kinds"][:2] == ["user", "header"] and "said" in opened["row_kinds"], opened["row_kinds"]
    assert opened["row_kinds"][-1] == "answer", opened["row_kinds"]
    assert again["row_kinds"] == closed["row_kinds"], again["row_kinds"]
    print("Passed collapsed Worked-for header placement after a follow-up message")


def chat_shortcuts_and_paste(home):
    thread = call(home, "thread.create", title="Shortcut target")["id"]
    view = {"cmd": "inspect"}
    def shortcut(key):
        return {"cmd": "shortcut", "key": key}
    timer = "fixture:" + json.dumps([[{"name": "wait", "args": {"seconds": 3600, "for": "timer"}}], ["Done."]])
    tasks = [
        {"cmd": "show", "thread": thread}, {"cmd": "controls"}, {"cmd": "sidebarShortcut"}, shortcut("f"),
        {"cmd": "show", "page": "scheduled"}, shortcut("1"), view,
        # Start with a single new tab, independent of documents restored from earlier scenarios.
        {"cmd": "closePanels", "tabs": True}, {"cmd": "toggleBrowser"}, view, shortcut("w"),
    ]
    # The controls probe measures the title bar while the window is ordered out.
    if "--offscreen" in sys.argv:
        tasks.remove({"cmd": "controls"})
    for action in [{"cmd": "wake"}, shortcut("."), {"cmd": "pasteImage"}]:
        tasks.extend([{"cmd": "compose", "text": timer}, {"cmd": "wait", "status": "waiting"}])
        if action["cmd"] == "wake":
            tasks.extend([{"cmd": "editor", "text": "After the timer.", "focus": True},
                          {"cmd": "keys", "keys": ["cmd+shift+return"]},
                          {"cmd": "editor", "expect": ""},
                          {"cmd": "snapshot", "args": {"thread": thread}}])
        tasks.append(action)
        if action["cmd"] == "pasteImage":
            tasks.append({"cmd": "compose", "text": ""})
        tasks.append({"cmd": "wait", "status": "cancelled" if action["cmd"] == "shortcut" else "completed"})
    report = interface(home, tasks)
    queued = next(row for row in report if isinstance(row.get("followups"), list))
    assert queued["runs"][-1]["status"] == "waiting"
    message, = queued["followups"]
    assert (message["delivery"], message["text"]) == ("after_turn", "After the timer.")
    chat, hub = [row for row in report if "editor" in row]
    assert chat["thread"] == hub["thread"] == thread
    assert hub["workspace_attached"] and hub["tabs"] == 1 and not hub["web_resident"]
    assert not list((home / "draft-images").glob("*/*.png"))
    with sqlite3.connect(home / "history.sqlite3") as db:
        assert db.execute("SELECT count(*) FROM memory_blocks WHERE label='Pasted image.png' AND binary=1").fetchone()[0] == 1
    if "--offscreen" not in sys.argv:
        print("Passed window controls in a hidden window")
    print("Passed Chat, Find, Close Tab, Stop, Queue After Current Task, Wake and TIFF paste")


def custom_theme(home):
    # A theme accepted by the service must survive the first Mac refresh.
    thread = call(home, "thread.create", title="Custom theme")["id"]
    theme = {"id": "tide", "name": "Tide", "light": {"mint": "#004466"}, "dark": {"mint": "#88CCEE"}}
    args = {"op": "set", "theme": "tide", "custom_theme": theme, "accent": "#C93096", "accent_send": True}
    call(home, "send", thread=thread, text="fixture:" + json.dumps([[{"name": "config", "args": args}], ["Done."]]))
    wait_for(lambda: call(home, "snapshot", thread=thread)["runs"][-1]["status"] == "completed",
             "Theme update did not finish")
    assert call(home, "snapshot")["appearance"]["theme"] == "tide"
    draft = "Keep this draft across a theme change."
    rows = interface(home, [
        {"cmd": "show", "thread": thread},
        {"cmd": "compose", "draft": True, "text": draft},
        {"cmd": "inspect"},
        {"cmd": "snapshot"},
        {"cmd": "style", "id": "instrument"},
        {"cmd": "editor", "expect": draft},
    ])
    assert rows[3]["appearance"]["theme"] == "tide", "The Mac discarded a valid custom theme"
    assert rows[2]["theme"] == "tide"
    saved = call(home, "snapshot")["appearance"]
    assert saved["theme"] == "instrument" and saved["accent"] == "#C93096" and saved["accent_send"]
    print("Passed custom theme activation, draft retention and appearance sync")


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
            chat_shortcuts_and_paste(home)
            custom_theme(home)
            call(home, "stop")
            assert service.wait(timeout=15) == 0
        finally:
            if service.poll() is None:
                service.terminate()
                service.wait(timeout=10)


if __name__ == "__main__":
    main()
