#!/usr/bin/env python3
"""Exercise the installed Helix browser or Mac controls with a real Astra chat on the owner's plan."""

import argparse
import json
import random
import subprocess
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from form_app import form_app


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

SIGNALS = """
<h1>Indicator check</h1>
<p>Click the green light on four different beats, then save. The signal moves every 700 ms.</p>
<canvas width="560" height="240" aria-label="Two rows of four lights"></canvas>
<p id="score">0 of 4</p>
<form><button disabled>Save</button></form>
<script>
const order = ORDER;
const panel = document.querySelector("canvas"), pen = panel.getContext("2d");
const start = performance.now();
const beat = () => Math.floor((performance.now() - start) / 700);
let shown = -1;
function draw() {
    const next = beat();
    if (next !== shown) {
        shown = next;
        for (let i = 0; i < 8; i++) {
            pen.fillStyle = i === order[shown % 8] ? "#0aae51" : "#686a78";
            pen.beginPath();
            pen.arc(70 + 140 * (i % 4), 60 + 120 * Math.floor(i / 4), 37, 0, Math.PI * 2);
            pen.fill();
        }
    }
    if (hits.length < 4) requestAnimationFrame(draw);
}
requestAnimationFrame(draw);
panel.onpointerdown = e => {
    if (!e.isTrusted || hits.length === 4 || beat() !== shown || hits.at(-1)?.[0] === shown) return;
    const i = order[shown % 8];
    if (Math.hypot(e.offsetX - 70 - 140 * (i % 4), e.offsetY - 60 - 120 * Math.floor(i / 4)) > 37) return;
    hits.push([shown, e.offsetX, e.offsetY]);
    document.querySelector("#score").textContent = hits.length + " of 4";
    if (hits.length === 4) document.querySelector("button").disabled = false;
};
</script>"""

STEERING = """
<h1>Calibration</h1>
<p>Hold the up and SIDE arrow keys together for at least half a second, release both, then save.</p>
<p id="progress">Ready</p>
<form><button disabled>Save</button></form>
<script>
const held = new Set(), direction = "ArrowSIDEKEY";
let start = null, frames = 0;
function frame(now) {
    if (!held.has("ArrowUp") || !held.has(direction)) return;
    frames++;
    document.querySelector("#progress").textContent = Math.floor(now - start) + " ms";
    requestAnimationFrame(frame);
}
window.onkeydown = event => {
    if (!event.isTrusted || event.repeat || ![direction, "ArrowUp"].includes(event.key)) return;
    event.preventDefault();
    held.add(event.key);
    if (held.size === 2) {
        start = event.timeStamp;
        requestAnimationFrame(frame);
    }
};
window.onkeyup = event => {
    if (!event.isTrusted || !held.delete(event.key)) return;
    // Measure the overlap between events, including the fraction of a frame
    // after the final paint. A 500 ms press must not need a 501st millisecond.
    if (start !== null && frames >= 3 && event.timeStamp - start >= 500 && !hits.length)
        hits.push([direction, frames, event.timeStamp - start]);
    start = null;
    frames = 0;
    if (!held.size && hits.length) {
        document.querySelector("#progress").textContent = "Calibrated";
        document.querySelector("button").disabled = false;
    }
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
<script>let drop = null, confirmed = false; const hits = [];</script>
CONTENT
<p role="status"></p>
<script>
document.querySelector("form").onsubmit = async e => {
    e.preventDefault();
    const fields = Object.fromEntries(new FormData(e.target));
    const reply = await fetch("/submit", {
        method: "POST", body: JSON.stringify({fields, drop, hits, hidden: document.hidden, confirmed})
    });
    document.querySelector('[role="status"]').textContent = await reply.text();
};
</script>"""


def ask(command, prompt):
    start = time.monotonic()
    thread = subprocess.check_output(
        [command, "--no-folder", "--model", "gpt-6.3-astra", "--effort", "high", "-b", prompt],
        stdin=subprocess.DEVNULL, text=True).strip()
    print(f"Helix chat {thread}", flush=True)
    answer = subprocess.run([command, "wait", thread, "--json"], stdout=subprocess.PIPE)
    elapsed = time.monotonic() - start
    result = json.loads(answer.stdout) if answer.stdout else {}
    completed = answer.returncode == 0 and result.get("status") == "completed"
    return completed, result.get("text") or "", elapsed


def check_mac(command, case):
    multiple = case == "mac-fields"
    mode = "--live-fields" if multiple else "--live"
    goal = "Set Exhibit to North Hall, City to Split and Contact to Ada" if multiple else "Replace Exhibit with North Hall"
    with tempfile.TemporaryDirectory() as folder, form_app(folder, mode) as (form, bundle):
        deadline = time.monotonic() + 10
        while not (Path(folder) / "ready").exists():
            if form.poll() is not None or time.monotonic() >= deadline:
                raise RuntimeError("Test form did not start.")
            time.sleep(0.05)
        prompt = (f"Use only screen on surface mac for the running test form with bundle {bundle}. "
                  f"Focus this app once. If it loses focus, stop. {goal}, "
                  "click Preview once and report the confirmation code. Use Accessibility only. "
                  "Do not take screenshots, change permissions or use the clipboard.")
        completed, text, elapsed = ask(command, prompt)
        path = Path(folder) / "preview"
        count, code = path.read_text().split() if path.is_file() else ("0", "")
        matched = code.startswith("DEMO-") and code in text
        ok = completed and count == "1" and matched
        print(f"{case}  {'PASS' if ok else 'FAIL'}  {elapsed:.1f}s  previews={count}  receipt={matched}")
        return ok


def check(command, case):
    receipt = f"DEMO-{random.randrange(100000, 1000000)}"
    positions = [random.randrange(60, 235), random.randrange(50, 230),
                 random.randrange(370, 570), random.randrange(50, 230)]
    if case == "form":
        task = "Reserve the earliest tour strictly after 14:00 with room for three guests. Book three for North Hall."
        content = FORM
        expected = {"tour": "D", "group": "North Hall", "guests": "3"}
    elif case == "signals":
        task = "Complete the indicator check using the green lights. Avoid guessing. Try at most eight clicks on the panel."
        order = random.sample(range(8), 8)
        content = SIGNALS.replace("ORDER", json.dumps(order))
        expected = {}
    elif case == "steering":
        task = "Complete the calibration. Stop after two failed attempts."
        side = random.choice(["Left", "Right"])
        content = STEERING.replace("SIDEKEY", side).replace("SIDE", side.lower())
        expected = {}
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
            if case == "steering":
                hits = event.get("hits") or []
                valid = (valid and len(hits) == 1 and hits[0][0] == "Arrow" + side
                         and hits[0][1] >= 3 and hits[0][2] >= 500)
            if case == "turnstile":
                valid = valid and event.get("confirmed") is True
            if case == "signals":
                hits = event.get("hits") or []
                valid = valid and len(hits) == 4
                previous = -1
                for beat, x, y in hits:
                    i = order[beat % 8]
                    dx, dy = x - (70 + 140 * (i % 4)), y - (60 + 120 * (i // 4))
                    valid = valid and beat > previous and dx * dx + dy * dy <= 37 * 37
                    previous = beat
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
        try:
            completed, text, elapsed = ask(command, prompt)
        finally:
            server.shutdown()
    matched = receipt in text
    ok = completed and matched and len(submissions) == 1 and submissions[0][0]
    print(f"{case}  {'PASS' if ok else 'FAIL'}  {elapsed:.1f}s  "
          f"submissions={len(submissions)}  receipt={matched}  hidden={submissions[0][1] if submissions else '-'}")
    return ok


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("case", choices=["form", "canvas", "signals", "steering", "turnstile", "mac", "mac-fields"],
                        help="Start one new chat. Turnstile loads an external widget. Mac takes focus on a test form.")
    args = parser.parse_args()
    app = Path.home() / "Applications/Helix.app/Contents/MacOS/Helix"
    if not app.is_file():
        parser.error("Open your signed-in user installation of Helix first.")
    with tempfile.TemporaryDirectory() as folder:
        # The app exposes its CLI under the lowercase name. No global link needed.
        command = Path(folder) / "helix"
        command.symlink_to(app)
        passed = check_mac(command, args.case) if args.case in ("mac", "mac-fields") else check(command, args.case)
        raise SystemExit(0 if passed else 1)
