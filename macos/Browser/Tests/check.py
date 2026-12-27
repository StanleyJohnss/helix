#!/usr/bin/env python3
"""Check Mac access with simulated permissions and screen captures."""
import argparse
from pathlib import Path
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--access", action="store_true", required=True)
parser.add_argument("--preview", action="store_true", help="Save the controls preview")
args = parser.parse_args()

browser = Path(__file__).resolve().parents[1]
sources = ["AgentPointer.swift", "BrowserSupport.swift", "MacAccess.swift", "MacControl.swift",
           "MacEvents.swift", "MacControlsPanel.swift", "Tests/MacAccessChecks.swift"]
with tempfile.TemporaryDirectory(prefix="helix-browser-") as scratch:
    runner = Path(scratch) / "MacAccessChecks"
    subprocess.run([browser.parent / "Tests/swiftc.sh", "--palette", "-swift-version", "5",
                    "-D", "HELIX_UI_TESTING", *(browser / name for name in sources),
                    browser.parent / "Workspace/Address.swift", "-o", runner], check=True)
    options = []
    if args.preview:
        output = browser.parents[1] / "dist/Previews/Mac-Controls.png"
        output.parent.mkdir(parents=True, exist_ok=True)
        options.append(output)
    subprocess.run([runner, *options], check=True, timeout=20)
