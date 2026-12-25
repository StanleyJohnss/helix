import os
from pathlib import Path
import subprocess

env = dict(os.environ, GIT_CONFIG_GLOBAL="/dev/null", GIT_CONFIG_NOSYSTEM="1",
           GIT_AUTHOR_DATE="2026-01-05T10:00:00Z", GIT_COMMITTER_DATE="2026-01-05T10:00:00Z")


def git(*args):
    subprocess.run(["/usr/bin/git", *args], check=True, env=env)


git("init", "-q", "-b", "main")
git("config", "user.name", "Owner")
git("config", "user.email", "owner@example.org")
git("add", ".")
git("commit", "-qm", "Start")
with open("text.py", "a") as file:
    file.write("\n\ndef shorten(title, limit):\n    # TODO: cut at a word\n    return title[:limit]\n")
with open("notes.md", "a") as file:
    file.write("\nShort titles are cut at a word.\n")
Path("todo.txt").write_text("finish shorten\n")
