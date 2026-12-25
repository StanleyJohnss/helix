#!/usr/bin/env python3
"""Use a fresh WebKit profile and a loopback-only synthetic account."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import platform
import plistlib
import sys
import subprocess
import tempfile
import threading
import uuid

browser = Path(__file__).resolve().parents[1]


class Fixture(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path == "/redirect":
            self.send_response(302)
            self.send_header("Location", self.server.other + "/arrived")
            self.end_headers()
            return
        if self.path == "/dropped":
            self.close_connection = True
            return
        self.send_response(200)
        if self.path == "/attachment":
            self.send_header("Content-Type", "application/pdf")
            self.send_header("Content-Disposition", "attachment; filename=report.pdf")
            self.send_header("Content-Length", "6")
            self.end_headers()
            self.wfile.write(b"report")
            return
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Cache-Control", "no-store")
        if self.path == "/login":
            self.send_header("Set-Cookie", "fixture=visible; HttpOnly; Path=/; Max-Age=1800; SameSite=Lax")
        self.end_headers()
        signed_in = self.headers.get("Cookie") == "fixture=visible"
        body = """<!DOCTYPE html><title>Helix local fixture</title>
            <label>Name<input id="name"></label><label>City<input id="city" value="Harbor"></label>
            <input type="password" id="protected" value="sensitive-fixture">
            <input type="file" aria-label="Attachment">
            <div contenteditable aria-label="Note" oninput="this.dataset.edited='1'">Draft</div>
            <button id="check">Check</button><p id="output"></p>
            <a href="javascript:void(document.getElementById('output').textContent='Link worked')">Action</a>
            <a href="mailto:contact@example.invalid">Email</a>
            <a href="tel:+12025550123">Phone</a>
            <a href="OTHER_ORIGIN/linked">Other site</a>
            <a href="/dialog" target="_blank">Popup</a>
            <iframe srcdoc="Embedded content"></iframe>
            <fieldset disabled><button>Unavailable</button></fieldset>
            <textarea id="details" aria-label="Details"></textarea>
            <form onsubmit="return false"><button id="submitter" formaction="/first">Submit</button></form>
            <script>
            document.querySelector('#details').value = 'x'.repeat(8192);
            if (location.pathname === "/login") document.querySelector('a[href^="mailto:"]').click();
            document.querySelector('#check').onclick = () => {
                const note = document.querySelector('[contenteditable]');
                if (document.querySelector('#name').value === 'Ada' && document.querySelector('#city').value === 'Harbor'
                    && note.innerText.replace(/\\n$/, '') === 'Updated <plain text>\\nΚαλημέρα' && note.dataset.edited === '1')
                    document.querySelector('#output').textContent = 'Correct field';
                document.querySelector('#protected').remove();
            };
            </script>""".replace("OTHER_ORIGIN", self.server.other)
        self.wfile.write((body + ("<p>Fixture signed in</p>" if signed_in else "")).encode())

    def log_message(self, *args):
        pass


with tempfile.TemporaryDirectory(prefix="helix-browser-") as scratch:
    runner = Path(scratch) / "BrowserChecks"
    if "--access" in sys.argv:
        sources = ["AgentPointer.swift", "BrowserSupport.swift", "MacAccess.swift", "MacControl.swift", "MacEvents.swift",
                   "MacControlsPanel.swift", "Tests/MacAccessChecks.swift"]
        subprocess.run(["xcrun", "swiftc", "-parse-as-library", "-D", "HELIX_UI_TESTING", "-warnings-as-errors",
                        "-target", platform.machine() + "-apple-macosx14.4",
                        *(browser / name for name in sources),
                        browser.parent / "Workspace/Address.swift",
                        *(browser.parent / "UI" / name for name in ("Palette.swift", "Theme.swift", "Surfaces.swift")), "-o", runner], check=True)
        options = []
        if "--preview" in sys.argv:
            output = browser.parents[1] / "dist/Previews/Mac-Controls.png"
            output.parent.mkdir(parents=True, exist_ok=True)
            options.append(output)
        subprocess.run([runner, *options], check=True, timeout=20)
        sys.exit(0)
    load = ["-O", "-D", "HELIX_BROWSER_LOAD"] if "--window" in sys.argv and "--load" in sys.argv else []
    subprocess.run(["xcrun", "swiftc", *load, "-parse-as-library", "-D", "HELIX_UI_TESTING",
                    "-target", platform.machine() + "-apple-macosx14.4",
                    *sorted(browser.glob("*.swift")),
                    *sorted((browser.parent / "Workspace").glob("*.swift")),
                    *(browser.parent / "UI" / name for name in ("Palette.swift", "Theme.swift", "Surfaces.swift",
                                                               "Motion.swift", "Icons.swift", "Support.swift",
                                                               "Typography.swift", "Appearance.swift")),
                    browser / "Tests/Fixture.swift", "-o", runner], check=True)
    subprocess.run(["codesign", "--force", "--sign", "-", "--identifier", "org.helix.fixture.web", runner], check=True)
    if "--mac" in sys.argv:
        app = Path(scratch) / "Form.app"
        executable = app / "Contents/MacOS/Form"
        executable.parent.mkdir(parents=True)
        bundle = "org.helix.fixture.form." + str(uuid.uuid4())
        (app / "Contents/Info.plist").write_bytes(plistlib.dumps({
            "CFBundleIdentifier": bundle, "CFBundleExecutable": "Form", "CFBundlePackageType": "APPL",
            "CFBundleName": "Helix Test Form", "CFBundleVersion": "1",
        }))
        subprocess.run(["xcrun", "swiftc", "-parse-as-library", browser / "Tests/Form.swift", "-o", executable], check=True)
        subprocess.run(["codesign", "--force", "--sign", "-", app], check=True)
        form = subprocess.Popen([executable, scratch])
        try:
            options = ["--capture-fixture"] if "--capture-fixture" in sys.argv else []
            result = subprocess.run([runner, "mac", bundle, scratch, str(form.pid), *options], timeout=15)
            if result.returncode != 77:
                result.check_returncode()
                if form.wait(timeout=5) != 0:
                    raise RuntimeError("Unexpected final state of the AX fixture")
                print("Verified live — app focus, Accessibility on the isolated form, window change, wheel target and handoff")
        finally:
            if form.poll() is None:
                form.terminate()
                form.wait(timeout=5)
        sys.exit(0)

    profile = str(uuid.uuid4())
    with ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as http, ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as other:
        for server, peer in ((http, other), (other, http)):
            server.other = "http://127.0.0.1:" + str(peer.server_port)
            threading.Thread(target=server.serve_forever, daemon=True).start()
        url = "http://127.0.0.1:" + str(http.server_port)

        def check(stage):
            subprocess.run([runner, stage, profile, url, browser / "Extension/page.js"], check=True, timeout=35)

        if "--window" in sys.argv:
            try:
                check("window")
            finally:
                http.shutdown()
                other.shutdown()
            sys.exit(0)
        try:
            check("login")
            check("restart")
        finally:
            http.shutdown()
            other.shutdown()
            check("cleanup")
