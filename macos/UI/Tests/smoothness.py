#!/usr/bin/env python3
"""Watch the chat on screen while a scripted reply streams. See ../README.md#smoothness."""
import argparse
import json
from pathlib import Path
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "scripts"))
import load
from load import call, launch, wait_for

PART = """## Section {n}

The measured run {n} finished in **{n}42 ms** with `cache={n}`, slightly ahead of the [previous one](https://example.org/{n}). The reply continues with enough ordinary prose to wrap over several lines, so the paragraph grows while it is being read.

- First point with *emphasis* and a longer explanation that wraps onto a second line in a narrow window
- Second point
  1. Nested step one
  2. Nested step two

> A quotation that arrives in pieces and explains the result of section {n}.

| Metric | Before | After |
|:---|---:|---:|
| Median | {n}10 ms | {n}02 ms |
| Slowest | {n}91 ms | {n}40 ms |

```rust
fn section_{n}(values: &[u64]) -> u64 {{
    // Pick the middle value of a sorted copy.
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    sorted[sorted.len() / 2]
}}
```

$$\\int_0^{n} x^2 \\, dx = \\frac{{{n}^3}}{{3}}$$

"""
CHART = "```mermaid\ngraph TD\n  A[Start] --> B{Ready?}\n  B -->|yes| C[Run]\n  B -->|no| D[Wait]\n```\n\n"


def reply(parts):
    return "".join(PART.format(n=n) + (CHART if n % 4 == 2 else "") for n in range(1, parts + 1)) + "The end."


def scripted(*turns):
    return "fixture:" + json.dumps(turns)


def tool(name, **args):
    return {"name": name, "args": args}


def interface(home, steps, timeout=150):
    script = home / "smoke.json"
    script.write_text(json.dumps(steps + [{"cmd": "quit"}]))
    ui = launch(home, "Helix", HELIX_UI_SMOKE=str(script))
    try:
        status = ui.wait(timeout=timeout)
    finally:
        if ui.poll() is None:
            ui.terminate()
            ui.wait(timeout=10)
    report = json.loads((home / "smoke-results.json").read_bytes())
    if status:
        raise RuntimeError(f"UI stopped at command {len(report)}: {report[-1]}")
    return [row for row in report if "frame_ms" in row]


def chat(home, title, parts=0, turns=1):
    thread = call(home, "thread.create", title=title)["id"]
    for _ in range(turns if parts else 0):
        send(home, thread, scripted([reply(parts)]))
        settled(home, thread)
    return thread


def send(home, thread, text):
    return call(home, "send", thread=thread, text=text, mode="local")["run"]


def settled(home, thread):
    wait_for(lambda: call(home, "snapshot", thread=thread)["runs"][-1]["status"] == "completed", "No reply", 120)


FRONT = {"cmd": "front", "width": 1280, "height": 820}


def stream(home):
    """A long reply at the bottom of the chat."""
    thread = chat(home, "Stream")
    show = {"cmd": "show", "thread": thread}
    return interface(home, [show, FRONT, {"cmd": "compose", "text": scripted([reply(7)])},
                            {"cmd": "probe", "seconds": 40, "until_idle": True}])


def reading(home):
    """An earlier part stays still while a new reply streams below."""
    thread = chat(home, "Reading", 6)
    return interface(home, [{"cmd": "show", "thread": thread}, FRONT,
                            {"cmd": "compose", "text": scripted([reply(8)])},
                            {"cmd": "scrollTranscript", "distance": 900},
                            {"cmd": "probe", "seconds": 25, "until_idle": True, "still": True, "interval_ms": 400}])


def typing(home):
    """Keys during a stream in a chat with some history."""
    thread = chat(home, "Typing", 6, turns=2)
    return interface(home, [{"cmd": "show", "thread": thread}, FRONT,
                            {"cmd": "compose", "text": scripted([reply(10)])},
                            {"cmd": "probe", "seconds": 10, "type": "The next message, with ordinary words. "}])


def agents(home):
    """Keys while ten agents and their commands work."""
    (home / "config.json").write_text(json.dumps({"max_subagents": 10}))
    thread = chat(home, "Agents", 6)
    child = scripted([tool("workspace", op="bash", command="sleep 2")], [reply(3)])
    work = [tool("agent", task=child, budget=4) for _ in range(10)] + [tool("wait", **{"for": "child"})]
    return interface(home, [{"cmd": "show", "thread": thread}, FRONT,
                            {"cmd": "compose", "text": scripted(work, [reply(2)])},
                            {"cmd": "show", "page": "activity"},
                            {"cmd": "probe", "seconds": 10, "type": "The next message, with ordinary words. "}])


def switching(home):
    """Three long chats in turn while one of them streams."""
    threads = [chat(home, f"Chat {n}", 6) for n in range(3)]
    return interface(home, [{"cmd": "show", "thread": threads[0]}, FRONT,
                            {"cmd": "compose", "text": scripted([reply(12)])},
                            {"cmd": "probe", "seconds": 10, "interval_ms": 700, "threads": threads[1:] + threads[:1]}])


def opening(home):
    """Long chats in turn with nothing else going on."""
    threads = [chat(home, "Tall", 12), chat(home, "Many", 2, turns=14), chat(home, "Mixed", 6, turns=3)]
    return interface(home, [{"cmd": "show", "thread": threads[0]}, FRONT,
                            {"cmd": "probe", "seconds": 18, "interval_ms": 700, "threads": threads[1:] + threads[:1]}])


def returning(home):
    """Back to the middle of a tall answer from another chat. Both gaps should match."""
    thread, other = chat(home, "Tall", 6), chat(home, "Other", 2)
    # The first step only lets go of the end of the chat.
    away = [{"cmd": "scrollTranscript", "distance": distance} for distance in (1600, 1700)]
    look = {"cmd": "probe", "seconds": 1}
    return interface(home, [{"cmd": "show", "thread": thread}, FRONT, *away, look,
                            {"cmd": "show", "thread": other}, {"cmd": "show", "thread": thread}, look])


def scrolling(home):
    """Up through a long mixed chat and back, 60 points a frame."""
    thread = chat(home, "Scrolling", 6, turns=4)
    return interface(home, [{"cmd": "show", "thread": thread}, FRONT, {"cmd": "probe", "seconds": 2},
                            {"cmd": "probe", "seconds": 15, "interval_ms": 8, "scroll": 60}])


def waiting(home):
    """A timer counts down under a long history. Nothing else should redraw."""
    thread = chat(home, "Waiting", 8, turns=2)
    return interface(home, [{"cmd": "show", "thread": thread}, FRONT,
                            {"cmd": "compose", "text": scripted([tool("wait", seconds=3600, **{"for": "timer"})], ["Done."])},
                            {"cmd": "wait", "status": "waiting"},
                            {"cmd": "probe", "seconds": 10}])


SCENARIOS = {item.__name__: item for item in (stream, reading, typing, agents, switching, opening, returning, scrolling, waiting)}


def main():
    options = argparse.ArgumentParser(description=__doc__)
    options.add_argument("scenarios", nargs="*", metavar="scenario", help=", ".join(SCENARIOS))
    options.add_argument("--app", type=Path, action="append", help="Fixture bundles to alternate")
    options.add_argument("--runs", type=int, default=1)
    args = options.parse_args()
    apps = args.app or [load.BUNDLE]
    for name in args.scenarios or SCENARIOS:
        for run in range(args.runs):
            # A, B, then B, A. Neither version always runs on the warmer Mac.
            for app in apps if run % 2 == 0 else reversed(apps):
                load.BUNDLE = app.resolve()
                with tempfile.TemporaryDirectory(prefix="helix-smooth-", dir="/tmp") as directory:
                    home = Path(directory).resolve()
                    service = launch(home, "helix-service")
                    try:
                        wait_for(lambda: (home / "control.sock").exists(), "Service did not start")
                        if call(home, "snapshot").get("fixture") is not True:
                            raise RuntimeError("Missing isolated test provider.")
                        for row in SCENARIOS[name](home):
                            print(json.dumps(dict(scenario=name, run=run, app=str(app), **row)), flush=True)
                        call(home, "stop")
                        service.wait(timeout=15)
                    finally:
                        if service.poll() is None:
                            service.terminate()
                            service.wait(timeout=10)


if __name__ == "__main__":
    main()
