#!/usr/bin/env python3
"""The chat's list and its one page for all chats, in the fixture window. See ../README.md#checks."""
import json
import sys
import tempfile
from pathlib import Path

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
import keyboard
from keyboard import LOOK, WIDE, call, chat, keys, launch, wait_for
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


def press(row, **where):
    """A click in the last row on screen of this kind."""
    return dict(cmd="click", row=row, **where)


def noted(home, title):
    """A turn with more notes than one page holds."""
    thread = keyboard.chat(home, title)
    notes = {"type": "message", "role": "assistant", "phase": "commentary", "repeat": 400,
             "content": [{"type": "output_text", "text": "Sample.", "annotations": []}]}
    command = smoothness.tool("workspace", op="bash", command="true")
    call(home, "send", thread=thread, text=smoothness.scripted([notes, command], [notes, command], ["Done."]))
    wait_for(lambda: call(home, "snapshot", thread=thread)["runs"][-1]["status"] == "completed", "No reply", 90)
    return thread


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
    # Formulas below the window must keep their measured heights too.
    assert abs(before["gap"] - after["gap"]) < 1, (before["gap"], after["gap"])
    assert elsewhere["following"] and not before["following"] and not after["following"] and end["following"]
    assert abs(end["gap"]) < 1, end


def top(home):
    """The button for earlier activity adds a page above the reader. A chat left at its top opens there again."""
    thread, other = noted(home, "Top"), smoothness.chat(home, "Other", 2)
    before, there, back, more = interface(home, show(thread), WIDE, {"cmd": "clickTurn"}, away(10 ** 6), VIEW, show(other), VIEW,
                                          show(thread), {"cmd": "probe", "seconds": 1}, VIEW, press("earlier"), VIEW)
    assert before["rows"][0] == "earlier" and before["shown"][0][1] >= 0, before["shown"]
    still(before, back)
    assert len(back["rows"]) == len(before["rows"]), "Opening the chat loaded more of it"
    assert len(more["rows"]) > len(back["rows"]) + 50, len(more["rows"])
    # The page belongs between the turn's line and its first loaded note. The note stays.
    for view in (back, more):
        view["shown"] = [part for part in view["shown"] if part[0].startswith("event-")]
    still(back, more)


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


def near_end(home):
    """A single point up stops following. Only scrolling all the way down resumes it."""
    thread = smoothness.chat(home, "Near the end", 3)
    up, close, end = interface(home, show(thread), WIDE, away(1), VIEW, away(40), away(20), VIEW, away(0), VIEW)
    for distance, view in [(1, up), (20, close)]:
        assert not view["following"] and abs(view["gap"] - distance) < 1, (view["following"], view["gap"])
    assert end["following"] and abs(end["gap"]) < 1, end["gap"]


def below(home):
    """A paragraph that finishes just below the window comes back at its full height."""
    thread = smoothness.chat(home, "Below the window", 2)
    answer = "This is a sentence that wraps while the reply is being written. " * 28 + "The end."
    # Keep the growing part mounted but outside the visible area.
    before, done, back = interface(
        home, show(thread), WIDE, {"cmd": "compose", "text": smoothness.scripted([answer])},
        {"cmd": "probe", "seconds": 1}, away(800), VIEW,
        {"cmd": "wait", "status": "completed", "timeout": 30}, VIEW, away(0), VIEW)
    still(before, done)
    assert done["gap"] > before["gap"] and not done["following"]
    assert back["following"] and not back["wrong"] and back["text"].strip().endswith("The end."), back["wrong"]


def formula(home):
    """A repeated formula keeps its measured height when the next paragraph arrives."""
    thread = keyboard.chat(home, "Repeated formula")
    # The fixture delivers one space per packet. Let the formula finish
    # drawing before it stops being the last block.
    answer = smoothness.scripted([r"$$\int_0^1 x^2 \, dx = \frac{1^3}{3}$$" + " " * 24 + "\n\nThe end."])
    smoothness.send(home, thread, answer)
    smoothness.settled(home, thread)
    view, = interface(home, show(thread), WIDE, {"cmd": "compose", "text": answer},
                      {"cmd": "wait", "status": "completed", "timeout": 60}, VIEW)
    assert not view["wrong"], view["wrong"]


def streaming(home):
    """A reply that grows changes its own row only. The list is then what making all of it anew gives."""
    thread = smoothness.chat(home, "Streaming", 2)
    seen = keyboard.interface(home, show(thread), WIDE, {"cmd": "compose", "text": smoothness.scripted([smoothness.reply(6)])},
                              {"cmd": "compare", "seconds": 6}, {"cmd": "wait", "status": "completed", "timeout": 60}, {"cmd": "compare", "seconds": 1})
    during, after = [row["compared"] for row in seen if "compared" in row]
    assert during["streamed"] > 8 and during["looks"] > 60, (during["streamed"], during["looks"])
    for part in (during, after):
        assert not part["rows"], part["rows"][0]
        assert part["longest"] < 5, (part["longest"], part["looks"], part["last"])
    assert after["longest"] == 0, after["last"]


def restarting(home):
    """The status menu offers to stop the service as soon as it is started again."""
    menu = next(row for row in keyboard.interface(home, WIDE, {"cmd": "statusItem"}) if "stopped" in row)
    offers = [[title for title in menu[state] if "Helix Service" in title] for state in ("titles", "stopped", "started")]
    assert offers == [["Stop Helix Service…"], ["Start Helix Service"], ["Stop Helix Service…"]], offers


def resizing(home):
    """The line at the top of the window stays there at another width, and the end stays the end."""
    thread = keyboard.chat(home, "Resizing")
    smoothness.send(home, thread, smoothness.scripted(["\n\n".join(f"Paragraph {n}. " + "Some words that wrap. " * 60 for n in range(12))]))
    smoothness.settled(home, thread)
    narrow = dict(WIDE, width=700, sidebar=False)
    end, small, before, thin, back = interface(home, show(thread), WIDE, VIEW, narrow, VIEW, WIDE, away(1500), VIEW, narrow, VIEW, WIDE, VIEW)
    assert end["following"] and small["following"] and abs(small["gap"]) < 1, small
    assert before["place"][0] == thin["place"][0] == back["place"][0], (before["place"], thin["place"], back["place"])
    assert not thin["following"] and not back["following"]
    # Inside a part the place keeps its share of the height, there and back again.
    def share(view):
        part, offset = view["place"]
        return offset / next(height for name, _, height in view["shown"] if name == part)

    assert before["place"][1] > 20 and before["shown"][0][2] != thin["shown"][0][2], (before["place"], before["shown"][0], thin["shown"][0])
    assert abs(share(before) - share(thin)) < 0.01, (share(before), share(thin))
    assert abs(before["place"][1] - back["place"][1]) < 1, (before["place"], back["place"])
    # The same for a chat that is left at one width and opened at another.
    other = smoothness.chat(home, "Other", 1)
    before, thin = interface(home, show(thread), WIDE, away(1500), VIEW, show(other), narrow, show(thread), VIEW)
    assert before["place"][0] == thin["place"][0] and abs(share(before) - share(thin)) < 0.01, (before["place"], thin["place"])


def sources(home):
    """An inline citation stays with the sentence without a separate source list."""
    thread = keyboard.chat(home, "Sources")
    text = "Скорость 1,5×. \ue200cite\ue202turn316847search3\ue202turn810706view0\ue201"
    links = [{"type": "url_citation", "url": "https://example.org/", "title": "Source",
              "start_index": text.index("\ue200"), "end_index": len(text)}]
    answer = {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": text, "annotations": links}]}
    call(home, "send", thread=thread, text=smoothness.scripted([answer]))
    wait_for(lambda: call(home, "snapshot", thread=thread)["runs"][-1]["status"] == "completed", "No reply", 60)
    narrow = dict(WIDE, width=700, sidebar=False)
    for view in interface(home, show(thread), WIDE, VIEW, narrow, VIEW):
        assert view["text"].strip() == "Скорость 1,5×.\u202f[1]", view["text"]
        assert not view["wrong"], view["wrong"]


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


def disclosures(home):
    """The turn's line and a step still open and close after a visit to another page."""
    thread = keyboard.chat(home, "Lines")
    command = smoothness.tool("workspace", op="bash", command="seq 1 5")
    call(home, "send", thread=thread, text=smoothness.scripted([command], ["Done."]))
    wait_for(lambda: call(home, "snapshot", thread=thread)["runs"][-1]["status"] == "completed", "No reply", 60)
    line = press("run-", x=60)
    closed, opened, back, shut, again = interface(
        home, show(thread), WIDE, VIEW, line, VIEW, {"cmd": "show", "page": "scheduled"}, WIDE, show(thread), WIDE, VIEW, line, VIEW, line, VIEW)
    assert len(opened["rows"]) > len(closed["rows"]), "The line did not open"
    assert back["rows"] == opened["rows"] == again["rows"] and shut["rows"] == closed["rows"], (len(back["rows"]), len(shut["rows"]))


def leaving(home):
    """Text that arrives as the reader leaves is there when the reader comes back."""
    thread, other = smoothness.chat(home, "Leaving", 1), smoothness.chat(home, "Other", 1)
    whole, back = interface(home, show(thread), WIDE, VIEW, {"cmd": "leave", "thread": other}, show(thread), VIEW)
    assert "The end." in whole["text"] and back["text"] == whole["text"], back["text"]


def sending(home):
    """A message sent from further up brings the chat to its end, though the editor shrinks first."""
    thread = smoothness.chat(home, "Sending", 5)
    before, after = interface(home, show(thread), WIDE, away(1500),
                              {"cmd": "editor", "text": "One\ntwo\nthree\nfour\nfive", "keepCaret": True, "focus": True}, VIEW,
                              {"cmd": "editor", "submit": True}, {"cmd": "probe", "seconds": 1}, VIEW)
    assert not before["following"] and after["following"] and abs(after["gap"]) < 1, (before["gap"], after["gap"])


def scrollkeys(home):
    """Space, the arrows, Page Up, Page Down, Home and End move the chat once it has the keyboard."""
    thread = smoothness.chat(home, "Keys", 6)

    def key(name):
        return [{"cmd": "keys", "keys": [name], "pause_ms": 500}, VIEW]

    names = ["pageup", "pagedown", "home", "space", "down", "up", "shift+space", "end"]
    start, *seen = interface(home, show(thread), WIDE, press("event-", x=60, prose=True), VIEW, *sum(map(key, names), []))
    at = dict(zip(names, (view["gap"] for view in seen)))
    page = 400
    assert abs(start["gap"]) < 1 and at["pageup"] > page and at["pagedown"] < 1, at
    assert at["home"] > page * 3 and at["home"] - at["space"] > page, at
    assert 0 < at["space"] - at["down"] < 100 and abs(at["up"] - at["space"]) < 1 and at["shift+space"] == at["home"], at
    assert at["end"] < 1 and seen[-1]["following"] and not seen[2]["following"], at


def pinned(home):
    """Selected text keeps its view and selection however far the reader scrolls. An untouched part gives its view back."""
    thread = smoothness.chat(home, "Pinned", 8)
    chosen, far, back = interface(home, show(thread), WIDE, press("event-", x=60, prose=True, times=2), VIEW, away(10 ** 6), VIEW, away(0), VIEW)
    assert chosen["selected"] and chosen["selected"] == far["selected"] == back["selected"], (chosen["selected"], far["selected"])
    assert far["mounted"] < far["parts"]


def blocks(home):
    """Long lines of code wrap by the block's button and stay wrapped. Text in a table cell can be selected and stays selected."""
    thread = keyboard.chat(home, "Blocks")
    code = "```rust\nlet long = [" + ", ".join(str(n) for n in range(90)) + "];\n```\n\n"
    table = "| Name | Result |\n|---|---|\n| Alpha | Bravo |\n| Charlie | Delta |\n\n"
    call(home, "send", thread=thread, text=smoothness.scripted([smoothness.reply(6) + "\n\n" + code + table + "The last line."]))
    wait_for(lambda: call(home, "snapshot", thread=thread)["runs"][-1]["status"] == "completed", "No reply", 60)
    cell = dict(row="event-", kind="table", x=20)
    plain, wrapped, _, back, chosen, pointed, far, again, moved = interface(
        home, show(thread), WIDE, VIEW, press("event-", kind="code", x=-48, y=30), VIEW, away(10 ** 6), VIEW, away(0), VIEW,
        press(y=62, times=2, **cell), VIEW, dict(cmd="pointAt", y=100, **cell), away(10 ** 6), VIEW, away(0), VIEW,
        press(y=100, times=2, **cell), VIEW)
    old, new = ({part: height for part, _, height in view["shown"]} for view in (plain, wrapped))
    grown = [part for part in new if part in old and new[part] > old[part] + 15]
    assert len(grown) == 1 and not wrapped["wrong"], (plain["shown"], wrapped["shown"], wrapped["wrong"])
    assert dict((part, height) for part, _, height in back["shown"])[grown[0]] == new[grown[0]], "The block lost its wrapping"
    picked = [view["selected"] for view in (chosen, pointed, far, again, moved)]
    assert picked == ["Alpha"] * 4 + ["Charlie"], picked


def rows(home):
    """A long table has views for the rows near the window only, wherever the reader is."""
    thread = keyboard.chat(home, "Rows")
    table = "| Step | Words |\n|---|---|\n" + "".join(f"| Alpha{n} | Some words |\n" for n in range(300))
    call(home, "send", thread=thread, text=smoothness.scripted([table + "\nThe end."]))
    wait_for(lambda: call(home, "snapshot", thread=thread)["runs"][-1]["status"] == "completed", "No reply", 90)
    climb = [step for distance in range(300, 9001, 870) for step in (away(distance), VIEW)]
    end, *views = interface(home, show(thread), WIDE, VIEW, *climb, away(3000), dict(WIDE, width=700, sidebar=False), VIEW, WIDE, away(0), VIEW)
    for view in (end, *views):
        assert not view["wrong"] and 10 < view["table_rows"] < 90, (view["wrong"], view["table_rows"])
    # Far from the end the table's view is given away. It comes back with its rows.
    call(home, "send", thread=thread, text=smoothness.scripted([table + "\n" + "\n\n".join(f"Paragraph {n}. " + "Some\u00a0words\u00a0that\u00a0wrap. " * 20 for n in range(50))]))
    wait_for(lambda: call(home, "snapshot", thread=thread)["runs"][-1]["status"] == "completed", "No reply", 90)
    inside, last, back = interface(home, show(thread), WIDE, away(8000), VIEW, away(0), VIEW, away(8000), VIEW)
    assert inside["table_rows"] > 10 and not inside["wrong"], (inside["table_rows"], inside["wrong"])
    assert not last["table_rows"] and last["gap"] < 1, last["shown"]
    assert back["table_rows"] > 10 and not back["wrong"], (back["table_rows"], back["wrong"])
    still(inside, back)


def bars(home):
    """Scroll bars that become visible for good give wide tables and code more height, and take it back."""
    thread = keyboard.chat(home, "Bars")
    code = "```rust\nlet long = [" + ", ".join(str(n) for n in range(90)) + "];\n```\n\n"
    names = [f"A{n}\u00a0long\u00a0heading\u00a0that\u00a0stays\u00a0wide" for n in range(9)]
    table = "|" + "|".join(names) + "|\n" + "|---" * 9 + "|\n" + ("|" + "|".join(["Some value"] * 9) + "|\n") * 2
    call(home, "send", thread=thread, text=smoothness.scripted([code + table + "\nThe end."]))
    wait_for(lambda: call(home, "snapshot", thread=thread)["runs"][-1]["status"] == "completed", "No reply", 60)
    views = interface(home, show(thread), WIDE, *(step for visible in (False, True, False) for step in ({"cmd": "bars", "visible": visible}, VIEW)))
    heights = []
    for view in views:
        assert not view["wrong"], view["wrong"]
        heights.append({part: height for part, _, height in view["shown"]})
    grown = [heights[1][part] - height for part, height in heights[0].items() if heights[1][part] != height]
    assert len(grown) == 2 and min(grown) > 10 and heights[0] == heights[2], heights


def hover(home):
    """The actions of the row under the pointer go when another chat opens."""
    thread, other = smoothness.chat(home, "Pointer", 2), smoothness.chat(home, "Other", 1)
    on, off = interface(home, show(thread), WIDE, dict(cmd="pointAt", row="event-"), dict(cmd="pointAt", row="event-", thread=other))
    assert on["hovering"] and not off["hovering"], (on["hovering"], off["hovering"])


def commentary(home):
    """A progress update sits evenly between steps, with no action row even on hover."""
    thread = keyboard.chat(home, "Progress")
    note = {"type": "message", "role": "assistant", "phase": "commentary",
            "content": [{"type": "output_text", "text": "Sample checked.", "annotations": []}]}
    command = smoothness.tool("workspace", op="bash", command="true")
    smoothness.send(home, thread, smoothness.scripted([command, command], [note, command, command], ["Done."]))
    smoothness.settled(home, thread)
    event = next(e for e in call(home, "snapshot", thread=thread)["events"] if e["kind"] == "commentary")
    row = f"event-{event['run']}-{event['id']}"
    before, over = interface(home, show(thread), WIDE, {"cmd": "clickTurn"}, VIEW, dict(cmd="pointAt", row=row))
    for view in (before, over):
        shown = view["shown"]
        parts = [part for part, *_ in shown]
        assert row + "#actions" not in parts and sum(part.endswith("#actions") for part in parts) == 1, shown
        index = parts.index(row + "#0")
        (_, above, height), (_, top, size), (_, below, _) = shown[index - 1:index + 2]
        assert top - (above + height) == below - (top + size), shown
    assert row in over["hovering"] and not over["wrong"], over
    still(before, over)


def agent_cards(home):
    """Long agent titles leave a second line for status and adjacent cards stay together."""
    thread = keyboard.chat(home, "Parallel checks")
    child = smoothness.scripted([smoothness.tool("wait", **{"for": "timer", "seconds": 3600})])
    titles = ["Review the sample", "Check " + "a long assignment " * 16]
    agents = [smoothness.tool("agent", task=child, title=title, budget=3) for title in titles]
    agents.append(smoothness.tool("wait", **{"for": "child"}))
    run_id = smoothness.send(home, thread, smoothness.scripted(agents))
    try:
        wait_for(lambda: sum(a["status"] == "waiting" for a in call(home, "snapshot", thread=thread)["runs"]) == 3,
                 "The sample agents did not reach their waits")
        narrow = dict(WIDE, width=640, sidebar=False)
        wide, small = interface(home, show(thread), WIDE, VIEW, narrow, VIEW)
    finally:
        call(home, "cancel", run=run_id)
    for view in (wide, small):
        cards = [(top, height) for part, top, height in view["shown"] if part.startswith("agent-")]
        assert len(cards) == 2 and not view["wrong"], view["shown"]
        (top, height), (next_top, next_height) = cards
        assert height == next_height and height >= 48 and next_top - top - height == 6, cards


def slash(home):
    """The list of commands of one chat does not act on another."""
    first, other = keyboard.chat(home, "First"), keyboard.chat(home, "Second")

    def editor(**more):
        return dict(cmd="editor", keepCaret=True, focus=True, **more)

    *_, state = keyboard.interface(home, show(other), WIDE, editor(text="Hello there"), show(first), WIDE, editor(text="/mo"),
                                   show(other), WIDE, editor(expect="Hello there"), keys("return"), WIDE, LOOK)
    text = [event["text"] for event in call(home, "snapshot", thread=other)["events"] if event["kind"] == "user"]
    assert text == ["Hello there"] and state["popovers"] == 0, (text, state)


def popovers(home):
    """A popover belongs to its chat. It closes with the chat and does not open by itself on the way back."""
    first, other = keyboard.chat(home, "First"), keyboard.chat(home, "Second")
    opened, there, back = [state["popovers"] for state in keyboard.interface(
        home, show(first), WIDE, {"cmd": "click", "x": 980, "y": 785}, show(other), WIDE, LOOK, show(first), WIDE, LOOK) if "popovers" in state]
    assert (opened, there, back) == (1, 0, 0), (opened, there, back)
    opened, there, back = [state["meters"] for state in keyboard.interface(
        home, show(first), WIDE, {"cmd": "click", "x": 892, "y": 785}, show(other), WIDE, LOOK, show(first), WIDE, LOOK) if "meters" in state]
    assert (opened, there, back) == (1, 0, 0), (opened, there, back)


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


def answers(home):
    """Search reaches the same question and answer with steps open or closed. Export keeps both events."""
    thread = keyboard.asking(home)
    question = call(home, "snapshot", thread=thread)["questions"][0]
    call(home, "answer", question=question["id"], answers={"range": "Last 7 days", "focus": "Net bookings"})
    wait_for(lambda: call(home, "snapshot", thread=thread)["runs"][0]["status"] == "completed", "No reply")
    hit = next(hit for hit in call(home, "chat.search", query="Net bookings")["results"] if hit["role"] == "user")
    output = home / "briefing.md"
    closed, opened = interface(home, show(thread), WIDE, {"cmd": "openMessage", "event": hit["event"]}, VIEW,
                               {"cmd": "history", "level": "turn", "align": False}, VIEW,
                               {"cmd": "exportChat", "thread": thread, "path": str(output), "format": "markdown"})
    key = "question-" + question["id"]
    for state in (closed, opened):
        assert state["rows"].count(key) == 1 and not state["wrong"], state["rows"]
        assert not any(row.endswith("-" + str(hit["event"])) for row in state["rows"]), state["rows"]
    assert any(part.startswith(key) for part, *_ in closed["shown"]), closed["shown"]
    text = output.read_text()
    assert "Which period should I compare?" in text and "Net bookings" in text


def paging(home):
    """An earlier page comes in above the reader and moves nothing."""
    thread = noted(home, "Paging")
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


CHECKS = {item.__name__: item for item in (
    returning, top, growing, near_end, below, formula, streaming, restarting, resizing, sources, steps, disclosures, leaving, sending, scrollkeys, pinned, blocks, rows, bars, hover, commentary, agent_cards, slash, popovers,
    views, answers, paging, voiceover, composer)}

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
