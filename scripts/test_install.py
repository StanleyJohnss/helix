#!/usr/bin/env python3
"""Exercise local installation with fresh signing keys, a temporary home and release binaries."""

import hashlib
import json
import os
from pathlib import Path
import platform
import plistlib
import runpy
import shutil
import subprocess
import sys
import tempfile
import time
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
BINARIES = ("Helix", "helix-cli", "helix-service", "helix-update", "helix-worker")


def wait_until(check):
    end = time.monotonic() + 20
    while time.monotonic() < end:
        if check():
            return
        time.sleep(0.1)
    raise RuntimeError("Timed out waiting for the isolated service")


def check_renewal():
    """A valid development identity on another team must never replace a missing key."""
    resolve = runpy.run_path(str(ROOT / "desktop/package.py"))["renewal_identity"]
    renewed = hashlib.sha1(b"new").hexdigest().upper()
    certificates = b"-----BEGIN CERTIFICATE-----\nbmV3\n-----END CERTIFICATE-----"

    def select(team):
        outputs = [certificates, b"subject=\n    OU=" + team]
        with patch.object(subprocess, "check_output", side_effect=outputs):
            return resolve({renewed}, "LOCAL12345")

    assert select(b"LOCAL12345") == renewed
    try:
        select(b"OTHER12345")
    except ValueError as error:
        assert "Apple Development" in str(error)
    else:
        raise AssertionError("Selected a replacement key from another team")
    print("Verified Apple Development renewal and refusal to switch teams or fall back to ad hoc.")


def check_symbols(build, app):
    """Cargo's incremental profile can leave local functions in the packaged release."""
    macos = app / "Contents/MacOS"
    for name in BINARIES:
        source = build / name
        shipped = macos / name
        uuids = subprocess.check_output(["xcrun", "dwarfdump", "--uuid", source, shipped], text=True)
        original, bundled = (line.split()[1] for line in uuids.splitlines())
        assert original == bundled, f"Crash report UUID mismatch for {name}"
        assert b" t " in subprocess.check_output(["xcrun", "nm", "-U", source]), name
        assert b" t " not in subprocess.check_output(["xcrun", "nm", "-U", shipped]), name
    for executable in macos.iterdir():
        if executable.is_file():
            assert bytes(Path.home()) + b"/" not in executable.read_bytes(), executable.name
    print("Verified local function symbols, matching stripped binaries and no builder home paths.")


def scenario(scratch, development=False):
    checkout, home = scratch / "source", scratch / "home"
    build = checkout / "target/release"
    tools = checkout / "target/helix-tools" / (platform.machine() + "-14.4")
    support = home / "Library/Application Support"
    support.mkdir(parents=True)
    for pattern in (
        "LICENSE", "desktop/package.py", "desktop/migrate_signing.py", "scripts/install.sh", "scripts/build.sh", "macos/Info.plist",
        "macos/Helix.entitlements", "macos/System/build.sh", "macos/System/Wake*.swift", "macos/System/org.helix.*.plist",
        "macos/Video/build.sh", "macos/Video/*.swift",
        "macos/Documents/build.sh", "macos/Documents/*.swift",
        "macos/Browser/build.sh", "macos/Browser/BridgeProtocol.swift", "macos/Browser/Host/main.swift",
        "macos/Browser/Extension/*.js", "macos/Browser/Extension/manifest.json", "macos/Browser/help.json",
        "assets/macos/Helix.icns", "assets/macos/helixCoil*.png", "assets/macos/helixTemplate*.png",
        "assets/macos/Fonts/Inter*.ttf", "assets/macos/Fonts/Inter-OFL.txt",
    ):
        for source in ROOT.glob(pattern):
            dest = checkout / source.relative_to(ROOT)
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(source, dest)
    build.mkdir(parents=True)
    for name in BINARIES:
        shutil.copy(TARGET / "release" / name, build / name)
    (tools / "bin").mkdir(parents=True)
    for item in ("bin/rg", "THIRD-PARTY-NOTICES.txt", "ripgrep-15.2.0-notices.txt"):
        shutil.copy(TARGET / "helix-tools" / tools.name / item, tools / item)

    env = dict(HOME=str(home), CFFIXED_USER_HOME=str(home), TMPDIR=str(scratch) + "/",
               HELIX_SIGN_IDENTITY="-", PATH="/usr/bin:/bin:/usr/sbin:/sbin",
               LANG="en_US.UTF-8", MACOSX_DEPLOYMENT_TARGET="14.4")

    def run(*args, rejected=False):
        result = subprocess.run(args, cwd=checkout, env=env, capture_output=True)
        if (result.returncode != 0) != rejected:
            raise RuntimeError(f"Unexpected result from {args[0]} (exit {result.returncode})")
        return result

    package = ["/usr/bin/python3", "-I", "-B", "desktop/package.py", build, tools, "false", "false"]
    install = "scripts/install.sh"
    profile = home / ".helix"
    rules = profile / "agents.md"
    original = checkout / "dist/Helix.app"
    apps = home / "Applications"
    live = apps / "Helix.app"
    feed = apps / ".helix-update-feed.noindex"
    private = checkout / ".helix-local/update"
    keys = support / "org.helix.signing/update"
    key, legacy = keys / "channel.key", private / "channel.key"
    run(*package)
    check_symbols(build, original)
    inode = original.stat().st_ino
    assert not legacy.exists() and key.stat().st_mode & 0o777 == 0o600
    assert all(p.stat().st_mode & 0o777 == 0o700 for p in (keys.parent, keys))

    # A key left in the checkout moves out unchanged. --check only asks for a build.
    public = run(build / "helix-update", "key", keys).stdout
    key.rename(legacy)
    run(install, "--check", rejected=True)
    assert legacy.is_file() and not key.exists()
    run(*package)
    assert not legacy.exists() and run(build / "helix-update", "key", keys).stdout == public

    # Two copies are refused, whether identical or not, and neither is touched.
    seed = key.read_bytes()
    for other in (seed, bytes(b ^ 1 for b in seed)):
        legacy.touch(mode=0o600)
        legacy.write_bytes(other)
        run(*package, rejected=True)
        run(install, rejected=True)
        assert legacy.read_bytes() == other and key.read_bytes() == seed and not apps.exists()
        legacy.unlink()
    print("Verified the signing key migration and refusal to replace either of two keys.")
    run(install, "--check")
    assert not apps.exists() and not (private / "installation.json").exists()
    # Reject an indirect target, an existing app, an unrelated feed and a changed signature.
    apps.symlink_to(support)
    run(install, rejected=True)
    assert not (support / "Helix.app").exists()
    apps.unlink()
    live.mkdir(parents=True)
    (live / "other").touch()
    run(install, rejected=True)
    assert (live / "other").exists() and original.stat().st_ino == inode
    live.rename(home / "unrelated")
    feed.mkdir(mode=0o700)
    run(install, rejected=True)
    feed.rmdir()
    plist = original / "Contents/Info.plist"
    valid = plist.read_bytes()
    plist.write_bytes(valid + b"\n")
    run(install, "--check", rejected=True)
    plist.write_bytes(valid)
    mode = plist.stat().st_mode & 0o777
    plist.chmod(mode | 0o020)
    run(install, "--check", rejected=True)
    plist.chmod(mode)
    assert not profile.exists()
    run(install)
    assert rules.read_bytes() == b"" and rules.stat().st_mode & 0o777 == 0o600
    for folder in (profile, profile / "skills", profile / "scratch"):
        assert folder.is_dir() and folder.stat().st_mode & 0o777 == 0o700
    rules.write_text("Keep my instructions.")
    run(install, "--undo")
    run(install)
    assert rules.read_text() == "Keep my instructions."
    print("Verified private Helix folders before first launch and preserved instructions on reinstall.")
    assert live.stat().st_ino == inode and not original.exists()
    assert feed.stat().st_mode & 0o777 == 0o700
    assert (private / "installation.json").stat().st_mode & 0o777 == 0o600
    print("Verified the move, ownership checks, signature check and refusal to overwrite another app.")

    # Simulate a second worktree with no installation record. Even a rebuild
    # through the familiar path must leave the installed app and feed alone.
    receipt = private / "installation.json"
    receipt.rename(scratch / "saved-record")
    run(*package)
    run(*package)
    assert original.is_symlink() and os.readlink(original) == ".development.noindex/Helix.app"
    assert original.resolve().is_dir() and live.stat().st_ino == inode
    run(original / "Contents/MacOS/Helix", "--check-interface")
    assert not (feed / "latest.json").exists()
    original.unlink()
    (scratch / "saved-record").rename(receipt)

    lock = feed / ".stage.lock"
    lock.symlink_to(home / "outside-channel")
    run(build / "helix-update", "stage", keys, live, feed, rejected=True)
    assert not (home / "outside-channel").exists() and not (feed / "latest.json").exists()
    lock.unlink()

    # A checkout that lost its signing key must never silently adopt another one.
    saved = keys / "test-saved.key"
    key.rename(saved)
    run(*package, rejected=True)
    assert not key.exists()
    run(build / "helix-update", "key", keys)
    run(*package, rejected=True)
    assert not original.exists() and not (feed / "latest.json").exists()
    saved.replace(key)

    template = checkout / "macos/Info.plist"
    info = plistlib.loads(template.read_bytes())
    info["HelixInstallTest"] = True
    template.write_bytes(plistlib.dumps(info))
    run(*package)
    manifest = json.loads((feed / "latest.json").read_bytes())
    assert manifest["release"]["version"] == info["CFBundleShortVersionString"]
    assert manifest["release"]["build"] > plistlib.loads(valid)["HelixBuild"]
    assert live.stat().st_ino == inode and not original.exists()
    assert (live / "Contents/Info.plist").read_bytes() == valid
    print("Verified the channel binding and update staging without replacing the installed bundle.")

    # No UI, account authorization, registrations or installation of the staged update.
    service = subprocess.Popen([live / "Contents/MacOS/helix-service"], env=env, cwd=home,
                               stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)
    try:
        socket = support / "org.helix.desktop/control.sock"
        wait_until(socket.exists)
        # Exercise the production path check, which the fixture service skips.
        for binary in ("helix-cli", "Helix"):
            link = scratch / "helix"
            link.symlink_to(live / "Contents/MacOS" / binary)
            assert json.loads(run(link, "status", "--json").stdout) == []
            link.unlink()
        run(install, "--undo", rejected=True)

        def prepared():
            return any(p.parent != feed and json.loads(p.read_bytes()) == manifest
                       for p in apps.glob(".helix-update-*.noindex/latest.json"))

        wait_until(prepared)
        assert service.poll() is None
    finally:
        if service.poll() is None:
            service.terminate()
        assert service.wait(12) == 0
    wait_until(lambda: not socket.exists())
    if development:
        # Only codesign and security need the real login keychain. Keep all Helix
        # paths in the disposable home, including the Ed25519 channel.
        driver = """
import runpy, sys
from pathlib import Path
from unittest.mock import patch
home = Path(sys.argv[1])
sys.argv = sys.argv[2:]
with patch.object(Path, "home", return_value=home):
    runpy.run_path(sys.argv[0], run_name="__main__")
"""
        python = ["/usr/bin/python3", "-I", "-B", "-c", driver, home]
        migrate = [*python, "desktop/migrate_signing.py", build, tools]
        auto = [*python, "desktop/package.py", build, tools, "false", "true"]
        env["HOME"] = str(Path.home())
        del env["CFFIXED_USER_HOME"]
        old = receipt.read_bytes()
        env["HELIX_SIGN_IDENTITY"] = "Apple Development"
        run(*migrate)
        backup = feed / "Helix-adhoc.app.noindex"
        assert backup.stat().st_ino == inode and rules.read_text() == "Keep my instructions."
        assert json.loads(receipt.read_bytes())["team"].startswith("development:")
        assert plistlib.loads((live / "Contents/Info.plist").read_bytes())["HelixLocalWake"]
        # Simulate interruption between the two receipt writes.
        (feed / ".channel.json").write_bytes(old)
        run(*migrate)
        assert receipt.read_bytes() == (feed / ".channel.json").read_bytes()
        env["HELIX_SIGN_IDENTITY"] = "-"
        run(*auto, rejected=True)
        del env["HELIX_SIGN_IDENTITY"]
        run(*auto)
        env.update(HOME=str(home), CFFIXED_USER_HOME=str(home))
        assert json.loads((feed / "latest.json").read_bytes())["release"]["build"] > \
            plistlib.loads((live / "Contents/Info.plist").read_bytes())["HelixBuild"]
        assert key.read_bytes() == seed
        inode = live.stat().st_ino
        print("Verified migration, interrupted receipt recovery and automatic signed update staging.")
    run(install, "--undo")
    assert original.stat().st_ino == inode and not live.exists()
    assert not (private / "installation.json").exists() and (feed / "latest.json").is_file()
    assert (support / "org.helix.desktop/history.sqlite3").is_file()
    assert rules.read_text() == "Keep my instructions."
    run("codesign", "--verify", "--deep", "--strict", original)
    print("The service prepared the hidden update and blocked a live move. Undo preserved data and signatures.")


if __name__ == "__main__":
    check_renewal()
    with tempfile.TemporaryDirectory(dir="/private/tmp", prefix=".hi-", suffix=".noindex") as temp:
        scenario(Path(temp), "--development" in sys.argv[1:])
