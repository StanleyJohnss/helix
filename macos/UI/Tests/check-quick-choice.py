#!/usr/bin/python3
"""Run after scripts/build.sh --fixture --release, with the same CARGO_TARGET_DIR."""
import json
import os
from pathlib import Path
import platform
import plistlib
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "scripts"))
import load


def main():
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    builds = (target / "fixture/release/build").glob("helix-desktop-*/out/outputs.json")
    outputs = max(builds, key=lambda path: path.stat().st_mtime_ns, default=None)
    info = load.BUNDLE / "Contents/Info.plist"
    if not outputs or not info.exists() or not plistlib.loads(info.read_bytes()).get("HelixFixture"):
        raise SystemExit("Build with scripts/build.sh --fixture --release first.")

    with tempfile.TemporaryDirectory(prefix="helix-choice-", dir="/tmp") as path:
        home = Path(path).resolve()
        # Link one test entry point to the app's actual Swift objects.
        units = {name: row["object"] for name, row in json.loads(outputs.read_bytes()).items() if name}
        triple = platform.machine() + "-apple-macosx14.4"
        sdk = subprocess.check_output(["xcrun", "--show-sdk-path"], text=True).strip()
        obj = home / "choice.o"
        subprocess.run(["xcrun", "swiftc", "-frontend", "-c", "-module-name", "HelixUI", "-target", triple,
                        "-sdk", sdk, "-swift-version", "5", "-parse-as-library", "-D", "HELIX_UI_TESTING",
                        "-primary-file", Path(__file__).resolve().with_name("QuickChoice.swift"), *units, "-o", obj],
                       cwd=ROOT / "desktop", check=True)
        binary = home / "Contents/MacOS"
        binary.mkdir(parents=True)
        for program in ["helix-service", "helix-worker", "rg"]:
            shutil.copy2(load.BUNDLE / "Contents/MacOS" / program, binary)
        subprocess.run(["xcrun", "swiftc", "-target", triple, obj, *units.values(), "-o", home / "check"], check=True)

        load.BUNDLE = home
        service = load.launch(home, "helix-service")
        try:
            load.wait_for(lambda: (home / "control.sock").exists(), "Fixture service did not start")
            subprocess.run([home / "check"], cwd=home, env=dict(HOME=str(home), HELIX_HOME=str(home), HELIX_FIXTURE="1"),
                           check=True, timeout=30)
            load.call(home, "stop")
            service.wait(timeout=10)
        finally:
            if service.poll() is None:
                service.terminate()
                service.wait(timeout=10)


if __name__ == "__main__":
    main()
