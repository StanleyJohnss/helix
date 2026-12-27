#!/usr/bin/env python3
"""Remove one protection at a time and expect its test to fail.

The checks run on copies under target/mutations.

    python3 scripts/mutations.py [name ...]
"""

from concurrent.futures import ThreadPoolExecutor
import os
import pathlib
import queue
import shutil
import subprocess
import sys
import threading

ROOT = pathlib.Path(__file__).resolve().parent.parent
WORK = ROOT / "target" / "mutations"
LANES = 3

SERVICE = ["--bin", "helix-service"]
BOUNDARIES = ["-p", "helix-worker", "--test", "boundaries"]
SWIFT = None

POLICY = "src/policy.rs"
PREVIEW = "macos/Artifacts/WebPreview.swift"

# name, guarantee, [(file, protection, replacement)], tests, filter
MUTATIONS = [
    ("no-copy", "original", [("src/copies.rs", "!path.starts_with(&app.root) && !trusted", "!path.starts_with(&app.root) && trusted")],
     SERVICE, "tests::project_folders_run"),
    ("follow-folder-link", "original", [("crates/worker/src/launch.rs", "!cwd.starts_with(private) || resolved == cwd", "true || resolved == cwd")],
     BOUNDARIES, "managed_workspace_cannot_be_replaced_with_a_link"),
    ("start-in-folder-link", "original", [("src/copies.rs", "layout.work.symlink_metadata()?.is_dir()", "layout.work.is_dir()")],
     SERVICE, "attacks::a_link_cannot_redirect"),
    ("keep-trust", "original", [("src/copies.rs", "if !on {\n                    for run", "if on {\n                    for run")],
     SERVICE, "tests::project_folders_run"),
    ("follow-guidance-link", "files", [("src/commands.rs", "libc::O_NONBLOCK | libc::O_NOFOLLOW)\n            .open(file)", "libc::O_NONBLOCK)\n            .open(file)")],
     SERVICE, "tests::oversized_or_non_utf8_project_guidance"),
    ("attach-link", "files", [("src/uploads.rs", "!folder.starts_with(area) || path.starts_with(area)", "true || !folder.starts_with(area) || path.starts_with(area)")],
     SERVICE, "attacks::links_left"),
    ("attach-late-link", "files", [("src/commands.rs", "libc::O_NONBLOCK | libc::O_NOFOLLOW_ANY", "libc::O_NONBLOCK")],
     SERVICE, "attacks::links_left"),
    ("read-other-memory", "files", [("crates/memory/src/archive/read.rs", "FROM memory_blocks b WHERE project=?1 AND (thread=?2 OR shared=1 OR {FAMILY_BLOCK}) AND id=?4",
                                     "FROM memory_blocks b WHERE (project=?1 OR 1) AND (thread=?2 OR 1 OR {FAMILY_BLOCK}) AND id=?4")],
     SERVICE, "attacks::a_source_id"),
    # Keep a throwing statement so Swift still type-checks the catch under -warnings-as-errors.
    ("artifact-requests", "network", [(PREVIEW, "try await Self.isolate(self.web.configuration)", "try Task.checkCancellation()")],
     SWIFT, ("An artifact reached the network",)),
    ("artifact-webrtc", "network", [(PREVIEW, "        Self.disableWebRTC(config)\n", "")],
     SWIFT, ("An artifact reached the network, UDP true", "An artifact opened a WebRTC peer")),
    ("unknown-allowed", "outside", [(POLICY, "_ => Class::Unknown,", "_ => Class::Internal,")],
     SERVICE, "tests::unknown_tools"),
]


def run(args, cwd, target):
    env = {**os.environ, "CARGO_TARGET_DIR": str(target), "CARGO_TERM_COLOR": "never"}
    done = subprocess.run(args, cwd=cwd, env=env, capture_output=True, text=True)
    return done.returncode, done.stdout + done.stderr


def check(tree, target, tests, wanted):
    """Returns whether the tests pass, or raises when they cannot run."""
    if tests is SWIFT:
        # Require a live TCP and peer control, as in check.sh --native.
        # A forbidden peer is observable even if this Mac sends no UDP.
        code, out = run(["sh", "macos/Artifacts/Tests/verify.sh", "--headless"], tree, target)
        if code:
            expected = tuple("Fixture failed " + failure for failure in wanted)
            if not any(line.startswith(expected) for line in out.splitlines()):
                raise RuntimeError(out[-2000:])
        else:
            for line in out.splitlines():
                if "UDP isolation is unverified" in line or "name lookups could not be observed" in line:
                    print(line, flush=True)
        return code == 0
    code, out = run(["cargo", "build", "-q", "-p", "helix-worker"], tree, target)
    if code == 0:
        code, out = run(["cargo", "test", "-q", "--no-run", *tests], tree, target)
    if code:
        raise RuntimeError(out[-2000:])
    code, out = run(["cargo", "test", *tests, wanted], tree, target)
    if "running 0 tests" in out or "test result:" not in out:
        raise RuntimeError(f"No tests match {wanted}\n{out[-2000:]}")
    return code == 0


def prepare(lane):
    tree, target = WORK / f"tree{lane}", WORK / f"build{lane}"
    shutil.rmtree(tree, ignore_errors=True)
    files = subprocess.run(["git", "ls-files", "-co", "--exclude-standard"], cwd=ROOT,
                           check=True, capture_output=True, text=True).stdout.splitlines()
    for name in files:
        source = ROOT / name
        if source.is_file():
            (tree / name).parent.mkdir(parents=True, exist_ok=True)
            # A fresh time, or cargo may keep a build of the last mutation.
            shutil.copy(source, tree / name)
    if not target.exists() and (ROOT / "target" / "debug").is_dir():
        target.mkdir(parents=True)
        subprocess.run(["cp", "-cR", ROOT / "target" / "debug", target / "debug"], check=True)
    return tree, target


def main():
    chosen = [m for m in MUTATIONS if not sys.argv[1:] or m[0] in sys.argv[1:]]
    work, failed, lock = queue.Queue(), [], threading.Lock()
    for mutation in chosen:
        work.put(mutation)

    def lane(number):
        tree, target = prepare(number)
        while True:
            try:
                name, guarantee, edits, tests, wanted = work.get_nowait()
            except queue.Empty:
                return
            saved = {}
            try:
                if not check(tree, target, tests, wanted):
                    raise RuntimeError("The test fails before anything is removed")
                for file, old, new in edits:
                    path = tree / file
                    text = path.read_text()
                    saved.setdefault(path, text)
                    if text.count(old) != 1:
                        raise RuntimeError(f"Expected this once in {file}: {old}")
                    path.write_text(text.replace(old, new))
                result = "NOT NOTICED" if check(tree, target, tests, wanted) else "noticed"
            except RuntimeError as error:
                result = f"ERROR {error}"
            finally:
                for path, text in saved.items():
                    path.write_text(text)
            with lock:
                print(f"{guarantee:9} {name:22} {result}", flush=True)
                if result != "noticed":
                    failed.append(name)

    # Thread.join() loses exceptions from setup and restoration, which can
    # make an interrupted run report every skipped mutation as detected.
    with ThreadPoolExecutor(max_workers=LANES) as pool:
        lanes = [pool.submit(lane, n) for n in range(min(LANES, len(chosen)))]
        for task in lanes:
            task.result()
    print(f"{len(chosen) - len(failed)} of {len(chosen)} removals were noticed")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
