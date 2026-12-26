#!/usr/bin/env python3
"""The chat's list and its one page for all chats, in the fixture window. See ../README.md#checks."""
import json
import sys
import tempfile
from pathlib import Path

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
import keyboard
from keyboard import WIDE, call, chat, keys, launch, wait_for
import smoothness

VIEW = {"cmd": "inspect"}


def interface(home, *steps, **extra):
    script = home / "smoke.json"
    script.write_text(json.dumps([*steps, {"cmd": "quit"}]))
    ui = launch(home, "Helix", HELIX_UI_SMOKE=str(script), **extra)
    try:
        status = ui.wait(timeout=150)
    finally:
        if ui.poll() is None:
            ui.terminate()
            ui.wait(timeout=10)
    report = json.loads((home / "smoke-results.json").read_bytes())
    if status:
        raise RuntimeError(f"UI stopped at command {len(report)}: {report[-1]}")
    return [row["list"] for row in report if "list" in row]


def show(thread):
    return {"cmd": "show", "thread": thread}


def away(distance):
    return {"cmd": "scrollTranscript", "distance": distance}


def still(before, after):
    """Every part that is in both windows stands where it stood."""
    places = {part: (top, height) for part, top, height in before["shown"]}
    both = [(part, places[part], (top, height)) for part, top, height in after["shown"] if part in places]
    assert both, (before["shown"], after["shown"])
    for part, old, new in both:
        assert abs(old[0] - new[0]) < 0.01, f"{part} moved from {old[0]} to {new[0]}"


def returning(home):
    """A chat opens where it was left, to the point, after another chat."""
    thread, other = smoothness.chat(home, "Tall", 6), smoothness.chat(home, "Other", 2)
    before, elsewhere, after, end = interface(home, show(thread), WIDE, away(1600), away(1700), VIEW, show(other), VIEW,
                                              show(thread), VIEW, away(0), VIEW)
    still(before, after)
    assert elsewhere["following"] and not before["following"] and not after["following"] and end["following"]
    assert abs(end["gap"]) < 1, end


def growing(home):
    """A reply that grows below the reader moves nothing. At the end the chat follows it."""
    thread = smoothness.chat(home, "Growing", 4)
    pause = {"cmd": "probe", "seconds": 2}
    first, second, done, end = interface(
        home, show(thread), WIDE, {"cmd": "compose", "text": smoothness.scripted([smoothness.reply(6)])}, pause,
        away(1200), VIEW, pause, VIEW, {"cmd": "wait", "status": "completed", "timeout": 60}, VIEW, away(0), VIEW)
    still(first, second)
    still(second, done)
    assert end["following"] and done["gap"] > first["gap"], (first["gap"], done["gap"])


def resizing(home):
    """The line at the top of the window stays there at another width, and the end stays the end."""
    thread = smoothness.chat(home, "Resizing", 6)
    narrow = dict(WIDE, width=700, sidebar=False)
    end, small, before, thin, back = interface(home, show(thread), WIDE, VIEW, narrow, VIEW, WIDE, away(1500), VIEW, narrow, VIEW, WIDE, VIEW)
    assert end["following"] and small["following"] and abs(small["gap"]) < 1, small
    assert before["place"][0] == thin["place"][0] == back["place"][0], (before["place"], thin["place"], back["place"])
    assert not thin["following"] and not back["following"]


def steps(home):
    """Opening and closing a turn's steps leaves the clicked line in place, also while a reply streams."""
    thread = keyboard.chat(home, "Steps")
    command = smoothness.tool("workspace", op="bash", command="seq 1 5")
    work = [[command] for _ in range(6)]
    call(home, "send", thread=thread, text=smoothness.scripted(*work, [smoothness.reply(3)]))
    wait_for(lambda: call(home, "snapshot", thread=thread)["runs"][-1]["status"] == "completed", "No reply", 60)
    click = {"cmd": "clickTurn"}
    closed, opened, again = interface(home, show(thread), WIDE, VIEW, click, VIEW, click, VIEW)
    assert len(opened["rows"]) > len(closed["rows"]) and again["rows"] == closed["rows"]
    assert closed["following"] and again["following"], (closed["gap"], again["gap"])
    # The same while the turn works. Closing the steps at the end follows the chat again.
    slow = [[smoothness.tool("workspace", op="bash", command="sleep 1")] for _ in range(6)]
    held, closed, ended = interface(home, show(thread), WIDE,
                                    {"cmd": "compose", "text": smoothness.scripted(*slow, [smoothness.reply(5)])},
                                    {"cmd": "turnStatus", "label": "Working"}, {"cmd": "wait", "status": "running"}, click, away(0), VIEW,
                                    click, VIEW, {"cmd": "wait", "status": "completed", "timeout": 60}, VIEW)
    assert held["following"] and closed["following"] and ended["following"] and abs(ended["gap"]) < 1, ended["gap"]


def views(home):
    """Views older than the loaded page stand above the turn's steps, and stay in order when one changes."""
    thread = keyboard.chat(home, "Views")

    def drawing(title):
        return {"name": "artifact", "args": {"type": "html", "title": title, "description": "A sample.",
                                             "data": {"html": f"<p>{title}</p>"}}}

    notes = {"type": "message", "role": "assistant", "phase": "commentary", "repeat": 400,
             "content": [{"type": "output_text", "text": "Sample.", "annotations": []}]}
    command = smoothness.tool("workspace", op="bash", command="true")
    call(home, "send", thread=thread, text=smoothness.scripted(
        [drawing("First")], [drawing("Second")], [notes, command], [notes, command], ["Done."]))
    wait_for(lambda: call(home, "snapshot", thread=thread)["runs"][-1]["status"] == "completed", "No reply", 90)
    events = call(home, "snapshot", thread=thread)["events"]
    assert sum(event["kind"] == "artifact" for event in events) == 2, "The views were not made"
    order = ["artifact-" + event["data"]["artifact_id"] for event in events if event["kind"] == "artifact"]
    distances = list(range(400, 12001, 400))
    climb = [step for distance in distances for step in (away(distance), VIEW)]
    report = run(home, show(thread), WIDE, {"cmd": "clickTurn"}, away(0), VIEW, *climb, away(10 ** 6), VIEW,
                 {"cmd": "passage", "change": {"version": 1, "value": {"chosen": 1}}}, VIEW)
    seen = [row for row in report if "list" in row]
    assert seen[0]["earlier"] and seen[0]["kept"], "The views should be older than the page"
    lists = [row["list"] for row in seen]
    for view in lists:
        rows = view["rows"]
        places = [rows.index(key) for key in order]
        # Only the earlier button, the message and the turn's line come before them.
        assert places == [3, 4] and rows[1].startswith("prompt-") and rows[2].startswith("run-"), (places, rows[:6])
        assert len(set(rows)) > 300, len(set(rows))
    # Scrolling up from the end arrives where it was sent and never snaps back.
    for distance, view in zip(distances, lists[1:]):
        assert abs(view["gap"] - distance) < 1, (distance, view["gap"])
    top = [part for part, *_ in lists[-2]["shown"]]
    assert any(part.startswith(order[0]) for part in top), top
    still(lists[-2], lists[-1])


def paging(home):
    """An earlier page comes in above the reader and moves nothing."""
    thread = keyboard.chat(home, "Paging")
    notes = {"type": "message", "role": "assistant", "phase": "commentary", "repeat": 400,
             "content": [{"type": "output_text", "text": "Sample.", "annotations": []}]}
    command = smoothness.tool("workspace", op="bash", command="true")
    call(home, "send", thread=thread, text=smoothness.scripted([notes, command], [notes, command], [smoothness.reply(3)]))
    wait_for(lambda: call(home, "snapshot", thread=thread)["runs"][-1]["status"] == "completed", "No reply", 90)
    before, after = interface(home, show(thread), WIDE, {"cmd": "clickTurn"}, away(3000), VIEW, {"cmd": "earlier"}, VIEW)
    assert len(after["rows"]) > len(before["rows"]) + 100, (len(before["rows"]), len(after["rows"]))
    still(before, after)


def voiceover(home):
    """With VoiceOver every part has its view, in the order of the chat."""
    thread = smoothness.chat(home, "Spoken", 6)
    plain, = interface(home, show(thread), WIDE, VIEW)
    spoken, = interface(home, show(thread), WIDE, VIEW, HELIX_UI_VOICEOVER="1")
    assert plain["mounted"] < plain["parts"], "The chat is too short to tell"
    assert spoken["mounted"] == spoken["parts"], (spoken["mounted"], spoken["parts"])
    assert list(dict.fromkeys(spoken["rows"])) == list(dict.fromkeys(plain["rows"]))


def composer(home):
    """One composer serves all chats. Text, files, focus and undo stay with their chat."""
    first, other = keyboard.chat(home, "First"), keyboard.chat(home, "Other")

    def editor(**more):
        return dict(cmd="editor", **more)

    one, two, back = [row for row in run(
        home, show(first), WIDE, {"cmd": "compose", "text": "First text", "draft": True, "attach": True}, editor(focus=True), VIEW,
        show(other), editor(expect=""), editor(text="Other text", keepCaret=True, focus=True), VIEW,
        show(first), editor(expect="First text"), VIEW, show(other), editor(expect="Other text")) if "attachments" in row]
    assert one["attachments"] == 1 and two["attachments"] == 0 and back["attachments"] == 1
    # Undo in one chat never touches the text of another.
    *_, last = keyboard.interface(home, show(first), WIDE, editor(text="", keepCaret=True, focus=True), keys("a", "b"),
                                  show(other), WIDE, keys("cmd+z"), keys("c"))
    assert last["draft"] == last["text"] == "c", last


def run(home, *commands):
    script = home / "smoke.json"
    script.write_text(json.dumps([*commands, {"cmd": "quit"}]))
    ui = launch(home, "Helix", HELIX_UI_SMOKE=str(script))
    status = ui.wait(timeout=150)
    report = json.loads((home / "smoke-results.json").read_bytes())
    if status:
        raise RuntimeError(f"UI stopped at command {len(report)}: {report[-1]}")
    return report


CHECKS = {item.__name__: item for item in (returning, growing, resizing, steps, views, paging, voiceover, composer)}

if __name__ == "__main__":
    failed = []
    for name in sys.argv[1:] or CHECKS:
        with tempfile.TemporaryDirectory(prefix="helix-list-", dir="/tmp") as directory:
            home = Path(directory).resolve()
            (home / "sample.txt").write_text("Sample")
            service = launch(home, "helix-service")
            try:
                wait_for(lambda: (home / "control.sock").exists(), "Service did not start")
                if call(home, "snapshot").get("fixture") is not True:
                    raise RuntimeError("Missing isolated test provider.")
                CHECKS[name](home)
                print("Passed", name, "-", CHECKS[name].__doc__, flush=True)
            except Exception as error:
                failed.append(name)
                print("FAILED", name, repr(error)[:700], flush=True)
            finally:
                service.terminate()
                service.wait(timeout=10)
    sys.exit(bool(failed))
