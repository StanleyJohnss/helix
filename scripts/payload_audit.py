#!/usr/bin/env python3
"""Split the exact ChatGPT request bodies of isolated fixture chats and compare
consecutive ones byte by byte. Makes no provider calls. See docs/token-audit.md.

Every number printed here is a local proxy (JSON bytes). Provider tokens and
cache hits can only come from the usage fields of a real response.
Unexpected prefix breaks, duplicates, settings changes, size overruns and
usage accounting errors fail the audit by default."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing, contextmanager
import hashlib
import json
from pathlib import Path
import plistlib
import sqlite3
import struct
import sys
import tempfile
import time
import zipfile
import zlib

from load import BUNDLE, call, launch, wait_for

TERMINAL = {"completed", "failed", "cancelled"}


def tool(name, **args):
    return {"name": name, "args": args}


def bash(command, **args):
    return tool("workspace", op="bash", command=command, **args)


def compact(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"), sort_keys=True).encode()


# ---- Bodies ----------------------------------------------------------------

def component(item):
    """Name the source of one input item."""
    kind = item.get("type", "message")
    if kind in ("function_call", "function_call_output"):
        return "tool calls" if kind == "function_call" else "tool results"
    if kind != "message":
        return kind
    text = json.dumps(item.get("content"), ensure_ascii=False)
    if "# AGENTS.md instructions" in text[:80] or "Project folders. Pass" in text[:80]:
        return "AGENTS.md and folders"
    if "[Helix Runtime]" in text[:40]:
        return "runtime notes"
    if "[Helix Working memory]" in text[:60]:
        return "working memory"
    if "[Helix historical command" in text[:60]:
        return "automatic recall"
    if "[Helix" in text[:40]:
        return "events and assignments"
    return "answers" if item.get("role") == "assistant" else "user messages"


def split(body):
    """Bytes per component. The rows add up to the whole body."""
    sizes = {}

    def add(name, size):
        sizes[name] = sizes.get(name, 0) + size

    add("instructions", len(compact(body.get("instructions", ""))))
    for entry in body.get("tools", []):
        for one in entry.get("tools", []) if entry["type"] == "namespace" else [entry]:
            add("tool definitions", len(compact(one)))
    for item in body["input"]:
        size = len(compact(item))
        if isinstance(item.get("content"), list):
            for part in item["content"]:
                if part.get("type") in ("input_image", "input_audio", "input_video_reference", "input_video"):
                    add("media", len(compact(part)))
                    size -= len(compact(part))
                elif part.get("text", "").startswith("Attachment "):
                    add("attachments", len(compact(part)))
                    size -= len(compact(part))
                elif part.get("text", "").startswith("[Selected context"):
                    add("selected context", len(compact(part)))
                    size -= len(compact(part))
        if isinstance(item.get("output"), list):
            for part in item["output"]:
                if part.get("type") == "input_image":
                    add("media", len(compact(part)))
                    size -= len(compact(part))
        add(component(item), size)
    add("envelope", len(compact(body)) - sum(sizes.values()))
    return sizes


def rendered(body):
    """Keep the historical tools, instructions, input proxy for comparison.

    This is neither wire order nor a measurement of eligible cached bytes.
    Newer models can render top-level instructions after input."""
    rows = [(f"tools[{i}]", compact(t)) for i, t in enumerate(body.get("tools", []))]
    rows.append(("instructions", compact(body.get("instructions", ""))))
    return rows + [(f"input[{i}]", compact(item)) for i, item in enumerate(body["input"])]


def settings(body, group):
    """Everything outside the prompt: model, effort, tier and so on."""
    ignored = {"tools", "instructions", "input"}
    # Siblings have distinct histories. Within a history, changing its
    # cache key is still a settings change.
    if group == "siblings":
        ignored.add("prompt_cache_key")
    return {k: v for k, v in body.items() if k not in ignored}


def first_difference(a, b):
    if a == b:
        return None
    size = min(len(a), len(b))
    low, high = 0, size
    while low < high:
        middle = (low + high + 1) // 2
        if a[:middle] == b[:middle]:
            low = middle
        else:
            high = middle - 1
    return low


def compare(old, new):
    """How much of the previous prompt survives as a prefix of the next one."""
    before, after = rendered(old), rendered(new)
    common = 0
    for i, (label, text) in enumerate(before):
        if i >= len(after):
            return dict(common=common, previous=sum(len(t) for _, t in before), at=f"end of {label}",
                        was=text[:90].decode(errors="replace"), now="")
        if after[i][1] == text:
            common += len(text)
            continue
        offset = first_difference(text, after[i][1])
        start = max(0, offset - 24)
        return dict(common=common + offset, previous=sum(len(t) for _, t in before),
                    at=f"{label} byte {offset}", was=text[start:offset + 60].decode(errors="replace"),
                    now=after[i][1][start:offset + 60].decode(errors="replace"))
    return dict(common=common, previous=common, at=None)


BLOCK = 160


def leaves(value, path=""):
    if isinstance(value, dict):
        for key, child in value.items():
            yield from leaves(child, f"{path}.{key}")
    elif isinstance(value, list):
        for i, child in enumerate(value):
            yield from leaves(child, f"{path}[{i}]")
    elif isinstance(value, str) and len(value) >= BLOCK:
        yield path, value


def objects(value, path=""):
    """Every large JSON object or list, including those inside strings, as
    compact JSON. Two formats of the same data give the same text."""
    if isinstance(value, str) and len(value) >= BLOCK and value.lstrip()[:1] in ("{", "["):
        try:
            value = json.loads(value)
        except ValueError:
            return
        path += "(json)"
    if isinstance(value, dict):
        children = [(f"{path}.{key}", child) for key, child in value.items()]
    elif isinstance(value, list):
        children = [(f"{path}[{i}]", child) for i, child in enumerate(value)]
    else:
        return
    if path.endswith("(json)") or path.endswith(".structuredContent"):
        yield path, compact(value)
    for where, child in children:
        yield from objects(child, where)


def repeated(body):
    """Text of at least 160 characters that occurs more than once in the input.

    Tool results are JSON inside a string, so escapes are undone first. JSON
    data is also compared as data, which finds a reformatted copy inside one
    result. Other repeats within a single text are its own content."""
    seen, found, total = {}, {}, 0
    whole = {}
    for path, text in objects(body["input"], "input"):
        if len(text) >= BLOCK and text in whole:
            total += len(text)
            found[(whole[text], path)] = len(text)
        whole.setdefault(text, path)
    for path, text in leaves(body["input"], "input"):
        if text.startswith("data:") or path.endswith("image_url"):
            digest = hashlib.sha256(text.encode()).hexdigest()
            if digest in seen:
                total += len(text)
                found[(seen[digest], path)] = found.get((seen[digest], path), 0) + len(text)
            seen.setdefault(digest, path)
            continue
        if path.endswith("encrypted_content"):
            continue
        plain = text.replace("\\n", "\n").replace('\\"', '"')
        position = 0
        while position + BLOCK <= len(plain):
            source = seen.get(plain[position:position + BLOCK])
            if source:
                total += BLOCK
                found[(source, path)] = found.get((source, path), 0) + BLOCK
                position += BLOCK
            else:
                position += 1
        for start in range(0, len(plain) - BLOCK + 1, 8):
            # Aligned to 8 so memory stays small. The scan above moves by one.
            seen.setdefault(plain[start:start + BLOCK], path)
    return total, found


# ---- Service ---------------------------------------------------------------

class Chats:
    def __init__(self, home, dump):
        self.home, self.dump, self.process = home, dump, None

    def start(self):
        self.process = launch(self.home, "helix-service", HELIX_PAYLOAD_DUMP=str(self.dump))

        def ready():
            if self.process.poll() is not None:
                raise RuntimeError("Service exited before startup")
            try:
                return self("snapshot", draft=True, windowed=True).get("fixture") is True
            except (FileNotFoundError, ConnectionRefusedError):
                return False
        wait_for(ready, "Fixture service unavailable")

    def stop(self):
        self("stop")
        if self.process.wait(timeout=15) != 0:
            raise RuntimeError("Service did not exit normally")

    def restart(self):
        self.stop()
        self.start()

    def __call__(self, command, **args):
        return call(self.home, command, **args)

    def project(self, name):
        project = self("project.create", name=name)
        return project["id"], Path(project["path"])

    def thread(self, project):
        return self("thread.create", project=project)["id"]

    def send(self, thread, *turns, note="", **args):
        # The script is part of the user's message. `note` never affects it.
        text = "fixture:" + json.dumps(list(turns))
        return self("send", thread=thread, text=text, **args)["run"]

    def status(self, thread, run):
        runs = self("snapshot", thread=thread)["runs"]
        return next(r for r in runs if r["id"] == run)

    def until(self, thread, run, wanted="completed", timeout=60):
        def reached():
            state = self.status(thread, run)
            if state["status"] in TERMINAL and state["status"] != wanted:
                raise RuntimeError(f"{thread}: run ended as {state['status']}: {state.get('error')}")
            if state["status"] == "paused" and wanted != "paused":
                raise RuntimeError("Helix paused the scripted run")
            return state["status"] == wanted
        wait_for(reached, f"Run did not reach {wanted}", timeout)
        return self.status(thread, run)

    def ask(self, thread, *turns, **args):
        run = self.send(thread, *turns, **args)
        self.until(thread, run)
        return run

    def query(self, sql, *args):
        with closing(sqlite3.connect(self.home / "history.sqlite3")) as db:
            return db.execute(sql, args).fetchall()

    def bodies(self):
        out = []
        for meta in sorted(self.dump.glob("*.json")):
            entry = json.loads(meta.read_text())
            raw = meta.with_suffix(".body").read_bytes()
            entry.update(raw=raw, body=json.loads(raw))
            out.append(entry)
        return out


@contextmanager
def isolated():
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="ha-") as path:
        home = Path(path).resolve() / "home"
        dump = Path(path).resolve() / "dump"
        home.mkdir(mode=0o700)
        dump.mkdir()
        chats = Chats(home, dump)
        chats.start()
        try:
            yield chats
            chats.stop()
        finally:
            if chats.process.poll() is None:
                chats.process.terminate()
                chats.process.wait(timeout=10)


# ---- Scenarios -------------------------------------------------------------
# Each returns the runs whose main requests form one chat, in order.

def png(width, height, seed=1):
    state, rows = seed, bytearray()
    for _ in range(height):
        rows.append(0)
        for _ in range(width * 3):
            state = (state * 1103515245 + 12345) & 0x7FFFFFFF
            rows.append(state >> 16 & 255)

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(bytes(rows), 1)) + chunk(b"IEND", b""))


def docx(path, paragraphs):
    body = "".join(f"<w:p><w:r><w:t>{p}</w:t></w:r></w:p>" for p in paragraphs)
    space = "http://schemas.openxmlformats.org"
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", f'<?xml version="1.0"?><Types xmlns="{space}/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>')
        z.writestr("_rels/.rels", f'<?xml version="1.0"?><Relationships xmlns="{space}/package/2006/relationships"><Relationship Id="r1" Type="{space}/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>')
        z.writestr("word/document.xml", f'<?xml version="1.0"?><w:document xmlns:w="{space}/wordprocessingml/2006/main"><w:body>{body}</w:body></w:document>')


def measurements(folder, name="measurements.log"):
    rows = []
    for i in range(500):
        step, ms = {0: ("coldStartup", 5701), 248: ("settleQueue", 8462),
                    499: ("finalFlush", 3279)}.get(i, ("settleQueueLegacy", (i * 113 + 71) % 1000))
        rows.append(f"sample={i:04} step={step} latency_ms={ms} status=ok")
    (folder / name).write_text("\n".join(rows) + "\n")


def short_chat(chats):
    project, _ = chats.project("Short")
    thread = chats.thread(project)
    return [chats.ask(thread, ["Hello."]), chats.ask(thread, ["Still here."])]


def code_dialogue(chats):
    project, folder = chats.project("Code")
    (folder / "AGENTS.md").write_text("Run the tests after each change.\n")
    source = "".join(f"def step_{i}(value):\n    return value * {i} + {i * 7 % 13}\n\n" for i in range(120))
    (folder / "steps.py").write_text(source)
    thread = chats.thread(project)
    runs = []
    for i in range(8):
        line = 3 * i + 2
        before = f"    return value * {i} + {i * 7 % 13}"
        after = f"    return value * {i} + {i * 7 % 13 + 1}"
        patch = f"--- a/steps.py\n+++ b/steps.py\n@@ -{line} +{line} @@\n-{before}\n+{after}\n"
        runs.append(chats.ask(thread, [bash(f"sed -n '{i * 30 + 1},{i * 30 + 60}p' steps.py")],
                              [tool("workspace", op="patch", patch=patch)],
                              [bash("python3 -c 'import steps; print(steps.step_2(3))'")], [f"Changed step {i}."]))
        if (folder / "steps.py").read_text().splitlines()[line - 1] != after:
            raise RuntimeError(f"The scripted patch to step {i} did not land")
    return runs


def commands(chats):
    project, _ = chats.project("Commands")
    thread = chats.thread(project)
    return [chats.ask(thread, *[[bash(f"echo {i}")] for i in range(12)], ["Done."])]


def large_log(chats):
    project, _ = chats.project("Log")
    thread = chats.thread(project)
    log = "/usr/bin/awk 'BEGIN { for(i=1;i<=200000;i++) print \"line\", i, \"compiling module\", i*7%1013 }'"
    return [chats.ask(thread, [bash(log)], ["Read it."]), chats.ask(thread, ["Nothing new."])]


def failing_command(chats):
    project, _ = chats.project("Failure")
    thread = chats.thread(project)
    script = ("for i in $(seq 1 60); do echo \"checking module $i of the workspace\"; done; "
              "echo 'error: expected a number in settings.toml line 14, found the text above instead' >&2; exit 3")
    return [chats.ask(thread, [bash(script)], ["It failed."])]


def needle(chats):
    project, folder = chats.project("Needle")
    measurements(folder)
    thread = chats.thread(project)
    first = chats.ask(thread, [bash("cat measurements.log")], [bash("rg 'step=settleQueue ' measurements.log")],
                      ["settleQueue took 8462 ms."])
    # A second log contradicts the first. Both must stay in the history.
    measurements(folder, "rerun.log")
    text = (folder / "rerun.log").read_text().replace("latency_ms=8462", "latency_ms=9120")
    (folder / "rerun.log").write_text(text)
    second = chats.ask(thread, [bash("cat rerun.log")], ["The rerun says 9120 ms."])
    # Cancel in flight, then continue the same chat.
    run = chats.send(thread, [bash("sleep 30")], ["Never."])
    wait_for(lambda: any(e["run"] == run and e["kind"] == "tool"
                         for e in chats("snapshot", thread=thread)["events"]), "Command did not start")
    chats("cancel", run=run)
    chats.until(thread, run, "cancelled")
    return [first, second, run, chats.ask(thread, ["Continuing."])]


def cells(chats):
    project, folder = chats.project("Cells")
    (folder / "costs.csv").write_text("step,ms\n" + "".join(f"s{i},{i * 37 % 911}\n" for i in range(400)))
    thread = chats.thread(project)
    selection = [dict(path=str(folder / "costs.csv"), at="cells=B249", quote="29")]
    read = tool("document", op="read", path="costs.csv", at="cells=A245:B252")
    runs = [chats.ask(thread, [read], [answer], context=selection) for answer in ("B249 is 29.", "Same.")]
    last = [e["body"] for e in chats.bodies() if e["kind"] == "model"][-1]
    reads = [json.loads(i["output"]) for i in last["input"] if i.get("type") == "function_call_output"]
    if len(reads) != 2 or any("s247\t29\n" not in reply.get("text", "") for reply in reads):
        raise RuntimeError("The range reads did not return the selected cell")
    return runs


def image(chats):
    project, folder = chats.project("Image")
    (folder / "shot.png").write_bytes(png(320, 240))
    thread = chats.thread(project)
    first = chats.ask(thread, ["A noisy picture."], files=[str(folder / "shot.png")])
    second = chats.ask(thread, ["No change."])
    chats.restart()
    return [first, second, chats.ask(thread, ["Still the same picture."])]


def image_tool(chats):
    project, folder = chats.project("Image tool")
    (folder / "shot.png").write_bytes(png(320, 240, 2))
    thread = chats.thread(project)
    look = tool("workspace", op="image", path="shot.png")
    return [chats.ask(thread, [look], ["Seen."]), chats.ask(thread, [look], ["Seen again."])]


def document(chats):
    project, folder = chats.project("Document")
    path = folder / "plan.docx"
    text = [f"Paragraph {i} describes milestone {i * 3} and its owner in one plain sentence." for i in range(60)]
    docx(path, text)
    thread = chats.thread(project)
    selection = [dict(path=str(path), at="p10", quote=text[9])]
    read = [tool("document", op="read", path="plan.docx")]
    first = chats.ask(thread, read, ["Read."], files=[str(path)], context=selection)
    same = chats.ask(thread, read, ["Unchanged."])
    attached = chats.ask(thread, ["Same file again."], files=[str(path)])
    text[9] = "Paragraph 9 was rewritten and now names another owner for the milestone."
    docx(path, text)
    return [first, same, attached, chats.ask(thread, read, ["It changed."])]


def text_twice(chats):
    project, folder = chats.project("Text")
    (folder / "notes.md").write_text("".join(f"Note {i} says {i * 17 % 101} about the release.\n" for i in range(150)))
    thread = chats.thread(project)
    path = [str(folder / "notes.md")]
    return [chats.ask(thread, [bash("cat notes.md")], ["Read."], files=path),
            chats.ask(thread, ["Same notes."], files=path)]


def agents(chats):
    project, _ = chats.project("Agents")
    thread = chats.thread(project)
    task = "fixture:" + json.dumps([[bash("echo child")], ["Child finished."]])
    children = [tool("agent", task=task) for _ in range(4)]
    waits = [[tool("wait", **{"for": "child"})] for _ in range(4)]
    return [chats.ask(thread, children, *waits, ["All four finished."])]


def steer(chats):
    project, _ = chats.project("Steer")
    thread = chats.thread(project)
    run = chats.send(thread, [bash("echo before; sleep 5")], ["Before."], ["After."], ["After."])
    wait_for(lambda: any(e["run"] == run and e["kind"] == "tool"
                         for e in chats("snapshot", thread=thread)["events"]), "Command did not start")
    chats("steer", run=run, text="Use the short version.")
    chats.until(thread, run)
    return [run]


def retry(chats):
    project, _ = chats.project("Retry")
    thread = chats.thread(project)
    return [chats.ask(thread, [{"drop": 2, "midway": True}, bash("echo once")], ["Done."])]


def pause(chats):
    project, _ = chats.project("Pause")
    thread = chats.thread(project)
    run = chats.send(thread, [bash("sleep 1; echo late", background=True), tool("wait", **{"for": "job"})], ["Done."])
    chats.until(thread, run, "waiting")
    chats("pause", run=run)
    time.sleep(1.5)
    chats("resume", run=run)
    chats.until(thread, run)
    return [run]


def restart(chats):
    project, _ = chats.project("Restart")
    thread = chats.thread(project)
    first = chats.ask(thread, [bash("echo one")], [tool("jobs")], ["One."])
    chats.restart()
    return [first, chats.ask(thread, [bash("echo two")], ["Two."])]


def working_memory(chats):
    project, _ = chats.project("Memory")
    thread = chats.thread(project)
    note = "The release is blocked by the settings test. " * 20
    return [chats.ask(thread, [tool("memory", op="edit", note=note)], [bash("echo a")], [bash("echo b")], ["Noted."]),
            chats.ask(thread, ["Still noted."])]


def mcp(chats):
    project, folder = chats.project("MCP")
    rows = [dict(step=f"step {i}", ms=i * 113 % 1000) for i in range(200)]
    # The protocol asks servers to repeat structured content as text.
    server = """import json, sys
rows = %r
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m: continue
    method = m["method"]
    if method == "initialize": r = {"protocolVersion":"2025-11-25","serverInfo":{"name":"audit","version":"1"},"capabilities":{"tools":{}}}
    elif method == "tools/list": r = {"tools":[{"name":"timings","description":"Read step timings","inputSchema":{"type":"object"}}]}
    elif method == "tools/call":
        data = {"rows": rows}
        r = {"content":[{"type":"text","text":json.dumps(data, indent=2)}],"structuredContent":data}
    else:
        print(json.dumps({"jsonrpc":"2.0","id":m["id"],"error":{"code":-32601,"message":"Unknown method"}}), flush=True); continue
    print(json.dumps({"jsonrpc":"2.0","id":m["id"],"result":r}), flush=True)
""" % rows
    (folder / "server.py").write_text(server)
    options = dict(command="/usr/bin/python3", args=["-B", str(folder / "server.py")])
    (folder / ".mcp.json").write_text(json.dumps(dict(mcpServers=dict(audit=options))))
    thread = chats.thread(project)
    return [chats.ask(thread, [tool("extensions", op="call", server="audit", tool="timings", arguments={})],
                      ["200 steps."])]


def video(chats):
    project, folder = chats.project("Video")
    (folder / "clip.mp4").write_bytes(b"\0\0\0\x18ftypisom" + bytes(4000))
    thread = chats.thread(project)
    return [chats.ask(thread, [bash("seq 1 400")], ["Counted."]),
            chats.ask(thread, ["A clip."], files=[str(folder / "clip.mp4")]), chats.ask(thread, ["Same clip."])]


def instructions(chats):
    project, folder = chats.project("Rules")
    (folder / "AGENTS.md").write_text("Run the tests after each change.\n")
    thread = chats.thread(project)
    first = chats.ask(thread, ["One."])
    same = chats.ask(thread, ["Two."])
    (folder / "AGENTS.md").write_text("Run the linter after each change.\n")
    return [first, same, chats.ask(thread, ["Three."])]


def thresholds(chats):
    project, _ = chats.project("Thresholds")
    thread = chats.thread(project)

    def reading(tokens):
        return {"usage": {"input_tokens": tokens, "output_tokens": 10,
                          "input_tokens_details": {"cached_tokens": tokens // 2}}}
    # These readings are larger than the default window, which would end the run.
    first = chats.ask(thread, [tool("config", op="set", context_window=2_000_000)], ["Raised the limit."])
    return [first, chats.ask(thread, *[[reading(n), bash(f"echo {n}")] for n in (100_000, 480_000, 485_000, 700_000)],
                      ["Done."])]


def incomplete_usage(chats):
    project, _ = chats.project("Usage")
    thread = chats.thread(project)
    run = chats.ask(thread, [{"usage": {"input_tokens": 1000, "output_tokens": 10,
                                        "input_tokens_details": {"cached_tokens": 900}}}, bash("echo a")],
                    [{"usage": {"input_tokens": 1000, "output_tokens": 10}}, bash("echo b")],
                    [{"usage": None}, bash("echo c")], ["Done."])
    usage = chats.status(thread, run)["usage"]
    expected = dict(input=2100, output=42, cached=940, missing=2)
    found = {key: usage[key] for key in expected}
    if found != expected or usage.get("estimated_cost_usd") is not None:
        raise RuntimeError(f"Missing usage fields were filled in: {usage}")
    return [run]


def many_agents(chats):
    project, _ = chats.project("Twenty")
    thread = chats.thread(project)
    task = "fixture:" + json.dumps([[bash("echo child")], ["Child finished."]])
    # One script waits for every child, however their results interleave.
    script = "for (const c of %s) tool('wait', {for:'child:' + c}); return 'all'"
    spawn = "return Array.from({length:20}, () => tool('agent', {task:%s, budget:3}).child)" % json.dumps(task)
    gather = f"const ids = (() => {{{spawn}}})(); " + script % "ids"
    first = chats.ask(thread, [tool("config", op="set", max_subagents=20)], ["Raised the limit."])
    run = chats.send(thread, [tool("workspace", op="code", script=gather, background=True),
                              tool("wait", **{"for": "job"})], ["All finished."])
    chats.until(thread, run)
    runs = chats("snapshot", thread=thread)["runs"]
    children = [r for r in runs if r["parent"] == run]
    parent = next(r for r in runs if r["id"] == run)
    states = [(c["status"], c["usage"]["input"]) for c in children]
    if len(children) != 20 or any(r["usage"]["input"] != 200 for r in children):
        raise RuntimeError(f"Expected 20 children with two requests each: {len(children)}, {states}")
    if parent["usage"]["input"] != 100 * parent["usage"]["requests"]:
        raise RuntimeError("The parent's own usage includes its children")
    return [first, run]


SCENARIOS = {f.__name__: f for f in (
    short_chat, code_dialogue, commands, large_log, failing_command, needle, cells, image, image_tool,
    document, text_twice, agents, steer, retry, pause, restart, working_memory, mcp, video, instructions,
    thresholds, incomplete_usage, many_agents)}


# ---- Report ----------------------------------------------------------------

# Bound the complete tools array (including its namespace), instructions and
# the first short request. The last budget also covers envelope growth.
BUDGETS = {"instructions": 3800, "tools": 6200}
SHORT_REQUEST = 10300


# The scripted user message itself contains the requested commands. Some
# scenarios also ask for overlapping file ranges or the same attachment twice.
# Bound individual source/destination pairs, never an entire scenario.
ATTACHMENT = "input[0].content[1].text"
REPEATS = {
    "failing_command": {("input[0].content", "input[1].arguments"): 160},
    "many_agents": {("input[4].content", "input[5].arguments"): 160},
    "working_memory": {("input[0].content", "input[1].arguments"): 800},
    # Eight sed reads of 60 lines, advancing by 30 each time.
    "code_dialogue": {(f"input[{i}].output", f"input[{i+8}].output"): 320 for i in range(3, 59, 8)},
    "needle": {("input[2].output", "input[8].output"): 960},
    "cells": {
        (ATTACHMENT, "input[4].content[1].text"): 160,
        ("input[2].output(json)", "input[6].output(json)"): 560,
        ("input[2].output", "input[6].output"): 480,
    },
    "image_tool": {("input[2].output[1].image_url", "input[6].output[1].image_url"): 307726},
    "text_twice": {(ATTACHMENT, "input[2].output"): 5120, (ATTACHMENT, "input[4].content[1].text"): 5120},
    # The file is attached, read twice, attached again, edited and read once more.
    "document": {
        (ATTACHMENT, "input[2].output"): 4800,
        ("input[2].output(json)", "input[6].output(json)"): 5121,
        ("input[2].output", "input[6].output"): 4960,
        # Source IDs differ. The scanner can match 30 or 31 whole blocks.
        (ATTACHMENT, "input[8].content[1].text"): 4960,
        ("input[2].output", "input[12].output"): 800,
        (ATTACHMENT, "input[12].output"): 4000,
    },
}


def repeat_limit(name, body, source, path):
    # The one requested note moves to the end of the input after each turn.
    if name == "working_memory" and path == f"input[{len(body['input']) - 1}].content":
        if component(body["input"][-1]) == "working memory":
            return {"input[0].content": 640, "input[1].arguments": 160}.get(source, 0)
    return REPEATS.get(name, {}).get((source, path), 0)


def expected_change(name, index, old, new):
    """Change only what this fixture intentionally replaced, then recheck the whole prefix."""
    items = old["input"]
    if not items:
        return False
    if name == "video" and index == 1:
        video = {"type": "video_read", "execution": "client"}
        tools = old["tools"]
        # Providers using scoped cache keys append the tool to the shared prefix.
        old = dict(old, tools=[*tools, video] if "prompt_cache_key" in old else [video, *tools])
    elif name == "instructions" and index == 1 and component(items[0]) == "AGENTS.md and folders":
        first = compact(items[0]).replace(b"Run the tests after each change.", b"Run the linter after each change.")
        old = dict(old, input=[json.loads(first), *items[1:]])
    elif name == "thresholds" and index == 0 and "within 400000 tokens" in old.get("instructions", ""):
        # Raising the configured limit makes the reference model window effective.
        old = dict(old, instructions=old["instructions"].replace("within 400000 tokens", "within 1050000 tokens"))
    elif name == "working_memory" and component(items[-1]) == "working memory":
        # The same note moves behind the new history on each request.
        if len(new["input"]) <= len(items) or new["input"][-1] != items[-1]:
            return False
        old = dict(old, input=items[:-1])
    elif name == "thresholds" and index == 4 and component(items[-1]) == "runtime notes":
        old = dict(old, input=items[:-1])
    else:
        return False
    return compare(old, new)["at"] is None


def violations(name, key, group, pairs):
    for index, (a, b) in enumerate(zip(group, group[1:])):
        old, new = a["body"], b["body"]
        at = pairs[index]["at"]
        if at and not (key == "chat" and expected_change(name, index, old, new)):
            yield f"{key} {index}->{index + 1}: broken prefix at {at}"
        if settings(old, key) != settings(new, key):
            yield f"{key} {index}->{index + 1}: settings changed"
    if key == "siblings":
        return  # These same bodies belong to the individual child groups.
    for index, entry in enumerate(group):
        body = entry["body"]
        for field, limit in BUDGETS.items():
            size = len(compact(body.get(field)))
            if size > limit:
                yield f"{key} {index}: {field} uses {size} bytes, budget {limit}"
        if name == "short_chat" and index == 0 and len(entry["raw"]) > SHORT_REQUEST:
            yield f"{key} {index}: short request uses {len(entry['raw'])} bytes, budget {SHORT_REQUEST}"
        _, found = repeated(body)
        for (source, path), count in found.items():
            if key != "chat" or count > repeat_limit(name, body, source, path):
                yield f"{key} {index}: {count} repeated bytes from {source} at {path}"


def ledger(chats):
    """Check stored totals against the per-request ledger."""
    problems = []
    for run, inputs, cached, output, missing in chats.query("SELECT id,input,cached,output,missing FROM runs"):
        rows = chats.query("SELECT input,cached,output FROM requests WHERE run=?", run)
        for name, total, index in (("input", inputs, 0), ("cached", cached, 1), ("output", output, 2)):
            if total != sum(r[index] or 0 for r in rows):
                problems.append(f"{run}: {name} total {total} differs from its requests")
        if any(r[0] is not None and (r[1] or 0) > r[0] for r in rows):
            problems.append(f"{run}: cached exceeds input")
        unknown = sum(None in r for r in rows)
        if missing != unknown:
            problems.append(f"{run}: {missing} missing, but {unknown} requests lack a field")
    return problems


def cache_checks(name, groups):
    """One key per history. Check the actual tool array before the first video."""
    keys = set()
    for label, group in groups.items():
        found = {entry["body"].get("prompt_cache_key") for entry in group}
        if len(found) != 1 or None in found or keys.intersection(found):
            raise RuntimeError(f"{name}: missing, changing or shared cache key in {label}")
        keys.update(found)
    if name == "video":
        previous, video = groups["chat"][1:3]
        before, after = previous["body"]["tools"], video["body"]["tools"]
        if after != before + [{"type": "video_read", "execution": "client"}]:
            raise RuntimeError("The first video must only append video_read to the existing tools")
        # Compare the serialized items, excluding the array's closing bracket.
        prefix = compact(before)[:-1]
        wire = b'"tools":' + prefix
        if wire + b"]" not in previous["raw"] or wire + b"," not in video["raw"]:
            raise RuntimeError("The first video changed the previous tool bytes")
        return len(prefix)


def audit(name, details, save):
    lines = []
    with isolated() as chats:
        runs = SCENARIOS[name](chats)
        everything = chats.bodies()
        problems = ledger(chats)
        requests = chats.query("SELECT kind,status,count(*) FROM requests GROUP BY kind,status")
        if save:
            for index, entry in enumerate(everything):
                target = Path(save) / f"{name}-{index:03}-{entry['kind']}.json"
                target.write_text(json.dumps(entry["body"], indent=1, ensure_ascii=False))
        main = [e for e in everything if e["kind"] == "model" and e["run"] in runs]
        groups = {"chat": main}
        others = [e["run"] for e in everything if e["kind"] == "model" and e["run"] not in runs]
        for index, run in enumerate(dict.fromkeys(others)):
            groups[f"child {index + 1}"] = [e for e in everything if e["run"] == run and e["kind"] == "model"]
        tool_prefix = cache_checks(name, groups)
        first = [group[0] for key, group in groups.items() if key != "chat"]
        if len(first) > 1:
            groups["siblings"] = first
        report = dict(scenario=name, requests={f"{k}/{s}": n for k, s, n in requests},
                      sent_bytes=sum(len(e["raw"]) for e in everything), ledger=problems or "ok")
        if tool_prefix is not None:
            report["unchanged_tools_json_bytes"] = tool_prefix
        last = main[-1]["body"]
        report["last_request"] = split(last)
        size, found = repeated(last)
        report["repeated_bytes"] = size
        report["prefix"] = {}
        report["violations"] = []
        for key, group in groups.items():
            pairs = [compare(a["body"], b["body"]) for a, b in zip(group, group[1:])]
            report["violations"].extend(violations(name, key, group, pairs))
            if not pairs:
                continue
            kept = [p["common"] / p["previous"] for p in pairs]
            report["prefix"][key] = dict(pairs=len(pairs), kept_min=round(min(kept), 4),
                                         broken=sum(p["at"] is not None for p in pairs),
                                         settings_changed=sum(settings(a["body"], key) != settings(b["body"], key)
                                                              for a, b in zip(group, group[1:])))
            if details:
                for index, pair in enumerate(pairs):
                    if pair["at"]:
                        lines.append(f"  {name} {key} {index}->{index + 1}: {pair['at']}, kept "
                              f"{pair['common']}/{pair['previous']}\n    was {pair['was']!r}\n    now {pair['now']!r}")
        if details:
            for (source, path), count in sorted(found.items(), key=lambda x: -x[1]):
                lines.append(f"  {name} repeats {count} bytes of {source} at {path}")
    print("\n".join([json.dumps(report), *lines]), flush=True)
    return not problems and not report["violations"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scenarios", nargs="*", choices=[[], *SCENARIOS], default=[])
    parser.add_argument("--details", action="store_true", help="print each first difference and repeated text")
    parser.add_argument("--save", help="folder for the split request bodies")
    args = parser.parse_args()
    with (BUNDLE / "Contents/Info.plist").open("rb") as f:
        if plistlib.load(f).get("HelixFixture") is not True:
            raise SystemExit("Build the fixture bundle first")
    # Every scenario has its own service and home. Byte counts do not depend on load.
    with ThreadPoolExecutor(4) as pool:
        good = list(pool.map(lambda name: audit(name, args.details, args.save), args.scenarios or SCENARIOS))
    if not all(good):
        sys.exit("Payload audit failed. Check ledger and violations in the scenario reports.")


if __name__ == "__main__":
    main()
