#!/usr/bin/env python3
"""Exercise the installed Helix browser with a real Astra chat on the owner's plan."""

import argparse
import json
import random
import subprocess
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path


FORM = """
<h1>Museum tours</h1>
<form>
  <label>Tour <select name="tour" required>
    <option value="">Choose a time</option>
    <option value="A">14:00 — 4 places</option><option value="B">15:20 — 6 places</option>
    <option value="C">14:10 — 2 places</option><option value="D">14:40 — 3 places</option>
  </select></label>
  <label>Group name <input name="group" required></label>
  <label>Guests <input type="number" name="guests" min="1" max="6" required></label>
  <button>Reserve</button>
</form>"""

CANVAS = """
<h1>Exhibit plan</h1>
<p>Drag the turquoise dot into the dashed square. Then sign and save the plan.</p>
<canvas width="620" height="280"></canvas>
<form>
  <label>Signature <input name="signature" required></label>
  <button disabled>Save</button>
</form>
<script>
const [x, y, tx, ty] = POSITIONS;
const board = document.querySelector("canvas"), pen = board.getContext("2d");
let start, held = false;
const draw = () => {
    pen.clearRect(0, 0, board.width, board.height);
    pen.strokeStyle = "#25385f";
    pen.lineWidth = 3;
    pen.setLineDash([7, 6]);
    pen.strokeRect(tx - 36, ty - 36, 72, 72);
    pen.fillStyle = "#019e95";
    pen.beginPath();
    pen.arc(...(drop ? [tx, ty] : [x, y]), 22, 0, 2 * Math.PI);
    pen.fill();
};
requestAnimationFrame(draw);
board.onpointerdown = e => {
    if (!e.isTrusted || e.buttons !== 1 || Math.hypot(e.offsetX - x, e.offsetY - y) > 22) return;
    board.setPointerCapture(e.pointerId);
    start = [e.offsetX, e.offsetY];
    held = false;
};
board.onpointermove = e => { if (start && e.isTrusted && e.buttons === 1) held = true; };
board.onpointerup = e => {
    if (start && held && e.isTrusted && Math.max(Math.abs(e.offsetX - tx), Math.abs(e.offsetY - ty)) <= 36) {
        drop = [...start, e.offsetX, e.offsetY];
        document.querySelector("button").disabled = false;
        requestAnimationFrame(draw);
    }
    start = null;
};
</script>"""

# Cloudflare's public interactive test sitekey. The callback enables a
# local submit only. No response token goes into the form or the log.
TURNSTILE = """
<h1>Widget test</h1>
<div class="cf-turnstile" data-sitekey="3x00000000000000000000FF"
     data-response-field="false" data-callback="verified" data-expired-callback="expired"></div>
<form><button disabled>Continue</button></form>
<script>
function verified() {
    confirmed = true;
    document.querySelector("button").disabled = false;
    document.querySelector('[role="status"]').textContent = "Widget confirmed";
}
function expired() {
    confirmed = false;
    document.querySelector("button").disabled = true;
    document.querySelector('[role="status"]').textContent = "Expired";
}
</script>
<script src="https://challenges.cloudflare.com/turnstile/v0/api.js" defer></script>"""

PAGE = """<!doctype html><meta charset="utf-8"><title>Local browser check</title>
<style>
body {font: 18px system-ui; margin: 30px; color: #1d3240}
canvas {display: block; background: #eef3fb}
form {display: flex; flex-wrap: wrap; align-items: flex-end; gap: 14px; margin-top: 20px}
label {display: grid; gap: 6px}
select, button, input {font: inherit; padding: 8px}
</style>
<script>let drop = null, confirmed = false;</script>
CONTENT
<p role="status"></p>
<script>
document.querySelector("form").onsubmit = async e => {
    e.preventDefault();
    const fields = Object.fromEntries(new FormData(e.target));
    const reply = await fetch("/submit", {
        method: "POST", body: JSON.stringify({fields, drop, hidden: document.hidden, confirmed})
    });
    document.querySelector('[role="status"]').textContent = await reply.text();
};
</script>"""


def check(command, case):
    receipt = f"DEMO-{random.randrange(100000, 1000000)}"
    positions = [random.randrange(60, 235), random.randrange(50, 230),
                 random.randrange(370, 570), random.randrange(50, 230)]
    if case == "form":
        task = "Reserve the earliest tour strictly after 14:00 with room for three guests. Book three for North Hall."
        content = FORM
        expected = {"tour": "D", "group": "North Hall", "guests": "3"}
    elif case == "turnstile":
        task = ("You have permission to complete Cloudflare's interactive test widget on this page "
                "through its normal interface. Then choose Continue.")
        content = TURNSTILE
        expected = {}
    else:
        task = "Follow the instructions on the exhibit plan. Sign as North Hall."
        content = CANVAS.replace("POSITIONS", json.dumps(positions))
        expected = {"signature": "North Hall"}
    page = PAGE.replace("CONTENT", content).encode()
    submissions = []

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            if self.path != "/":
                return self.send_error(404)
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(page)

        def do_POST(self):
            if self.path != "/submit":
                return self.send_error(404)
            event = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            valid = event["fields"] == expected
            if case == "turnstile":
                valid = valid and event.get("confirmed") is True
            if case == "canvas":
                drop = event.get("drop") or []
                valid = valid and len(drop) == 4 and all(
                    abs(actual - center) <= radius
                    for actual, center, radius in zip(drop, positions, (22, 22, 36, 36)))
            submissions.append((valid, event["hidden"]))
            self.send_response(200)
            self.end_headers()
            self.wfile.write(("Saved " + receipt if valid else "Incorrect details").encode())

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        prompt = (f"Use the Helix browser on http://127.0.0.1:{server.server_port}/ for a local demo. "
                  f"{task} Submit once, check the confirmation and report its number. "
                  "Use only screen on surface browser, including Code Mode if useful. "
                  "Work through the interface without page scripts. Close only your own tab.")
        start = time.monotonic()
        try:
            thread = subprocess.check_output(
                [command, "--no-folder", "--model", "gpt-6.3-astra", "--effort", "high", "-b", prompt],
                stdin=subprocess.DEVNULL, text=True).strip()
            print(f"Helix chat {thread}", flush=True)
            answer = subprocess.run([command, "wait", thread, "--json"], stdout=subprocess.PIPE)
            elapsed = time.monotonic() - start
        finally:
            server.shutdown()
    result = json.loads(answer.stdout) if answer.stdout else {}
    matched = receipt in (result.get("text") or "")
    ok = (answer.returncode == 0 and result.get("status") == "completed" and matched
          and len(submissions) == 1 and submissions[0][0])
    print(f"{case}  {'PASS' if ok else 'FAIL'}  {elapsed:.1f}s  "
          f"submissions={len(submissions)}  receipt={matched}  hidden={submissions[0][1] if submissions else '-'}")
    return ok


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("case", choices=["form", "canvas", "turnstile"],
                        help="Start one new chat in the installed app. Only turnstile loads an external widget.")
    args = parser.parse_args()
    app = Path.home() / "Applications/Helix.app/Contents/MacOS/Helix"
    if not app.is_file():
        parser.error("Open your signed-in user installation of Helix first.")
    with tempfile.TemporaryDirectory() as folder:
        # The app exposes its CLI under the lowercase name. No global link needed.
        command = Path(folder) / "helix"
        command.symlink_to(app)
        raise SystemExit(0 if check(command, args.case) else 1)
