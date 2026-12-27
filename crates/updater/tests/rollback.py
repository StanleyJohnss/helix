#!/usr/bin/env python3
"""Exercise a tampered download and a failed native launch using only temporary app copies."""
import json
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys
import tempfile
import time

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "scripts"))
from fixture import BUNDLE, call, wait_for


def quiet(*args):
    subprocess.run(args, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)


def sign(app):
    quiet("/usr/bin/codesign", "--force", "--sign", "-", "--options", "runtime", app)
    quiet("/usr/bin/codesign", "--verify", "--deep", "--strict", app)


def info(app):
    meta = plistlib.loads((app / "Contents/Info.plist").read_bytes())
    if meta.get("CFBundleIdentifier") != "org.helix.desktop.fixture" or not meta.get("HelixFixture"):
        raise RuntimeError("An isolated fixture build is required")
    return meta


def prepare(app, key, build):
    meta = info(app)
    meta.update(HelixUpdatePublicKey=key, HelixBuild=build, CFBundleVersion=str(build))
    (app / "Contents/Info.plist").write_bytes(plistlib.dumps(meta))
    sign(app)


def scenario(folder):
    info(BUNDLE)
    live = folder / "Helix.app"
    candidate = folder / "Build/Helix.app"
    channel = folder / "Updates"
    home = folder / "Profile"
    home.mkdir(mode=0o700)
    shutil.copytree(BUNDLE, live)
    updater = live / "Contents/MacOS/helix-update"
    signing = folder / "Signing"
    public = subprocess.check_output([updater, "key", signing], text=True).strip()
    prepare(live, public, 101)
    shutil.copytree(live, candidate)
    # Replace only the test candidate's interface. Its service must be stopped on rollback.
    main = candidate / "Contents/MacOS/Helix"
    source = folder / "exit.c"
    source.write_text("int main(void){ return 7; }\n")
    quiet("/usr/bin/clang", "-mmacosx-version-min=14.4", source, "-o", main)
    prepare(candidate, public, 102)
    quiet(updater, "stage", signing, candidate, channel)
    assert subprocess.run([updater, "stage", signing, live, channel],
                          capture_output=True, check=False).returncode != 0
    manifest = json.loads((channel / "latest.json").read_text())
    archive = channel / manifest["release"]["file"]
    with archive.open("r+b") as data:
        data.seek(120)
        byte = data.read(1)[0]
        data.seek(120)
        data.write(bytes([byte ^ 1]))
    after = home / "after.json"
    after.write_text(json.dumps([{"cmd": "snapshot"}, {"cmd": "quit"}]))
    env = dict(HOME=str(home), HELIX_HOME=str(home), HELIX_FIXTURE="1",
               HELIX_UPDATE_SMOKE=str(after), PATH="/usr/bin:/bin:/usr/sbin:/sbin",
               LANG="en_US.UTF-8")
    service = subprocess.Popen([live / "Contents/MacOS/helix-service"], cwd=home, env=env,
                               stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)
    try:
        wait_for(lambda: (home / "control.sock").exists(), "The isolated service did not start")
        assert call(home, "snapshot")["fixture"] is True
        wait_for(lambda: call(home, "snapshot")["update"]["status"] == "error",
                 "A tampered update was not rejected")
        assert "checksum" in call(home, "snapshot")["update"]["message"].lower()
        with archive.open("r+b") as data:
            data.seek(120)
            data.write(bytes([byte]))
        project = call(home, "project.create", name="Rollback test")
        call(home, "update.check")
        wait_for(lambda: call(home, "snapshot")["update"]["status"] == "ready",
                 "Replacement did not prepare")
        # A .noindex parent alone still allows Launch Services to pick up
        # the staged copy as a second application.
        assert not list(folder.glob(".helix-update-*.noindex/*.app"))
        [prepared] = folder.glob(".helix-update-*.noindex/Helix.app.noindex")
        assert info(prepared)["HelixBuild"] == 102
        start = time.monotonic()
        assert call(home, "update.install")["status"] == "installing"
        assert service.wait(timeout=15) == 0
        receipt = home / "update-rollback-102"
        wait_for(receipt.is_file, "Missing rollback record", 40)
        wait_for(lambda: (home / "smoke-results.json").exists(), "Restored UI did not launch", 20)
        result = call(home, "snapshot")
        assert receipt.read_bytes() == b"Update rolled back.\n"
        assert info(live)["HelixBuild"] == 101
        assert result["update"]["build"] == 101 and result["fixture"]
        assert result["projects"][0]["id"] == project["id"]
        assert not (home / "last-update.json").exists()
        quiet("/usr/bin/codesign", "--verify", "--deep", "--strict", live)
        print("Refused changed ZIP and downgrade. Restored signed build 101 and original project in",
              round((time.monotonic() - start) * 1000), "ms.")
    finally:
        if (home / "control.sock").exists():
            try:
                if call(home, "snapshot")["fixture"]:
                    call(home, "stop")
            except (OSError, RuntimeError):
                pass
        if service.poll() is None:
            service.terminate()
            service.wait(timeout=10)
        wait_for(lambda: not (home / "control.sock").exists(), "Temporary service still running", 15)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix=".helix-rollback-", suffix=".noindex", dir="/tmp") as tmp:
        scenario(Path(tmp).resolve())
