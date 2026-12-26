#!/usr/bin/env python3
"""Repeat the same work in one fixture window and look for growth. See docs/load.md."""
import argparse
import ctypes as c
import json
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time

import load
from load import LIBC, LIBPROC, MIB, call, launch, usage, wait_for

ROOT = Path(__file__).resolve().parents[1]
DOCUMENTS = ("notes.md", "main.py", "page.html", "agreement.pdf", "budget.xlsx", "report.docx")
THEMES = ("instrument", "gouache", "cyberpunk", "blueprint", "zine", "ledger")
PARAGRAPH = "A paragraph with **bold** text, `code` and a [link](https://example.org/) that wraps over a few lines in the chat. "


def do(cmd, **args):
    return dict(cmd=cmd, **args)


def scripted(text):
    return "fixture:" + json.dumps([[text]])


class Work:
    """Each method returns the steps of one cycle for one part of the window."""

    def __init__(self, home, files, themes):
        self.home, self.files, self.theme_ids = home, files, themes
        self.project = call(home, "project.create", name="Soak")
        self.long, self.short = self.chat("Long", 40), self.chat("Short", 1)
        self.streamed = None

    def chat(self, title, parts=0):
        thread = call(self.home, "thread.create", title=title, project=self.project["id"])["id"]
        if parts:
            text = "\n\n".join(f"## Part {n}\n\n{PARAGRAPH * 4}\n\n- one\n- two\n\n```python\nprint({n})\n```" for n in range(parts))
            self.finish(thread, call(self.home, "send", thread=thread, text=scripted(text), mode="local")["run"])
        return thread

    def finish(self, thread, run):
        wait_for(lambda: next(r["status"] for r in call(self.home, "snapshot", thread=thread)["runs"]
                              if r["id"] == run) == "completed", "The answer did not finish", 120)

    def chats(self, n):
        return [do("show", thread=self.long), do("scrollTranscript", distance=700), do("show", thread=self.short)]

    def stream(self, n):
        self.streamed = self.chat("Streamed")
        return [do("show", thread=self.streamed), do("compose", text=scripted(PARAGRAPH * 3)),
                do("wait", status="completed", timeout=60), do("show", thread=self.short)]

    def documents(self, n):
        # Two files a cycle, so every kind comes up once in three cycles.
        pair = [DOCUMENTS[(n * 2 + i) % len(DOCUMENTS)] for i in range(2)]
        return [do("document", path=str(self.files / name)) for name in pair] + [do("closePanels", tabs=True)]

    def solid(self, n):
        return [do("document", path=str(self.files / "gearbox.hcad")),
                do("resize", width=1120 if n % 2 else 1280, height=820), do("closePanels", tabs=True)]

    def browser(self, n):
        return [do("toggleBrowser"), do("closePanels", tabs=True)]

    def panels(self, n):
        return [step for page in ("activity", "changes", "memory") for step in (do("show", page=page), do("closePanels"))]

    def settings(self, n):
        panes = ("appearance", "instructions", "prompts", "background")
        return [do("show", page="settings", pane=panes[n % len(panes)]), do("show", thread=self.short)]

    def quick(self, n):
        return [do("quickOpen"), do("quickOpen")]

    def entry(self, n):
        return [do("quickEntry", text=f"Заметки · Draft {n}"), do("quickEntry", close=True)]

    def themes(self, n):
        return [do("style", id=self.theme_ids[n % len(self.theme_ids)])]

    def resize(self, n):
        return [do("resize", width=700, height=560), do("resize", width=1280, height=820)]

    def after(self):
        if self.streamed:
            call(self.home, "thread.delete", thread=self.streamed)
            self.streamed = None


PARTS = [name for name in vars(Work) if name in
         ("chats", "stream", "documents", "solid", "browser", "panels", "settings", "quick", "entry", "themes", "resize")]


def pdf(path):
    objects = [b"<</Type/Catalog/Pages 2 0 R>>", b"<</Type/Pages/Kids[3 0 R]/Count 1>>",
               b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 420 594]/Contents 4 0 R/Resources<</Font<</F 5 0 R>>>>>>",
               b"<</Length 47>>stream\nBT /F 20 Tf 50 500 Td (Signed agreement) Tj ET \nendstream",
               b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>"]
    out, offsets = b"%PDF-1.4\n", []
    for number, body in enumerate(objects, 1):
        offsets.append(len(out))
        out += b"%d 0 obj%s endobj\n" % (number, body)
    table = b"".join(b"%010d 00000 n \n" % offset for offset in offsets)
    path.write_bytes(out + b"xref\n0 6\n0000000000 65535 f \n" + table +
                     b"trailer<</Size 6/Root 1 0 R>>\nstartxref\n%d\n%%%%EOF" % len(out))


def samples(files):
    subprocess.run(["cargo", "run", "-q", "-p", "helix-documents", "--example", "samples", "--", files], cwd=ROOT, check=True)
    (files / "notes.md").write_text("# Notes\n\n" + (PARAGRAPH + "\n\n") * 40)
    (files / "main.py").write_text("".join(f"def f{n}(x):\n    return x + {n}\n\n\n" for n in range(200)))
    (files / "page.html").write_text("<h1>Page</h1>" + "<p>Some text on a page.</p>" * 100)
    pdf(files / "agreement.pdf")


def processes():
    pids = (c.c_int * 16384)()
    path = c.create_string_buffer(4096)
    for pid in pids[:LIBPROC.proc_listallpids(pids, c.sizeof(pids))]:
        if LIBPROC.proc_pidpath(pid, path, len(path)) > 0:
            yield pid, path.value.decode(errors="replace")


def counters(pid):
    used = usage(pid)
    if used is None:
        return None
    descriptors = (c.c_byte * 65536)()
    count = LIBPROC.proc_pidinfo(pid, 1, c.c_uint64(0), descriptors, len(descriptors)) // 8
    task = (c.c_int * 24)()
    LIBPROC.proc_pidinfo(pid, 4, c.c_uint64(0), task, c.sizeof(task))
    return dict(resident=used[8], footprint=used[9], descriptors=count, threads=task[21])


def heap(pid):
    """Count and bytes of live objects per class. The process pauses for about a second."""
    text = subprocess.run(["heap", "-q", str(pid)], stdout=subprocess.PIPE, text=True, check=True).stdout
    return {m[3].strip(): (int(m[1]), int(m[2]))
            for m in re.finditer(r"^ *(\d+) +(\d+) +[\d.]+ +(.+?)(?: {2,}.*)?$", text, re.M)}


def webkit(ui, before=()):
    """WebKit's helpers belong to launchd. The interface or whatever started it answers for them."""
    responsible = LIBC.responsibility_get_pid_responsible_for_pid
    owners = {ui, responsible(ui)}
    return [pid for pid, name in processes()
            if "/com.apple.WebKit." in name and pid not in before and responsible(pid) in owners]


def graphics(pid):
    """Graphics allocations charged to this process by macOS, in bytes."""
    with tempfile.TemporaryDirectory(prefix="helix-footprint-") as directory:
        path = Path(directory) / "sample.json"
        subprocess.run(["/usr/bin/footprint", "-p", str(pid), "-f", "bytes", "--swapped", "-j", path],
                       check=True, stdout=subprocess.DEVNULL)
        report = json.loads(path.read_bytes())
    categories = next(row["categories"] for row in report["processes"] if row["pid"] == pid)
    return {name: value["dirty"] + value.get("swapped", 0) for name, value in categories.items()
            if name.startswith(("IOAccelerator", "IOSurface", "IOKit", "Metal", "GPU"))}


def sample(ui, service, before, options):
    helpers = [row for pid in webkit(ui, before) if (row := counters(pid))]
    row = dict(interface=counters(ui), service=counters(service),
               webkit=dict(processes=len(helpers), resident=sum(h["resident"] for h in helpers),
                           footprint=sum(h["footprint"] for h in helpers)))
    if options.graphics:
        row["graphics"] = graphics(ui)
    if options.classes:
        row["heap"] = heap(ui)
        row["live"] = sum(size for _, size in row["heap"].values())
    return row


def run(home, files, options, rows):
    before = {pid for pid, name in processes() if "/com.apple.WebKit." in name}
    service = launch(home, "helix-service")
    ui = None
    try:
        wait_for(lambda: (home / "control.sock").exists(), "Service did not start")
        if call(home, "snapshot").get("fixture") is not True:
            raise RuntimeError("Missing isolated test provider.")
        work = Work(home, files, options.themes)
        script = home / "smoke.json"
        initial = [do("show", thread=work.short), do("capture", name="start", width=1280, height=820, sidebar=True),
                   do("quickOpen"), do("quickOpen")]
        if "solid" in options.only:
            # A tab can report ready before Metal and the geometry are built.
            initial.append(do("document", path=str(files / "gearbox.hcad")))
        script.write_text(json.dumps(initial + [do("next", cycle=0)]))
        ui = launch(home, "Helix", HELIX_UI_SMOKE=str(script))
        results = home / "smoke-results.json"

        def reached(n):
            if ui.poll() is not None:
                raise RuntimeError(f"The interface stopped in cycle {n}: {results.read_text()[-500:] if results.exists() else 'no report'}")
            return results.exists() and json.loads(results.read_bytes()) == [{"next": n}]

        def give(steps):
            part = home / "smoke-part.json"
            part.write_text(json.dumps(steps))
            part.rename(home / "smoke-next.json")

        wait_for(lambda: reached(0), "The interface did not start")
        if "solid" in options.only:
            wait_for(lambda: any((home / "documents").glob("*/solid/*")), "The 3D viewer did not request a mesh", 60)
            give([do("closePanels", tabs=True), do("next", cycle=-1)])
            wait_for(lambda: reached(-1), "The 3D tab did not close")
        start = time.monotonic()
        children = set()
        for n in range(1, options.cycles + 1):
            give([step for part in options.only for step in getattr(work, part)(n)] + [do("next", cycle=n)])
            wait_for(lambda: reached(n), f"Cycle {n} did not end", 180)
            work.after()
            children.update((pid, u[10]) for root in (service.pid, ui.pid) for pid in load.children(root)
                            if (u := usage(pid)) is not None)
            if n % options.every == 0 or n == options.cycles:
                time.sleep(options.rest)
                rows.append(dict(cycle=n, seconds=round(time.monotonic() - start),
                                 **sample(ui.pid, service.pid, before, options)))
                show(rows[-1])
                if options.out:
                    options.out.write_text(json.dumps(rows))
        if options.hold:
            print(f"Holding the interface, process {ui.pid}. Press Return to end.", flush=True)
            sys.stdin.readline()
        helpers = set(webkit(ui.pid, before))
        give([do("quit")])
        if ui.wait(timeout=30):
            raise RuntimeError(f"The interface ended with status {ui.returncode}")
        wait_for(lambda: not helpers & {pid for pid, name in processes() if "/com.apple.WebKit." in name},
                 "WebKit processes outlived the interface")
        call(home, "stop")
        if service.wait(timeout=15):
            raise RuntimeError(f"The service ended with status {service.returncode}")
        wait_for(lambda: not any((u := usage(pid)) is not None and u[10] == born for pid, born in children),
                 "A child process outlived the fixture")
        print("Fixture, observed child processes and WebKit helpers exited.", flush=True)
    finally:
        for process in (ui, service):
            if process and process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()


def show(row):
    ui, service, web = row["interface"], row["service"], row["webkit"]
    if "graphics" in row:
        print("  " + ", ".join(f"{key} {value / MIB:.2f} MiB" for key, value in row["graphics"].items())
              if row["graphics"] else "  No graphics categories reported.")
    print(f"{row['cycle']:5}  interface {ui['footprint'] / MIB:6.1f} MiB ({ui['resident'] / MIB:.0f} resident) "
          f"{ui['descriptors']} fds {ui['threads']} threads  service {service['footprint'] / MIB:5.1f} MiB "
          f"{service['descriptors']} fds {service['threads']} threads  "
          f"WebKit {web['footprint'] / MIB:6.1f} MiB in {web['processes']}  "
          + (f"live objects {row['live'] / MIB:.2f} MiB  " if "live" in row else "") + f"{row['seconds']} s", flush=True)


def slope(points):
    """Least squares, so one odd sample does not decide the result."""
    count = len(points)
    x, y = (sum(axis) / count for axis in zip(*points))
    spread = sum((a - x) ** 2 for a, _ in points)
    return sum((a - x) * (b - y) for a, b in points) / spread if spread else 0


def report(rows):
    half = rows[len(rows) // 2:] if len(rows) > 5 else rows[1:]
    if len(half) < 2:
        return
    print(f"Growth per cycle over cycles {half[0]['cycle']} to {half[-1]['cycle']}:")
    for name in ("interface", "service", "webkit"):
        rate = {key: slope([(row["cycle"], row[name][key]) for row in half]) for key in half[0][name]}
        print(f"  {name:9} footprint {rate['footprint'] / 1024:+.1f} KiB, resident {rate['resident'] / 1024:+.1f} KiB, "
              + ", ".join(f"{key} {value:+.3f}" for key, value in rate.items() if key not in ("footprint", "resident")))
    if "graphics" in half[0]:
        for key in sorted(set().union(*(row["graphics"] for row in half))):
            rate = slope([(row["cycle"], row["graphics"].get(key, 0)) for row in half])
            print(f"  {key} {rate / 1024:+.2f} KiB")
    if "heap" not in half[0]:
        return
    print(f"  live objects {slope([(row['cycle'], row['live']) for row in half]) / 1024:+.2f} KiB")
    names = set.intersection(*(set(row["heap"]) for row in half))
    grown = []
    for name in names:
        counts = [row["heap"][name][0] for row in half]
        # Only what rises from sample to sample. A cache goes up and down.
        if counts[-1] - counts[0] >= len(half) - 1 and all(b >= a for a, b in zip(counts, counts[1:])):
            grown.append((slope(list(zip((row["cycle"] for row in half), counts))), name, counts[-1]))
    print("Objects that only rise, per cycle and in all:")
    for rate, name, count in sorted(grown, reverse=True)[:40]:
        print(f"  {rate:8.2f} {count:8}  {name[:100]}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cycles", type=int, default=8)
    parser.add_argument("--every", type=int, default=2, help="cycles between samples")
    parser.add_argument("--only", nargs="+", choices=PARTS, default=PARTS, help="parts of the window to exercise")
    parser.add_argument("--themes", nargs="+", default=THEMES, help="built-in theme IDs to rotate")
    parser.add_argument("--graphics", action="store_true", help="sample graphics memory with macOS footprint")
    parser.add_argument("--classes", action="store_true", help="also count live objects per class")
    parser.add_argument("--rest", type=float, default=1, help="seconds of quiet before a sample")
    parser.add_argument("--out", type=Path, help="write every sample as JSON")
    parser.add_argument("--app", type=Path, help="fixture bundle to use")
    parser.add_argument("--hold", action="store_true", help="keep the interface running at the end for leaks or vmmap")
    options = parser.parse_args()
    for number in (signal.SIGTERM, signal.SIGHUP):
        signal.signal(number, lambda number, frame: sys.exit(128 + number))
    if options.app:
        load.BUNDLE = options.app.resolve()
    with tempfile.TemporaryDirectory(prefix="helix-soak-", dir="/tmp") as directory:
        home = Path(directory).resolve() / "home"
        files = home.parent / "files"
        home.mkdir(mode=0o700)
        if "documents" in options.only:
            samples(files)
        if "solid" in options.only:
            files.mkdir(exist_ok=True)
            shutil.copyfile(ROOT / "crates/cad/examples/models/gearbox.hcad", files / "gearbox.hcad")
        rows = []
        try:
            run(home, files, options, rows)
        finally:
            report(rows)


if __name__ == "__main__":
    main()
