"""Build a disposable Mac form with a unique bundle ID for one test."""

import plistlib
import subprocess
import uuid
from contextlib import contextmanager
from pathlib import Path


@contextmanager
def form_app(folder, *args):
    app = Path(folder) / "Form.app"
    executable = app / "Contents/MacOS/Form"
    executable.parent.mkdir(parents=True)
    bundle = "org.helix.fixture.form." + str(uuid.uuid4())
    (app / "Contents/Info.plist").write_bytes(plistlib.dumps({
        "CFBundleIdentifier": bundle, "CFBundleExecutable": "Form", "CFBundlePackageType": "APPL",
        "CFBundleName": "Helix Test Form", "CFBundleVersion": "1",
    }))
    subprocess.run(["xcrun", "swiftc", "-parse-as-library", Path(__file__).with_name("Form.swift"),
                    "-o", executable], check=True)
    subprocess.run(["codesign", "--force", "--sign", "-", app], check=True)
    form = subprocess.Popen([executable, folder, *args], stdin=subprocess.DEVNULL)
    try:
        yield form, bundle
    finally:
        if form.poll() is None:
            form.terminate()
            form.wait(timeout=5)
