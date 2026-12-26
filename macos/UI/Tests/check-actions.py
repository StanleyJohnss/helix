#!/usr/bin/env python3
"""Run the Shortcuts actions inside an isolated fixture, without the Shortcuts app."""
from pathlib import Path
import sys
import tempfile

sys.path[:0] = [str(Path(__file__).resolve().parents[1]), str(Path(__file__).resolve().parents[3] / "scripts")]
import load
from check import interface


def action(name, **args):
    return {"cmd": "action", "name": name, "args": args}


def scenario(home, folder):
    notes, repo = folder / "notes.txt", folder / "repo"
    notes.write_text("notes")
    repo.mkdir()
    project = load.call(home, "project.create", name="Actions project", path=str(repo))["id"]
    current = load.call(home, "chat.start", thread="11111111-1111-4111-8111-111111111111", project=None,
                        text="Load test", mode="local", model="gpt-6.3-astra", files=[], auto_title=True)

    started, lists = interface(home, [
        action("start", message="Load test", project=project, files=[str(notes)], contents=["Unsaved content"]),
        action("lists"),
    ])[:2]
    chat = started["chat"]
    assert chat and lists["projects"] == ["Actions project"] and chat in lists["chats"], (started, lists)
    reply, opened, missing, unknown, homeless = interface(home, [
        action("reply", chat=chat, wait=True), action("open", chat=chat),
        action("reply", chat="22222222-2222-4222-8222-222222222222", wait=True),
        action("open", chat="22222222-2222-4222-8222-222222222222"),
        action("start", message="Load test", project="33333333-3333-4333-8333-333333333333"),
    ])[:5]
    assert reply.get("text"), reply
    assert opened["thread"] == chat
    assert "no longer exists" in missing["error"], missing
    assert "no longer exists" in unknown.get("error", ""), unknown
    assert homeless.get("error"), homeless

    rows = {row["id"]: row for row in load.call(home, "snapshot")["threads"]}
    assert len(rows) == 2 and rows[chat]["project"] == project, current
    events = load.call(home, "snapshot", thread=chat)["events"]
    files = next(event["data"]["files"] for event in events if event["kind"] == "user")
    assert len(files) == 2 and "content.txt" in str(files), files

    # A document must still be there when the task reads or edits it.
    paths = next(event["data"]["paths"] for event in events if event["kind"] == "user")
    assert all(Path(path).is_file() for path in paths), paths

    # Saving a Shortcuts result to a stale destination must leave no
    # attachments behind. A pre-existing folder belongs to the user.
    target = folder / "Отчёт.md"
    target.mkdir()
    existing = folder / "Отчёт attachments"
    existing.mkdir()
    (existing / "notes.txt").write_text("Keep me")
    export = dict(cmd="exportChat", thread=chat, format="markdown", attachments=True, path=str(target))
    try:
        interface(home, [export])
    except RuntimeError:
        pass
    else:
        raise AssertionError("The export replaced a directory")
    copies = folder / "Отчёт attachments 2"
    assert target.is_dir() and not copies.exists(), "A failed export left a folder of attachments"
    target.rmdir()
    interface(home, [export])
    assert target.is_file() and (copies / "notes.txt").read_text() == "notes"
    assert (existing / "notes.txt").read_text() == "Keep me"

    # A second task in the same project.
    slow = interface(home, [action("start", message="Load test", project=project)])[0]["chat"]
    assert interface(home, [action("reply", chat=slow, wait=True)])[0].get("text")

    # A question stops the wait with an error that says what to do.
    asked = interface(home, [action("start", message="Morning briefing", project=project)])[0]["chat"]
    waiting = lambda: load.call(home, "thread.result", thread=asked)["questions"]
    load.wait_for(waiting, "The fixture asked nothing")
    blocked = interface(home, [action("reply", chat=asked, wait=True)])[0]
    assert "needs your answer" in blocked["error"], blocked


def main():
    if len(sys.argv) > 1:
        load.BUNDLE = Path(sys.argv[1]).resolve()
    with tempfile.TemporaryDirectory(prefix="helix-actions-", dir="/tmp") as directory:
        folder = Path(directory).resolve()
        home = folder / "home"
        home.mkdir(mode=0o700)
        service = load.launch(home, "helix-service")
        try:
            load.wait_for(lambda: (home / "control.sock").exists(), "Service did not start")
            scenario(home, folder)
            load.call(home, "stop")
            assert service.wait(timeout=15) == 0
        finally:
            if service.poll() is None:
                service.terminate()
                service.wait(timeout=10)
    print("Action checks passed.")


if __name__ == "__main__":
    main()
