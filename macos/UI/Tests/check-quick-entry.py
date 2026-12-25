#!/usr/bin/env python3
"""Drive the quick entry panel in an isolated fixture and check which chats it starts."""
import os
from pathlib import Path
import signal
import sys
import tempfile

sys.path[:0] = [str(Path(__file__).resolve().parents[1]), str(Path(__file__).resolve().parents[3] / "scripts")]
import load
from check import interface


def quick(**step):
    return {"cmd": "quickEntry", **step}


def scenario(home, folder):
    (folder / "notes.txt").write_text("notes")
    repo = folder / "repo"
    repo.mkdir()
    project = load.call(home, "project.create", name="Quick project", path=str(repo))["id"]
    chats = lambda: load.call(home, "snapshot")["threads"]

    # Closing keeps the message. Sending starts one chat in the chosen project.
    typed, closed, reopened, sent = interface(home, [
        quick(text="Load test", project=project, file=str(folder / "notes.txt")),
        quick(close=True), quick(), quick(send=True),
    ])[:4]
    assert typed["open"] and typed["files"] == 1 and not closed["open"]
    assert reopened["text"] == "Load test" and reopened["files"] == 1 and reopened["project"] == project
    assert not sent["open"] and not sent["text"] and not sent["error"], sent
    assert [(chat["id"], chat["project"]) for chat in chats()] == [(sent["thread"], project)]

    # The panel believes its last reply was lost, but the chat exists.
    # The same message starts nothing. A changed one gets its own chat.
    first = sent["thread"]
    same, changed = interface(home, [
        quick(text="Load test", project=project, lost=first, send=True),
        quick(text="Another text", lost=first, attempted="Load test", send=True),
    ])[:2]
    assert not same["open"] and not changed["open"], (same, changed)
    assert len(chats()) == 2 and first in {chat["id"] for chat in chats()}

    # A missing project keeps the message. A restart saves it for a new chat,
    # never as the draft of the chat that already uses the ID.
    missing, _, _ = interface(home, [
        quick(text="Waiting message", project="missing", send=True),
        quick(lost=first), {"cmd": "checkpoint"},
    ])[:3]
    assert missing["open"] and missing["error"] and missing["text"] == "Waiting message", missing
    assert len(chats()) == 2
    drafts = load.json.loads((home / "ui-restart.json").read_text())["drafts"]
    waiting = [id for id, draft in drafts.items() if draft["text"] == "Waiting message"]
    assert len(waiting) == 1 and waiting[0] != first, drafts


def main():
    if len(sys.argv) > 1:
        load.BUNDLE = Path(sys.argv[1]).resolve()
    with tempfile.TemporaryDirectory(prefix="helix-quick-", dir="/tmp") as directory:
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
                os.kill(service.pid, signal.SIGTERM)
                service.wait(timeout=10)
    print("Quick entry checks passed.")


if __name__ == "__main__":
    main()
