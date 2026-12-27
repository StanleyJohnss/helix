#!/usr/bin/env python3
"""Keys and clicks sent only to the fixture window. See ../README.md#checks."""
import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import threading

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "scripts"))
import load
from load import call, launch, wait_for

WIDE = {"cmd": "capture", "name": "window", "width": 1280, "height": 820, "dark": False, "sidebar": True}
LOOK = {"cmd": "keys", "keys": []}
AX = {"cmd": "inspect", "accessibility": True}


def keys(*names):
    return {"cmd": "keys", "keys": list(names)}


def click(x, y):
    """A point of the window size above, from its top left corner."""
    return {"cmd": "click", "x": x, "y": y}


def interface(home, *steps, accessibility=False, arguments=()):
    script = home / "smoke.json"
    script.write_text(json.dumps([*steps, {"cmd": "quit"}]))
    ui = launch(home, "Helix", arguments=arguments, HELIX_UI_SMOKE=str(script),
                HELIX_UI_CHECK_AX="1" if accessibility else "0")
    try:
        status = ui.wait(timeout=60)
    finally:
        if ui.poll() is None:
            ui.terminate()
            ui.wait(timeout=10)
    report = json.loads((home / "smoke-results.json").read_bytes())
    if status:
        raise RuntimeError(f"UI stopped at command {len(report)}: {report[-1]}")
    return report[:len(steps)]


def chat(home, title):
    return call(home, "thread.create", title=title)["id"]


def asking(home, title="Ask"):
    thread = chat(home, title)
    call(home, "send", thread=thread, text="Morning briefing", mode="local")
    wait_for(lambda: call(home, "snapshot", thread=thread)["runs"][-1]["status"] == "waiting", "No question", 20)
    return thread


def expect(state, **wanted):
    found = {key: state.get(key) for key in wanted}
    assert found == wanted, f"expected {wanted}, found {found}"


def press(name):
    """Press exactly one Helix control in the fixture window using its accessibility action."""
    return {"cmd": "pressAX", "control": name}


def control(state, name):
    """Match an actual accessible control, independent of position and translated titles."""
    found = [item for item in state["ax"] if item["id"] == "helix." + name]
    assert len(found) == 1, (name, found, [item["id"] for item in state["ax"]])
    return found[0]


def accessible_editor(home):
    """Read the editor, model, attachment and send actions through the process AX tree."""
    rows = interface(home, WIDE, {"cmd": "newChat"},
                     {"cmd": "editor", "text": "Draft", "keepCaret": True, "focus": True}, AX,
                     {"cmd": "pasteImage"}, AX, accessibility=True)
    draft, paste = rows[3], rows[5]
    expect(control(draft, "composer.message"), label="Message Helix", value="Draft")
    expect(control(draft, "composer.attach"), label="Attach files or folders", role="AXButton")
    expect(control(draft, "composer.send"), label="Send message", enabled="1")
    assert control(draft, "composer.model")["value"]
    assert control(draft, "composer.attach")["help"]
    remove, = [item for item in paste["ax"] if item["id"].startswith("helix.attachment.remove.")]
    expect(remove, role="AXButton", label="Remove Screen 1")
    assert "draft" in remove["help"], remove


def accessible_navigation(home):
    """The existing row and tab keep their identity. Modal overlays hide covered controls."""
    thread = chat(home, "Orbit")
    rows = interface(home, WIDE, {"cmd": "show", "thread": thread}, AX,
                     {"cmd": "show", "page": "activity"}, AX, keys("cmd+f", "a"), AX,
                     keys("cmd+shift+K"), AX, keys("escape", "escape"),
                     dict(WIDE, width=640, height=580, sidebar=False), AX, accessibility=True)
    expect(control(rows[2], "sidebar.chat." + thread), label="Orbit", selected="1")
    expect(control(rows[2], "sidebar.section.chats"), label="Chats", value="Expanded")
    expect(control(rows[4], "inspector.tab.activity"), label="Activity", selected="1")
    expect(control(rows[4], "inspector.tab.memory"), label="Memory")
    expect(control(rows[6], "sidebar.searchField"), role="AXTextField", value="a")
    expect(control(rows[8], "quickOpen.search"), role="AXTextField")
    expect(control(rows[8], "quickOpen.result.command.newChat"), label="New Chat")
    assert all(item["id"].startswith("helix.quickOpen") for item in rows[8]["ax"]), rows[8]["ax"]
    expect(control(rows[-1], "inspector.close"), label="Hide panel")
    assert not any(item["id"].startswith("helix.composer.") for item in rows[-1]["ax"]), [item["id"] for item in rows[-1]["ax"]]


def git_review(home):
    """Open Git from Review, inspect a diff through accessibility and return without staging the file."""
    with tempfile.TemporaryDirectory(prefix="helix-review-", dir="/tmp") as directory:
        path = Path(directory).resolve()
        subprocess.run(["git", "init", "-q", str(path)], check=True)
        (path / "report.md").write_text("# Notes\n")
        project = call(home, "project.create", name="Report", path=str(path))["id"]
        thread = call(home, "thread.create", project=project, title="Review")["id"]
        call(home, "project.trust", project=project, trusted=False)
        rows = interface(home, WIDE, {"cmd": "show", "thread": thread}, {"cmd": "git", "op": "status"}, AX,
                         press("git.review.false.report.md"), AX, press("git.back"), AX,
                         accessibility=True, arguments=("-HelixChangesView", "review"))
        expect(control(rows[3], "changes.tab.git"), selected="1")
        expect(control(rows[3], "git.message"), label="Commit message")
        expect(control(rows[5], "git.back"), label="Back to Files")
        expect(control(rows[7], "git.stage.false.report.md"), label="Stage report.md")
        expect(control(rows[7], "git.commit"), enabled="0")
        assert not subprocess.check_output(["git", "diff", "--cached", "--name-only"], cwd=path)


def accessible_question(home):
    """The selected option and enabled Next action change together without a submission."""
    rows = interface(home, WIDE, {"cmd": "show", "thread": asking(home)}, AX,
                     {"cmd": "pressQuestion", "control": "option-0"}, AX, accessibility=True)
    before, after = rows[2], rows[4]
    expect(control(before, "ask.header"), label="Question 1 of 2", role="AXHeading")
    expect(control(before, "ask.collapse"), label="Collapse question")
    assert control(before, "ask.collapse")["help"]
    expect(control(before, "ask.submit"), enabled="0")
    expect(control(after, "ask.option-0"), label="Last 7 days", selected="1")
    expect(control(after, "ask.submit"), label="Next question", enabled="1")
    assert after["pending"] == 1


def quick_open(home):
    """Shift-Tab stays in Quick Open. The fixture is inactive, so this asks the key monitor itself."""
    rows = interface(home, WIDE, {"cmd": "newChat"}, keys("cmd+shift+K", "x", "shift+tab", "y", "tab", "z"),
                     {"cmd": "quickOpen", "text": "Schedules", "press": ["return"]}, LOOK)
    expect(rows[2], draft="", text="xyz", quick_open=True)
    expect(rows[-1], quick_open=False, page="scheduled")


def overlay_focus(home):
    """Escape returns to the same insertion point, including through a shared field editor."""
    draft = {"cmd": "editor", "text": "Да 📝", "keepCaret": True, "focus": True}
    rows = interface(home, WIDE, {"cmd": "newChat"}, draft, keys("cmd+shift+K", "q", "escape", "x"),
                     keys("cmd+f", "a", "cmd+shift+K", "b", "escape", "c"),
                     keys("escape", "y"), keys("cmd+f", "s", "cmd+b", "z"), keys("cmd+b"),
                     keys("cmd+f", "d", "cmd+shift+K", "e", "cmd+f", "escape", "p"))
    expect(rows[3], draft="Да 📝x")
    expect(rows[4], draft="Да 📝x", text="ac")
    expect(rows[5], draft="Да 📝xy")
    expect(rows[6], draft="Да 📝xyz", sidebar=False)
    expect(rows[7], draft="Да 📝xyz", sidebar=True, composer=True)
    expect(rows[8], draft="Да 📝xyzp", composer=True, quick_open=False)


def quick_draft(home):
    """Reusing the open draft with Command-N dismisses Quick Open before the editor can type."""
    state = interface(home, WIDE, {"cmd": "newChat"},
                      {"cmd": "editor", "text": "Draft", "focus": True, "keepCaret": True},
                      keys("cmd+shift+K", "q", "cmd+n", "x"))[-1]
    expect(state, draft="Draftx", quick_open=False, composer=True)


def question_focus(home):
    """Restore an unsent Ask answer after Quick Open. Folding it returns to the composer."""
    rows = interface(home, {"cmd": "show", "thread": asking(home)}, WIDE,
                     {"cmd": "pressQuestion", "control": "answer"},
                     keys("w", "2", "cmd+shift+K", "x", "escape", "y"), keys("escape", "z"),
                     {"cmd": "pressQuestion", "control": "expand"}, keys("u"))
    expect(rows[3], text="w2y", draft="", folded=0)
    expect(rows[4], draft="z", folded=1, composer=True)
    expect(rows[6], text="w2yu", draft="z", folded=0)


def composer_traversal(home):
    """Move through the native key loop without adding tab characters to a draft."""
    rows = interface(home, WIDE, {"cmd": "newChat"}, keys("cmd+f", "q"),
                     {"cmd": "editor", "text": "Draft", "focus": True, "keepCaret": True},
                     keys("tab"), keys("shift+tab"), keys("x", "alt+tab"))
    expect(rows[-3], draft="Draft", composer=False)
    expect(rows[-2], draft="Draft", composer=True)
    expect(rows[-1], draft="Draftx\t")


def model_popover(home):
    """Navigate the model popover without editing the message. Escape resumes typing."""
    rows = interface(home, WIDE, {"cmd": "newChat"}, {"cmd": "editor", "text": "Draft", "focus": True, "keepCaret": True},
                     keys("cmd+shift+e", "tab", "shift+tab"), AX, keys("escape"), keys("x"), accessibility=True)
    expect(rows[3], window="popover", draft="Draft")
    expect(control(rows[4], "effort.level"), role="AXSlider")
    assert control(rows[4], "effort.model")["value"]
    expect(rows[-1], window="main", composer=True, draft="Draftx")


def sheet_traversal(home):
    """The schedule owns both Tab directions, menu shortcuts and the first Escape."""
    rows = interface(home, {"cmd": "show", "page": "scheduled"}, WIDE, click(772, 467),
                     keys("h", "i", "tab"), keys("shift+tab"), keys("cmd+n", "cmd+shift+K"), keys("escape"), LOOK)
    expect(rows[3], window="sheet", text="")
    expect(rows[4], window="sheet", text="hi")
    expect(rows[5], window="sheet", text="hi", page="scheduled")
    expect(rows[-1], window="main", page="scheduled")


def composition(home):
    """Candidate navigation belongs to the input method. A paste survives its commit."""
    mark = {"cmd": "composition"}
    commit = dict(mark, commit="東京")
    # Quick Open can arrive before a new draft gets the keyboard. The fixture's
    # bare escape step leaves the window itself as the first responder.
    rows = interface(home, WIDE, {"cmd": "newChat"}, {"cmd": "editor", "focus": True},
                     {"cmd": "escape"}, LOOK, keys("cmd+shift+K"), mark, commit, keys("escape"),
                     mark, {"cmd": "pasteImage"}, commit, LOOK)
    expect(rows[4], composer=False, responder="NSWindow")
    expect(rows[6], marked=True, trapped=False)
    expect(rows[7], text="東京", marked=False, trapped=True)
    expect(rows[9], marked=True, composer=True)
    expect(rows[-1], draft="東京[Screen 1]", composer=True, marked=False)


def meter_focus(home):
    """Escape closes an in-window meter first. A new overlay cannot inherit it."""
    thread = chat(home, "Meter")
    rows = interface(home, {"cmd": "show", "thread": thread}, WIDE,
                     {"cmd": "editor", "text": "Draft", "keepCaret": True, "focus": True},
                     click(892, 785), AX, keys("escape"), AX, keys("x"),
                     press("composer.usage"), AX, keys("cmd+shift+K"), AX, keys("escape"), AX, keys("y"),
                     accessibility=True)
    expect(rows[7], draft="Draftx", composer=True)
    expect(rows[10], quick_open=True)
    expect(rows[-1], draft="Draftxy", composer=True)
    # A fading panel can still have a backing view. Check the state of the live trigger.
    for index, state in ((4, "Expanded"), (6, "Collapsed"), (9, "Expanded"), (13, "Collapsed")):
        meter = control(rows[index], "composer.usage")
        expect(meter, label="Usage", role="AXButton")
        assert state in meter["value"] and meter["help"], meter


def usage_sheet(home):
    """The read-only usage sheet accepts Escape as well as its default Done action."""
    rows = interface(home, WIDE, {"cmd": "newChat"}, {"cmd": "editor", "text": "A", "focus": True, "keepCaret": True},
                     {"cmd": "show", "page": "usage"}, WIDE, LOOK, keys("escape"), LOOK, keys("b"))
    expect(rows[5], window="sheet", dialog="usage")
    expect(rows[-1], window="main", composer=True, draft="Ab")


def project_sheet(home):
    """An asynchronous update failure cannot replace a partially filled form."""
    rows = interface(home, WIDE, {"cmd": "newChat"}, {"cmd": "editor", "text": "Notes", "focus": True, "keepCaret": True},
                     {"cmd": "show", "page": "newProject"}, WIDE, keys("a", "b", "cmd+b"),
                     {"cmd": "show", "page": "updateError"}, LOOK, AX, keys("escape"), LOOK, keys("x"), accessibility=True)
    expect(rows[5], window="sheet", text="ab", sidebar=True)
    expect(rows[7], window="sheet", text="ab", dialog="new")
    expect(control(rows[8], "dialog.new"), label="New Project")
    expect(control(rows[8], "project.name"), label="Project name", value="ab")
    expect(rows[-1], window="main", draft="Notesx", composer=True)


def prompt_fields(home):
    """The name of a prompt survives a visit to another chat."""
    first, other = chat(home, "First"), chat(home, "Other")
    show = {"cmd": "show", "thread": first}
    state = interface(home, show, WIDE, {"cmd": "editor", "text": "Text\n", "keepCaret": True, "focus": True},
                      keys("/", "s", "a", "v", "e", "return", "n", "a", "m"), {"cmd": "show", "thread": other}, show, LOOK)[-1]
    expect(state["fields"], name="nam")


def prompt_text(home):
    """A prompt is saved with the text on screen."""
    interface(home, {"cmd": "show", "thread": chat(home, "First")}, WIDE,
              {"cmd": "editor", "text": "Old text\n", "keepCaret": True, "focus": True},
              keys("/", "s", "a", "v", "e", "return", "n", "a", "m", "e"),
              {"cmd": "editor", "text": "New text", "keepCaret": True}, keys("return"), WIDE, WIDE, LOOK)
    expect(call(home, "prompt.list")["prompts"][0], name="name", body="New text")


def prompt_sent(home):
    """A prompt left open while its message is sent is not saved with the next message."""
    interface(home, {"cmd": "show", "thread": chat(home, "First")}, WIDE,
              {"cmd": "editor", "text": "Long prompt\n", "keepCaret": True, "focus": True},
              keys("/", "s", "a", "v", "e", "return", "n", "a", "m", "e"), {"cmd": "compose", "text": "Long prompt"},
              {"cmd": "compose", "text": "thanks", "draft": True}, WIDE, WIDE, click(1081, 673), WIDE, WIDE)
    expect(call(home, "prompt.list")["prompts"][0], name="name", body="Long prompt")


def prompt_edit(home):
    """Quick Open does not replace a prompt with unsaved changes."""
    for name in ("alpha", "beta"):
        call(home, "prompt.save", name=name, description="", body="Body")
    # Tab order depends on keyboard navigation settings. Edit the name field directly.
    rows = interface(home, {"cmd": "show", "page": "settings", "pane": "prompts"}, WIDE, click(468, 192),
                     click(660, 151), keys("x"), keys("cmd+shift+K", "b", "e", "t", "a", "cmd+return"), WIDE, LOOK)
    expect(rows[4], prompt="alphax")
    state = rows[-1]
    expect(state, prompt="alphax")
    assert "beta" in state["problem"], state


def schedule_navigation(home):
    """Escape returns to the originating task when details replaced the list."""
    project = call(home, "project.create", name="Fixture")
    task = call(home, "schedule.create", project=project["id"], title="Morning", prompt="Summarize notes.",
                account="fixture", mode="local", repeat="daily", zone="UTC", date="2090-06-18", time="09:00")
    name = "schedule.task." + task["id"]
    rows = interface(home, {"cmd": "show", "page": "scheduled"}, dict(WIDE, sidebar=False, width=724, height=670),
                     AX, press(name), AX, keys("escape"), AX, accessibility=True)
    expect(control(rows[2], name), label="Morning", role="AXButton")
    expect(control(rows[2], "schedule.enabled." + task["id"]), role="AXCheckBox", value="1")
    expect(control(rows[2], "schedule.filters"), title="Filter and sort tasks")
    expect(control(rows[4], "schedule.more"), title="More task actions")
    expect(control(rows[4], "schedule.pause"), label="Pause schedule")
    expect(control(rows[6], name), label="Morning")
    assert not any(item["id"] == "helix.schedule.back" for item in rows[6]["ax"])


def schedule_zone(home):
    """The time zone popover owns Escape. The next key appends to the task name."""
    rows = interface(home, {"cmd": "show", "page": "scheduled"}, WIDE, AX, press("schedule.add"), WIDE,
                     keys("n"), AX, press("schedule.editor.zone"), AX, keys("a", "u", "s", "t", "r", "down", "escape"),
                     keys("x"), AX, press("schedule.editor.zone"), keys("t", "o", "k", "y", "o", "return"),
                     AX, keys("escape"), LOOK, accessibility=True)
    expect(control(rows[6], "schedule.editor.name"), label="Task name", value="n")
    expect(control(rows[6], "schedule.editor.instructions"), label="Instructions")
    before = control(rows[6], "schedule.editor.zone")
    expect(control(rows[8], "schedule.zone.search"), role="AXTextField", focused="1")
    expect(rows[10], text="nx", window="sheet")
    expect(control(rows[11], "schedule.editor.zone"), value=before["value"])
    expect(control(rows[14], "schedule.editor.zone"), value="Asia/Tokyo")
    expect(rows[-1], window="main", page="scheduled")


def settings_controls(home):
    """Account-independent settings expose the chosen theme and file actions. Escape resumes editing."""
    rows = interface(home, WIDE, {"cmd": "newChat"},
                     {"cmd": "editor", "text": "Draft", "focus": True, "keepCaret": True},
                     keys("cmd+,"), AX, press("settings.pane.appearance"), AX, press("settings.pane.browser"),
                     AX, keys("escape"), keys("x"), accessibility=True)
    pane = rows[6]
    expect(control(pane, "settings.pane.appearance"), selected="1")
    expect(control(pane, "settings.appearance.files"), title="Import or export a theme")
    themes = [item for item in pane["ax"] if item["id"].startswith("helix.settings.theme.")]
    assert sum(item.get("selected") == "1" for item in themes) == 1, themes
    expect(control(rows[8], "settings.pane.browser"), selected="1")
    expect(control(rows[8], "settings.browser.data"), title="Browser data")
    expect(rows[-1], draft="Draftx", composer=True)


def schedule_sheet(home):
    """Command-N does not throw away a schedule that is being written."""
    expect(interface(home, {"cmd": "show", "page": "scheduled"}, WIDE, click(772, 467), keys("a", "b", "cmd+n"))[-1],
           window="sheet", page="scheduled", text="ab")


def theme_sheet(home):
    """Replacing a theme must wait until a schedule editor is dismissed."""
    expect(interface(home, {"cmd": "show", "page": "scheduled"}, WIDE, click(772, 467), keys("a", "b"),
                     {"cmd": "style", "id": "gouache"}, LOOK)[-1], window="sheet", page="scheduled", text="ab")


def theme_editor(home):
    """A theme change preserves native selections and an open search field."""
    rows = interface(home, WIDE, {"cmd": "newChat"}, {"cmd": "editor", "text": "Мой текст", "focus": True},
                     {"cmd": "style", "id": "gouache"}, keys("x"), keys("cmd+shift+K", "z", "x"),
                     {"cmd": "style", "id": "ledger"}, LOOK)
    expect(rows[4], draft="x")
    expect(rows[-1], draft="x", text="zx")


def question_escape(home):
    """Esc folds a question that Answer question has opened."""
    # Use the live button centers. Font metrics and the title can shift both targets.
    *_, folded, _, opened, last = interface(home, {"cmd": "show", "thread": asking(home)}, WIDE,
                                            {"cmd": "pressQuestion", "control": "collapse"}, LOOK,
                                            {"cmd": "pressQuestion", "control": "expand"}, LOOK, keys("escape"))
    expect(folded, folded=1)
    expect(opened, folded=0)
    expect(last, folded=1)


def question_search(home):
    """An answered question brings the editor back without taking the keyboard from the search field."""
    expect(interface(home, {"cmd": "show", "thread": asking(home)}, WIDE, {"cmd": "shortcut", "key": "f"}, keys("a"),
                     {"cmd": "answerFirst", "answers": {"range": "Last 7 days", "focus": "Counts"}},
                     WIDE, WIDE, WIDE, keys("b"))[-1],
           draft="", text="ab")


def question_write(home):
    """Asking about a place moves the keyboard to the editor, even from another text."""
    expect(interface(home, {"cmd": "show", "thread": asking(home)}, WIDE, {"cmd": "shortcut", "key": "f"}, keys("a"),
                     {"cmd": "compose", "text": "Why? ", "draft": True, "focus": True}, WIDE, WIDE, keys("b"))[-1],
           draft="Why? b")


def send_options(home):
    """During a wait, only the explicit interrupt replaces work. Return wakes the same task."""
    thread = chat(home, "Delivery")
    timer = "fixture:" + json.dumps([[{"name": "wait", "args": {"seconds": 3600, "for": "timer"}}], ["Done."]])
    start = [{"cmd": "compose", "text": timer}, {"cmd": "wait", "status": "waiting"}]
    view, done = {"cmd": "inspect"}, {"cmd": "wait", "status": "completed"}
    rows = interface(home, {"cmd": "show", "thread": thread}, WIDE, *start, view,
                     {"cmd": "editor", "text": "Later", "focus": True}, view,
                     {"cmd": "sendOption", "title": "Queue After Current Task"}, {"cmd": "editor", "expect": ""},
                     {"cmd": "snapshot", "args": {"thread": thread}},
                     {"cmd": "editor", "text": "Now", "focus": True}, keys("return"), done,
                     *start, {"cmd": "editor", "text": "Also now", "focus": True},
                     {"cmd": "sendOption", "title": "Send at Best Moment"}, done,
                     *start, {"cmd": "pasteImage"}, view,
                     {"cmd": "sendOption", "title": "Interrupt and Send"}, done, accessibility=True)
    empty, text, file = [row for row in rows if "labels" in row]
    assert not empty["send_options"]
    for state in (text, file):
        assert state["send_options"] and {"Stop task", "Wake and send"} <= set(state["labels"]), state["labels"]
    queued, = [row for row in rows if isinstance(row.get("followups"), list)]
    assert queued["runs"][-1]["status"] == "waiting"
    message, = queued["followups"]
    expect(message, delivery="after_turn", text="Later")
    events = call(home, "snapshot", thread=thread)["events"]
    sent = [event for event in events if event["kind"] == "user"]
    assert {"Now", "Also now"} <= {event["text"] for event in sent if event["data"].get("followup_id")}
    interrupted, = [event for event in sent if event["data"].get("correction")]
    assert interrupted["data"]["files"] == ["Pasted image.png"], interrupted


def narrow_sidebar(home):
    """Choosing the open chat uncovers it in a narrow window."""
    thread = chat(home, "Open chat")
    *_, opened, last = interface(home, {"cmd": "show", "thread": thread},
                                 dict(WIDE, width=640, height=560, sidebar=False), keys("cmd+b"), click(75, 218))
    expect(opened, sidebar=True)
    expect(last, sidebar=False, page=f'chat("{thread}")')


def inspector_resize(home):
    """Drag the panel in both layouts, keep the preference across resizes and reset it."""
    view = {"cmd": "inspect"}
    wide = dict(WIDE, width=1440, sidebar=False)
    narrow = dict(wide, width=700)
    show = {"cmd": "show", "page": "activity"}
    rows = interface(home, {"cmd": "show", "thread": chat(home, "Panel")}, wide, show, view,
                     dict(click(1064, 400), dragX=-344), view, narrow, view, wide, view,
                     narrow, dict(click(48, 400), dragX=180), view,
                     dict(click(228, 400), times=2), view)
    sizes = [row.get("panel_width") for row in rows if "inspector" in row]
    assert sizes == [376, 720, 652, 720, 472, 376], sizes


def browser_address(home):
    """Command-L and Escape leave the draft and its insertion point intact, even after a second Command-L."""
    rows = interface(home, WIDE, {"cmd": "newChat"},
                     {"cmd": "toggleBrowser"}, WIDE,
                     {"cmd": "editor", "text": "Draft", "keepCaret": True, "focus": True}, AX,
                     LOOK, keys("cmd+l", "x", "y", "cmd+l"), AX, keys("escape"), keys("z"), AX, accessibility=True)
    expect(rows[6], composer=True, draft="Draft")
    expect(rows[10], composer=True, draft="Draftz")
    expect(rows[7], text="xy", selection="{0, 2}")
    expect(control(rows[8], "browser.address"), value="xy", role="AXTextField", label="Search files or enter a URL")
    expect(control(rows[-1], "browser.address"), value="")
    expect(control(rows[5], "browser.add"), title="Add Tab")
    tab, = [item for item in rows[5]["ax"] if item["id"].startswith("helix.tab.select.")]
    expect(tab, selected="1", label="New tab")
    expect(control(rows[5], "tab.close." + tab["id"].rsplit(".", 1)[1]), label="Close New tab")


def document_find(home):
    """Find in a document stays there on repeated Command-F. Escape restores the previous editor."""
    with tempfile.TemporaryDirectory(prefix="helix-keydoc-", dir="/tmp") as folder:
        path = Path(folder).resolve() / "Draft.txt"
        path.write_text("Mint notes. Second mint item.")
        rows = interface(home, WIDE, {"cmd": "newChat"},
                         {"cmd": "editor", "text": "Draft", "keepCaret": True, "focus": True},
                         {"cmd": "document", "path": str(path), "expect": "Mint"}, WIDE, AX,
                         press("document.find"), keys("m", "i", "n", "t"), AX,
                         keys("cmd+f"), AX, keys("escape"), keys("z"), AX, accessibility=True)
    expect(rows[12], composer=True, draft="Draftz")
    expect(rows[9], text="mint", selection="{0, 4}")
    expect(control(rows[10], "document.findField"), role="AXTextField", value="mint", label="Find in document")
    expect(control(rows[10], "document.findStatus"), value="1 of 2")
    expect(control(rows[-1], "document.find"), value="Closed")
    assert not any(item["id"] == "helix.sidebar.searchField" for item in rows[10]["ax"])


def question_reply(home):
    """A single choice waits for Send. A draft with a digit survives folding and appears with its prompt."""
    thread = chat(home, "Range")
    item = {"id": "range", "title": "Which days?", "options": ["Monday", "Tuesday"], "recommended": "Tuesday"}
    script = [[{"name": "ask", "args": {"questions": [item]}}, {"name": "wait", "args": {"for": "answer"}}], ["Done."]]
    call(home, "send", thread=thread, text="fixture:" + json.dumps(script))
    view = {"cmd": "inspect"}

    def press(control):
        return {"cmd": "pressQuestion", "control": control}

    rows = interface(home, {"cmd": "show", "thread": thread}, {"cmd": "wait", "status": "waiting"}, WIDE,
                     press("option-0"), view, press("answer"), keys("w", "2", "escape"), press("expand"),
                     press("submit"), {"cmd": "wait", "status": "completed"}, view)
    pending, answered = [row for row in rows if "pending" in row]
    assert pending["pending"] == 1 and not answered["pending"]
    [question] = call(home, "snapshot", thread=thread)["questions"]
    assert question["answers"] == {"range": "w2"}, question
    # A folded run keeps its summary directly above the final reply.
    assert answered["row_kinds"] == ["user", "question", "header", "answer"], answered["row_kinds"]


def browser_resize(home):
    """Drag the native Workspace edge, fill the window and return to the same split."""
    view = {"cmd": "inspect"}
    expand = click(1280 - 57, 26)
    rows = interface(home, {"cmd": "newChat"}, dict(WIDE, sidebar=False), {"cmd": "toggleBrowser"}, view,
                     dict(click(743, 400), dragX=-110), view, expand, view, expand, view)
    before, wider, full, restored = [row["workspace_width"] for row in rows if "workspace_width" in row]
    assert wider == before + 110, (before, wider)
    assert full == 1280 and restored == wider, (full, restored)


def workspace_search(home):
    """Select a project file through the native search field without starting WebKit."""
    with tempfile.TemporaryDirectory(prefix="helix-search-", dir="/tmp") as directory:
        project = Path(directory).resolve()
        for name in ["ocean-a.swift", "ocean-b.swift", "target/ocean.swift"]:
            (project / name).parent.mkdir(exist_ok=True)
            (project / name).write_text("let height = 2\n")
        pid = call(home, "project.create", name="Lagoon", path=str(project))["id"]
        call(home, "project.trust", project=pid, trusted=True)
        thread = call(home, "thread.create", project=pid, title="Search files")["id"]
        view = {"cmd": "inspect"}
        rows = interface(home, {"cmd": "show", "thread": thread}, dict(WIDE, sidebar=False),
                         {"cmd": "toggleBrowser"}, keys("cmd+l", "o", "c", "n"),
                         keys("down", "up", "down", "return"), view)
        assert rows[3]["text"] == "ocn", rows[3]
        opened = rows[-1].get("workspace_path")
        assert opened and (project / "ocean-b.swift").samefile(opened), opened
        assert not rows[-1]["web_resident"]


def web_devtools(home):
    """Exercise the shortcut with the real app menus, including Toggle Activity."""
    class Page(BaseHTTPRequestHandler):
        def do_GET(self):
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.end_headers()
            self.wfile.write(b"<title>Local preview</title><script>console.info('Test ready')</script>")

        def log_message(self, *args):
            pass

    with ThreadingHTTPServer(("127.0.0.1", 0), Page) as server:
        worker = threading.Thread(target=server.serve_forever)
        worker.start()
        try:
            address = f"127.0.0.1:{server.server_port}"
            view = {"cmd": "inspect"}
            rows = interface(home, {"cmd": "newChat"}, dict(WIDE, sidebar=False), {"cmd": "toggleBrowser"},
                             keys("cmd+l", *address, "return"), {"cmd": "probe", "seconds": 1},
                             keys("cmd+alt+j"), view, keys("cmd+alt+j"), view, accessibility=True)
        finally:
            server.shutdown()
            worker.join()
    opened, closed = rows[-3], rows[-1]
    assert opened["web_resident"] and "Close DevTools" in opened["labels"], opened["labels"]
    assert "Close DevTools" not in closed["labels"] and not closed["tab"], closed["tab"]


CHECKS = {item.__name__: item for item in (
    accessible_editor, accessible_navigation, git_review, accessible_question, quick_open, overlay_focus, quick_draft,
    question_focus, composer_traversal, model_popover, sheet_traversal, composition, project_sheet,
    meter_focus, usage_sheet, prompt_fields, prompt_text, prompt_sent, prompt_edit, schedule_sheet,
    schedule_navigation, schedule_zone, settings_controls, theme_sheet, theme_editor, send_options, question_escape, question_search, question_write,
    question_reply, narrow_sidebar, inspector_resize, browser_address, document_find, browser_resize, workspace_search, web_devtools,
)}


def main():
    options = argparse.ArgumentParser(description=__doc__)
    options.add_argument("checks", nargs="*", metavar="check", help=", ".join(CHECKS))
    options.add_argument("--app", type=Path, help="Fixture bundle")
    args = options.parse_args()
    if args.app:
        load.BUNDLE = args.app.resolve()
    failed = 0
    for name in args.checks or CHECKS:
        with tempfile.TemporaryDirectory(prefix="helix-keys-", dir="/tmp") as directory:
            home = Path(directory).resolve()
            service = launch(home, "helix-service")
            try:
                wait_for(lambda: (home / "control.sock").exists(), "Service did not start")
                if call(home, "snapshot").get("fixture") is not True:
                    raise RuntimeError("Missing isolated test provider.")
                CHECKS[name](home)
                print("ok", name, flush=True)
            except AssertionError as error:
                failed += 1
                print("FAILED", name, error, flush=True)
            finally:
                if service.poll() is None:
                    service.terminate()
                    service.wait(timeout=10)
    return failed


if __name__ == "__main__":
    sys.exit(main())
