#!/usr/bin/env python3
"""Remove one protection at a time and expect its test to fail.

A guarantee in docs/SECURITY_PLAN.md counts only while a test notices that it
is gone. Works on copies under target/mutations, never on the checkout.

    python3 scripts/mutations.py [name ...]
"""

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
ATTACKS = ["-p", "helix-worker", "--test", "attacks"]
WORKER = ["-p", "helix-worker", "--lib"]
SWIFT = None

SANDBOX = "crates/worker/src/sandbox.rs"
POLICY = "src/policy.rs"
TOOLS = "src/tools.rs"
PREVIEW = "macos/Artifacts/WebPreview.swift"

# name, guarantee, [(file, protection, replacement)], tests, filter
MUTATIONS = [
    ("sandbox-off", "all", [(TOOLS, "worker.with_sandbox(Some(helix_worker::Sandbox::default()))", "worker.with_sandbox(None)")],
     SERVICE, "attacks::commands_reach"),
    ("write-anywhere", "original", [(SANDBOX, "(allow pseudo-tty)", "(allow pseudo-tty)\n(allow file-write*)")],
     SERVICE, "attacks::commands_reach"),
    ("no-copy", "original", [("src/copies.rs", "!path.starts_with(&app.root) && !trusted(app, id)", "!path.starts_with(&app.root) && trusted(app, id)")],
     SERVICE, "attacks::commands_reach"),
    ("replace-folder", "original", [(SANDBOX, '"deny file-write-create file-write-unlink"', '"allow file-write-create file-write-unlink"')],
     ATTACKS, "the_project_folder"),
    ("follow-folder-link", "original", [("crates/worker/src/launch.rs", "!cwd.starts_with(private) || resolved == cwd", "true || resolved == cwd")],
     SERVICE, "attacks::links_left"),
    ("start-in-folder-link", "original", [("src/copies.rs", "layout.work.symlink_metadata()?.is_dir()", "layout.work.is_dir()")],
     SERVICE, "attacks::links_left"),
    ("keep-trust", "original", [("src/copies.rs", "if !on {\n                    for run", "if on {\n                    for run")],
     SERVICE, "tests::project_folders_run"),
    ("writable-git", "original", [(SANDBOX, "profile.text.push_str(GIT_READ_ONLY);", "let _ = GIT_READ_ONLY;")],
     ATTACKS, "git_repositories"),
    ("read-anywhere", "files", [(SANDBOX, "(allow file-read-metadata)", "(allow file-read*)")],
     SERVICE, "attacks::commands_reach"),
    ("read-signing-key", "files", [(SANDBOX, "profile.text.push_str(SIGNING);", "let _ = SIGNING;")],
     ATTACKS, "signing_records"),
    ("follow-guidance-link", "files", [("src/commands.rs", "libc::O_NONBLOCK | libc::O_NOFOLLOW)\n            .open(file)", "libc::O_NONBLOCK)\n            .open(file)")],
     SERVICE, "attacks::links_left"),
    ("attach-link", "files", [("src/uploads.rs", "!folder.starts_with(area) || path.starts_with(area)", "true || !folder.starts_with(area) || path.starts_with(area)")],
     SERVICE, "attacks::links_left"),
    ("attach-late-link", "files", [("src/commands.rs", "libc::O_NONBLOCK | libc::O_NOFOLLOW_ANY", "libc::O_NONBLOCK")],
     SERVICE, "attacks::links_left"),
    ("read-other-memory", "files", [("crates/memory/src/archive.rs", "FROM memory_blocks b WHERE project=?1 AND (thread=?2 OR shared=1 OR {FAMILY_BLOCK}) AND id=?4",
                                     "FROM memory_blocks b WHERE (project=?1 OR 1) AND (thread=?2 OR 1 OR {FAMILY_BLOCK}) AND id=?4")],
     SERVICE, "attacks::hostile"),
    ("shared-memory", "network", [(SANDBOX, "(allow ipc-posix-sem)", "(allow ipc-posix-sem)\n(allow ipc-posix-shm*)")],
     ATTACKS, "posix_shared"),
    ("network-on", "network", [(SANDBOX, '"(deny network*)\\n"', '"(allow network*)\\n"')],
     SERVICE, "attacks::commands_reach"),
    ("any-proxy-host", "network", [("crates/worker/src/proxy.rs", '"static.crates.io:443"]', '"static.crates.io:443", "example.com:443"]')],
     WORKER, "proxy::"),
    ("fetch-without-asking", "network", [(POLICY, 'Class::Fetch => ("ask", "policy", ""),', 'Class::Fetch => ("allow", "policy", ""),')],
     SERVICE, "attacks::a_download"),
    ("fetch-another-state", "network", [("crates/worker/src/fetch.rs", "plan.digest == approved,", "plan.digest == approved || true,")],
     SERVICE, "tests::a_download_runs_once"),
    ("artifact-requests", "network", [(PREVIEW, "try await Self.isolate(self.web.configuration)", "")],
     SWIFT, "An artifact reached the network"),
    ("artifact-webrtc", "network", [(PREVIEW, "        Self.disableWebRTC(config)\n", "")],
     SWIFT, "An artifact reached the network"),
    ("hidden-tools", "outside", [
        (POLICY, 'Class::Effect if r.protected => ("deny", "policy", HIDDEN),', 'Class::Effect if r.protected => ("allow", "policy", ""),'),
        (TOOLS, "    if r.protected {\n        return list;\n    }\n", "")],
     SERVICE, "attacks::hidden_tools"),
    ("hidden-tools-policy", "outside", [(POLICY, 'Class::Effect if r.protected => ("deny", "policy", HIDDEN),', 'Class::Effect if r.protected => ("allow", "policy", ""),')],
     SERVICE, "tests::unknown_tools"),
    ("leave-sandbox", "outside", [(POLICY, 'p.args["sandbox"] == false', 'p.args["sandbox"] == 0')],
     SERVICE, "attacks::hostile"),
    ("unknown-allowed", "outside", [(POLICY, 'Class::Unknown => (\n            "deny",', 'Class::Unknown => (\n            "allow",')],
     SERVICE, "tests::unknown_tools"),
    ("leave-processes", "outside", [(SANDBOX, "crate::limits::stop_all(&self.marker)", 'crate::limits::stop_all("org.helix.none")')],
     ATTACKS, "detached_processes"),
]


def run(args, cwd, target):
    env = {**os.environ, "CARGO_TARGET_DIR": str(target), "CARGO_TERM_COLOR": "never"}
    done = subprocess.run(args, cwd=cwd, env=env, capture_output=True, text=True)
    return done.returncode, done.stdout + done.stderr


def check(tree, target, tests, name):
    """Returns whether the tests pass, or raises when they cannot run."""
    if tests is SWIFT:
        code, out = run(["sh", "macos/Artifacts/Tests/verify.sh"], tree, target)
        if code and name not in out:
            raise RuntimeError(out[-2000:])
        return code == 0
    code, out = run(["cargo", "build", "-q", "-p", "helix-worker"], tree, target)
    if code == 0:
        code, out = run(["cargo", "test", "-q", "--no-run", *tests], tree, target)
    if code:
        raise RuntimeError(out[-2000:])
    code, out = run(["cargo", "test", *tests, name], tree, target)
    if "running 0 tests" in out or "test result:" not in out:
        raise RuntimeError(f"No tests match {name}\n{out[-2000:]}")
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

    lanes = [threading.Thread(target=lane, args=(n,)) for n in range(min(LANES, len(chosen)))]
    for thread in lanes:
        thread.start()
    for thread in lanes:
        thread.join()
    print(f"{len(chosen) - len(failed)} of {len(chosen)} removals were noticed")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
