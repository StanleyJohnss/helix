#!/usr/bin/env python3
"""Check the local protocol, versions, Markdown links and mutation inputs."""

import html
import os
from pathlib import Path
import plistlib
import re
import runpy
import subprocess
import sys
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parents[1]


def protocol():
    source = (ROOT / "src/commands.rs").read_text()
    dispatch = source.split("async fn command(", 1)[1].split("\n}", 1)[0]
    # Match the dispatcher's literal arms (including grouped, multiline ones),
    # early returns and matches! guards. Other functions also match on strings.
    arms = re.findall(r'(?m)^\s*("[\w.-]+"(?:\s*\|\s*"[\w.-]+")*)\s*=>', dispatch)
    guards = re.findall(r'matches!\(\s*cmd\s*,([^)]*)\)', dispatch)
    commands = set(re.findall(r'"([\w.-]+)"', " ".join(arms + guards)))
    # The subscription and update handshake own their sockets directly.
    ipc_server = (ROOT / "src/ipc.rs").read_text()
    commands.update(re.findall(r'\bif\s+cmd\s*==\s*"([\w.-]+)"\s*\{', ipc_server))
    commands.update(re.findall(r'\bcmd\s*==\s*"([\w.-]+)"', dispatch))
    for prefix, cases in re.findall(
        r'cmd\.strip_prefix\("(\w+\.)"\)\s*\{[^{}]*?matches!\(op,([^)]*)\)', dispatch
    ):
        commands.update(prefix + name for name in re.findall(r'"(\w+)"', cases))

    ipc = (ROOT / "docs/ipc.md").read_text()
    # Snapshots and paging are documented in prose above the command table.
    snapshots, table = ipc.split("## Commands", 1)
    names = "\n".join(re.findall(r"^\|([^|]+)\|", table, re.M))
    documented = set(re.findall(r"`([\w.*-]+)`", names))
    documented.update(re.findall(r"`(snapshot(?:\.wait)?)`", snapshots))
    documented.update(re.findall(r"`([\w.-]+) \{[^`]*\}`", snapshots))
    for command in sorted(commands - documented):
        yield f"docs/ipc.md: missing command {command}"
    # Other modules own the individual operations in delegated namespaces.
    families = re.findall(r'cmd\.(?:strip_prefix|starts_with)\("(\w+)\."\)', dispatch)
    for cases in re.findall(r'matches!\(kind,([^)]*)\)', dispatch):
        families.extend(re.findall(r'"(\w+)"', cases))
    for family in sorted(set(families)):
        if not any(name.startswith(family + ".") for name in documented):
            yield f"docs/ipc.md: missing command family {family}.*"


def versions():
    # The system Python on macOS predates tomllib.
    package = (ROOT / "Cargo.toml").read_text().split("[package]", 1)[1].split("[", 1)[0]
    version = re.search(r'(?m)^version\s*=\s*"([^"]+)"', package)[1]
    with (ROOT / "macos/Info.plist").open("rb") as file:
        app = plistlib.load(file).get("CFBundleShortVersionString")
    if app != version:
        yield f"macos/Info.plist: expected version {version} from Cargo.toml, got {app}"
    for path in ("README.md", "docs/progress.md"):
        # Standalone introductions identify the source version. Leave historical
        # measurements and release headings tied to their original builds.
        if not re.search(rf"(?m)^Helix {re.escape(version)} ", (ROOT / path).read_text()):
            yield f"{path}: expected a paragraph starting with Helix {version}"


def mutations():
    cases = runpy.run_path(str(ROOT / "scripts/mutations.py"))["MUTATIONS"]
    for name, _, edits, _, _ in cases:
        for path, old, _ in edits:
            target = ROOT / path
            hits = target.read_text().count(old) if target.is_file() else 0
            if hits != 1:
                yield f"scripts/mutations.py: {name} expected one match in {path}, got {hits}"


def markdown(text):
    """Collect headings and local link candidates outside fenced and inline code."""
    anchors, links, fence = set(), [], None
    for number, line in enumerate(text.splitlines(), 1):
        if fence:
            if re.fullmatch(rf" {{0,3}}{fence}{fence[0]}*\s*", line):
                fence = None
            continue
        start = re.match(r" {0,3}(`{3,}|~{3,})", line)
        if start:
            fence = start[1]
            continue
        heading = re.match(r" {0,3}#{1,6}\s+(.+)", line)
        if heading:
            title = re.sub(r"\[([^]]+)\]\([^)]+\)", r"\1", heading[1]).strip()
            slug = re.sub(r"[^\w -]", "", html.unescape(title).lower()).replace(" ", "-")
            anchor, n = slug, 0
            while anchor in anchors:
                n += 1
                anchor = f"{slug}-{n}"
            anchors.add(anchor)
        line = re.sub(r"(`+).*?\1", "", line)
        anchors.update(re.findall(r'<[^>]+\b(?:id|name)=["\']([^"\']+)', line))
        for link in re.finditer(
            r'(?:\]\(\s*|^ {0,3}\[[^]]+\]:\s*)(?:<([^>]+)>|((?:[^()\s]|\([^()]*\))+))'
            r'|<(?:a|img)\b[^>]*?\b(?:href|src)=["\']([^"\']+)', line
        ):
            links.append((number, next(value for value in link.groups() if value)))
    return anchors, links


def links():
    files = subprocess.check_output(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"], cwd=ROOT
    )
    paths = {Path(p) for p in os.fsdecode(files).split("\0") if p and (ROOT / p).is_file()}
    docs = {
        p: markdown((ROOT / p).read_text())
        for p in sorted(paths)
        if p.suffix.lower() in (".md", ".markdown")
    }
    paths.update(parent for p in list(paths) for parent in p.parents)
    for path, (_, items) in docs.items():
        for number, href in items:
            url = urlsplit(html.unescape(href))
            if url.scheme or url.netloc:
                continue
            name = unquote(url.path)
            base = Path() if name.startswith("/") else path.parent
            target = Path(os.path.normpath(base / name.lstrip("/"))) if name else path
            fragment = unquote(url.fragment)
            if target not in paths:
                yield f"{path}:{number}: missing target {href}"
            elif fragment and target in docs and fragment not in docs[target][0]:
                yield f"{path}:{number}: missing heading {href}"


def main():
    errors = [*protocol(), *versions(), *mutations(), *links()]
    for error in errors:
        print(error, file=sys.stderr)
    if errors:
        return 1
    print("IPC commands, versions, Markdown links and mutation inputs checked.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
