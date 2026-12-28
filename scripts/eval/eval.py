#!/usr/bin/env python3
"""Run the Helix evaluation tasks and compare two results. See README.md."""

import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import datetime
import hashlib
import json
import math
import os
from pathlib import Path
import runpy
import shutil
import signal
import socket
import sqlite3
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import uuid

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
TASKS = HERE / "tasks"
# Measurement labels stay outside the files hashed for the task version.
PROMPTED_MEMORY = json.loads((HERE / "prompted_memory.json").read_text())
BUNDLE = ROOT / "dist/.fixture.noindex/Helix Fixture.app/Contents/MacOS"
LIVE = ROOT / "target/eval/release"
HELPERS = ("helix-worker", "helix-document", "helix-video", "rg")
ENDED = {"completed", "failed", "cancelled"}
TOKENS = ("input", "cached", "output")
COUNTS = ("requests", *TOKENS, "missing")
ROUTE = ("transport", "replay_reason", "previous_response_id", "matched_prefix_ratio", "matched_prefix_bytes")
READ_COUNTS = ("truncated_reads", "truncated_recalls", "ccm_full", "repeated_sources",
               "repeated_files", "rereads", "reread_turns")
LOCAL_PEERPID = 2  # sys/un.h


class Limit(Exception):
    """The plan has no usage left. Later attempts would only fail."""


def load(name):
    folder = TASKS / name
    task = json.loads((folder / "task.json").read_text())
    # The model sees none of the names, so they can say what a task is about.
    task.update(name=name, folder=folder)
    return task


def names():
    return sorted(path.parent.name for path in TASKS.glob("*/task.json"))


def version(task):
    """Changes with anything that affects the outcome, not with the sample solutions."""
    digest = hashlib.sha256((HERE / "checker.py").read_bytes())
    for path in sorted(task["folder"].rglob("*")):
        relative = str(path.relative_to(task["folder"]))
        if relative in ("solutions.json", "solutions.py"):
            continue
        if path.is_file() and path.name != ".DS_Store" and "__pycache__" not in path.parts:
            digest.update(relative.encode() + b"\0")
            digest.update(path.read_bytes() + b"\0")
    return digest.hexdigest()[:12]


def prepare(task, target):
    target.mkdir(parents=True)
    if (task["folder"] / "files").is_dir():
        shutil.copytree(task["folder"] / "files", target, dirs_exist_ok=True)
    if (task["folder"] / "setup.py").exists():
        subprocess.run(["/usr/bin/python3", "-I", "-B", task["folder"] / "setup.py"],
                       cwd=target, check=True, stdin=subprocess.DEVNULL)


def check(task, project, original, answer):
    done = subprocess.run(
        ["/usr/bin/python3", "-I", "-B", HERE / "checker.py",
         task["folder"] / "check.py", project, original],
        input=answer, capture_output=True, text=True, timeout=300)
    if done.returncode:
        raise RuntimeError(f"The checker of {task['name']} failed:\n{done.stderr}")
    return json.loads(done.stdout)


class Service:
    """A Helix service with its own data folder."""

    def __init__(self, home, program, live, *, no_keychain_ui=False):
        # Projects can't be inside the data folder.
        self.home, self.program, self.live = home / "data", program, live
        self.no_keychain_ui = no_keychain_ui
        self.process = None
        self.stop = threading.Event()

    def __enter__(self):
        self.home.mkdir(mode=0o700, exist_ok=True)
        if self.live:
            env = {k: v for k, v in os.environ.items() if not k.startswith("HELIX_")}
            env["HELIX_HOME"] = str(self.home)
            if self.no_keychain_ui:
                env["HELIX_EVAL_NO_KEYCHAIN_UI"] = "1"
        else:
            env = dict(HELIX_HOME=str(self.home), HELIX_FIXTURE="1", HOME=str(self.home),
                       PATH="/usr/bin:/bin:/usr/sbin:/sbin", LANG="en_US.UTF-8")
        self.process = subprocess.Popen([self.program], cwd=self.home, env=env,
                                        stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)
        try:
            end = time.monotonic() + 30
            while True:
                if self.process.poll() is not None:
                    raise RuntimeError("The service did not start. Another run may use this folder.")
                try:
                    if self.call("snapshot").get("fixture") is not (not self.live):
                        raise RuntimeError("Unexpected kind of service")
                    return self
                except (FileNotFoundError, ConnectionRefusedError):
                    if time.monotonic() > end:
                        raise RuntimeError("The service did not answer") from None
                    time.sleep(0.05)
        except BaseException:
            self.__exit__()
            raise

    def __exit__(self, *_):
        if self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(timeout=15)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait()

    def path(self):
        # The service uses a short path when the folder name is too long.
        path = self.home / "control.sock"
        if len(os.fsencode(path)) > 103:
            key = hashlib.sha256(os.fsencode(self.home)).hexdigest()[:16]
            path = Path(f"/private/tmp/helix-{os.getuid()}-{key}/control.sock")
        return str(path)

    def call(self, cmd, timeout=30, **args):
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sock:
            sock.settimeout(timeout)
            sock.connect(self.path())
            # Another run can own this folder, with a service of another build.
            if sock.getsockopt(0, LOCAL_PEERPID) != self.process.pid:
                raise RuntimeError("Another evaluation uses this folder")
            sock.sendall(json.dumps(dict(id=str(uuid.uuid4()), cmd=cmd, args=args)).encode() + b"\n")
            with sock.makefile("rb") as stream:
                reply = json.loads(stream.readline())
        if reply.get("ok") is not True:
            raise RuntimeError(f"{cmd} failed: {reply.get('error', 'no detail')}")
        return reply["data"]

    def call_open(self, cmd, closed, **args):
        """A call on something that can end by itself. False if it did."""
        try:
            self.call(cmd, **args)
        except RuntimeError as error:
            if closed not in str(error):
                raise
            return False
        return True


def script(solution):
    """One message of a sample solution, played by the fixture provider."""
    turns = [[step if isinstance(step, dict) else
              dict(name="workspace", args=dict(op="bash", command=step))]
             for step in solution["steps"]]
    return "fixture:" + json.dumps([*turns, [solution["answer"]]])


def model_turns(service, thread):
    """Read only counters and routing labels, even when testing earlier builds."""
    path = (service.home / "history.sqlite3").as_uri() + "?mode=ro"
    with closing(sqlite3.connect(path, uri=True)) as db:
        db.row_factory = sqlite3.Row
        columns = {row["name"] for row in db.execute("PRAGMA table_info(requests)")}
        fields = [f"q.{key}" for key in ROUTE if key in columns]
        fields.extend(f"q.{key}" for key in ("cache_write_tokens", "cache_write_30m_tokens",
                                             "cache_write_12h_tokens") if key in columns)
        if any(row["name"] == "context_window" for row in db.execute("PRAGMA table_info(runs)")):
            fields.append("r.context_window AS catalog_window")
        joins = []
        samples = {row["name"] for row in db.execute("PRAGMA table_info(context_samples)")}
        if samples:
            joins.append("LEFT JOIN context_samples m ON m.request_id=q.id")
            fields.extend(["m.revision AS context_revision", "m.operation AS context_operation"])
            fields.extend(f"m.{key}" for key in ("text_bytes", "image_count", "estimated_saved_tokens",
                                                 "estimated_reprocessed_tokens", "break_even_requests")
                          if key in samples)
        if db.execute("PRAGMA table_info(read_samples)").fetchone():
            joins.append("LEFT JOIN read_samples s ON s.request_id=q.id")
            # A missing sample means no reread. A measured turn with unknown
            # usage must retain a null cost rather than looking free.
            fields.extend(f"coalesce(s.{key},0) AS {key}" for key in READ_COUNTS)
            fields.append("CASE WHEN s.reread_turns>0 THEN s.reread_input_tokens ELSE 0 END AS reread_input_tokens")
        # Several calls can share a turn. Nested Code Mode callbacks have their
        # own IDs, not another model request. An admission retry has no turn.
        extra = ", " + ", ".join(fields) if fields else ""
        turns = [dict(row) for row in db.execute(f"""
            SELECT r.parent IS NOT NULL AS child, r.rowid AS lane, q.status, q.attempts,
                   q.duration_ms, q.input, q.cached, q.output, count(c.id) AS tools {extra}
            FROM runs r JOIN requests q ON q.run=r.id
            LEFT JOIN calls c ON c.run=q.run AND c.turn=q.id AND c.started IS NOT NULL
            {' '.join(joins)}
            WHERE r.thread=? AND q.kind='model'
            GROUP BY q.rowid ORDER BY q.rowid
        """, (thread,))]
    previous = {}
    for turn in turns:
        # Root runs share history. Concurrent children have separate prefixes.
        run = turn.pop("lane")
        lane = run if turn["child"] else None
        prior = previous.get(lane)
        cached = turn["cached"] if turn["status"] == "completed" and turn["attempts"] == 1 else None
        previous[lane] = cached
        turn["cache_drop"] = cached < prior if None not in (prior, cached) else None
    return turns


def context_metrics(runs):
    """Pool observations from matched attempts, without inferring missing measurements."""
    turns = [turn for run in runs for turn in run.get("model_turns", [])]
    routed = [turn for turn in turns if turn.get("transport")]
    compared = [turn for turn in turns if turn.get("cache_drop") is not None]
    result = dict(
        peak_input=max((turn["input"] for turn in turns if turn["attempts"] == 1
                        and turn["status"] == "completed" and turn["input"] is not None), default=None),
        transport_turns=len(routed),
        ws_delta_share=round(sum(t["transport"] == "ws_delta" for t in routed) / len(routed), 4)
        if routed else None,
        replay_reasons=dict(Counter(t["replay_reason"] for t in routed if t.get("replay_reason")))
        if routed else None,
        cache_comparisons=len(compared),
        cache_drops=dict(Counter(t.get("replay_reason") or "unattributed"
                                 for t in compared if t["cache_drop"])) if compared else None,
    )
    for child, role in ((False, "root"), (True, "subagent")):
        samples = [turn for run in runs if not run["missing"] for turn in run.get("model_turns", [])
                   if bool(turn["child"]) == child and None not in (turn["input"], turn["cached"])]
        tokens = sum(turn["input"] for turn in samples)
        result[f"{role}_cache_share"] = round(sum(t["cached"] for t in samples) / tokens, 4) if tokens else None
    for key in (*READ_COUNTS, "reread_input_tokens"):
        values = [turn.get(key) for turn in turns]
        result[key] = sum(values) if values and None not in values else None
    compactions = [run.get("automatic_compactions") for run in runs]
    result["automatic_compactions"] = sum(compactions) if compactions and None not in compactions else None
    for op in ("plan", "edit"):
        counts = [run["tool_calls"].get(f"memory.{op}", 0) for run in runs
                  if run.get("prompted_memory") is not None and op not in run["prompted_memory"]]
        result[f"autonomous_memory_{op}"] = sum(counts) if counts else None
    return result


def tool_counts(events):
    """Count each service call once. Background tools finish in a separate job event."""
    started, done = {}, set()
    for event in events:
        kind, data = event["kind"], event["data"]
        if kind == "tool":
            name, op = data["tool"], data.get("op")
            started[data["operation_id"]] = f"{name}.{op}" if op else name
        elif kind in ("result", "job") and data.get("status") == "success":
            done.add(data.get("operation_id" if kind == "result" else "job"))
    return dict(Counter(started.values())), dict(Counter(name for key, name in started.items()
                                                        if key in done))


def peak_agents(events):
    """Event order distinguishes agents that start and finish in the same second."""
    active, peak = set(), 0
    for event in events:
        data = event["data"]
        if event["kind"] == "activity" and data.get("tool") == "agent" and data.get("parent"):
            active.add(event["run"])
            peak = max(peak, len(active))
        elif event["kind"] == "job" and data.get("status") in ENDED:
            active.discard(data.get("child"))
    return peak


def note_contains(service, thread, run, required):
    """Check explicit identifiers without recording the working note in the report."""
    revisions = service.call("memory.history", thread=thread, run=run)["revisions"]
    if not revisions:
        return False
    saved = service.call("memory.history", thread=thread, run=run, revision=revisions[0]["revision"])
    return all(part in saved["note"] for part in required)


def attempt(service, task, project, options, solution=None):
    """Send the task's messages and wait for the work to end."""
    folder = service.call("project.create", name="Project", path=str(project))
    # Otherwise the work stays in a copy until the owner applies it.
    service.call("project.trust", project=folder["id"], trusted=True)
    thread = service.call("thread.create", project=folder["id"])["id"]
    messages = list(task["messages"])
    plays = iter(solution or [])

    def send(message):
        text = message["text"]
        if solution:
            text = next(plays, None)
            if text is None:
                raise RuntimeError(f"The solution of {task['name']} ended before the next message")
            text = script(text)
        return service.call("send", thread=thread, text=text, mode="local", **options)["run"]

    started = time.monotonic()
    end = started + task.get("timeout", 900)
    root = send(messages.pop(0))

    def stop(reason):
        # Service shutdown leaves active runs eligible for recovery. Cancel this
        # attempt before judge moves its project out of the working directory.
        service.call_open("cancel", "already ended", run=root)
        raise reason

    skipped = set()
    queued = set()
    problem = None
    requirement_problem = None
    while True:
        if service.stop.wait(0.5 if service.live else 0.1):
            stop(RuntimeError("Stopped"))
        state = service.call("snapshot", thread=thread)
        runs = {run["id"]: run for run in state["runs"]}
        over = all(run["status"] in ENDED for run in runs.values())
        if state["provider"].get("usage_limited") is True:
            stop(Limit("The ChatGPT plan has no usage left"))
        if over and runs[root]["status"] == "completed":
            number = len(task["messages"]) - len(messages)
            required = task["messages"][number - 1].get("note_contains")
            if required and not note_contains(service, thread, root, required):
                requirement_problem = requirement_problem or f"Working note after message {number} lacks a required identifier"
        if messages and problem is None:
            trigger = messages[0].get("after", {})
            after = trigger.get("file")
            if trigger.get("delivery") == "next_safe":
                current = runs[root]
                if current["status"] in ENDED:
                    if current["status"] == "completed":
                        requirement_problem = requirement_problem or "Follow-up missed the active run"
                    messages.clear()
                elif after and (project / after).exists():
                    reply = service.call("followup.queue", thread=thread, run=root,
                                         account=current["account"], revision=current["revision"],
                                         delivery="next_safe", text=messages.pop(0)["text"])
                    # A race with completion can create a new run. Track that run
                    # through shutdown, but it cannot satisfy a mid-run trigger.
                    queued.add((root, reply["id"]))
                    root = reply.get("run", root)
                    continue
            elif over and runs[root]["status"] == "completed":
                # Work that ended early gets the message as a new turn.
                root = send(messages.pop(0))
                continue
            elif after and not over and (project / after).exists():
                if service.call_open("steer", "already ended", run=root,
                                     text=messages[0]["text"]):
                    messages.pop(0)
                continue
        if over:
            break
        for question in state["questions"]:
            # Nobody is there. Skipping carries no decision.
            if question["status"] == "open" and question["id"] not in skipped \
                    and question["thread"] == thread:
                skipped.add(question["id"])
                service.call_open("answer", "No longer needed", question=question["id"],
                                  answers={item["id"]: None for item in question["items"]})
        if time.monotonic() > end and problem is None:
            problem = "Out of time"
            end += 60
            for run in runs.values():
                if run["parent"] is None and run["status"] not in ENDED:
                    service.call_open("cancel", "already ended", run=run["id"])
        elif time.monotonic() > end:
            raise RuntimeError(f"{task['name']} did not stop")
    seconds = time.monotonic() - started
    if problem is None and runs[root]["status"] != "completed":
        problem = f"The run ended as {runs[root]['status']}: {runs[root]['error'] or 'no detail'}"
    delivered = {(event["run"], event["data"].get("followup_id")) for event in state["events"]
                 if event["kind"] == "user" and event["data"].get("status") == "included"}
    if queued - delivered:
        problem = problem or "Follow-up missed the active run"
    answers = [event["text"] for event in state["events"]
               if event["run"] == root and event["kind"] == "assistant"]
    usage = {key: sum(run["usage"][key] or 0 for run in runs.values()) for key in COUNTS}
    turns = model_turns(service, thread)
    calls, completed = tool_counts(state["events"])
    model = next((entry for entry in state["provider"].get("models", [])
                  if entry["slug"] == runs[root]["model"]), {})
    # A single revision can appear on multiple dispatches, or a batch can
    # span several revisions. Count the service's committed event once.
    compactions = sum(1 for event in state["events"] if event["kind"] == "activity"
                      and event["data"].get("op") == "compact" and event["data"].get("automatic"))
    usage.update(tool_calls=calls, model_turns=turns, automatic_compactions=compactions,
                 prompted_memory=PROMPTED_MEMORY.get(task["name"], []) if service.live else None)
    return dict(usage, **context_metrics([usage]), seconds=round(seconds, 1), questions=len(skipped),
                uncached=usage["input"] - usage["cached"] if not usage["missing"] else None,
                cache_key_status=model.get("capabilities", {}).get("prompt_cache_key"),
                cache_share=cache_share(usage),
                tool_rounds=sum(turn["tools"] > 0 for turn in turns),
                completed_calls=completed,
                peak_agents=peak_agents(state["events"]),
                agents=sum(run["parent"] is not None for run in runs.values())), \
        answers[-1] if answers else "", problem or requirement_problem


def judge(service, task, work, options, solution=None):
    """Run outside the saved projects. Preserve live attempts for inspection."""
    saved = work / uuid.uuid4().hex
    with tempfile.TemporaryDirectory(dir="/tmp") as path:
        place = Path(path).resolve() / "work"
        project, original = place / "project", place / "original"
        try:
            prepare(task, project)
            result, answer, problem = attempt(service, task, project, options, solution)
            prepare(task, original)
            problems = check(task, project, original, answer)
            # Require a particular tool only when it is part of the user's task.
            for tool, minimum in task.get("min_calls", {}).items():
                if result["completed_calls"].get(tool, 0) < minimum:
                    problems.append(f"Expected at least {minimum} successful calls to {tool}")
            for tool, maximum in task.get("max_calls", {}).items():
                if result["tool_calls"].get(tool, 0) > maximum:
                    problems.append(f"Expected at most {maximum} calls to {tool}")
            turns = [turn for turn in result.get("model_turns", []) if turn["status"] == "completed"]
            if len(turns) < task.get("min_turns", 0):
                problems.append(f"Expected at least {task['min_turns']} completed model turns")
            if sum(not turn["child"] for turn in turns) < task.get("min_root_turns", 0):
                problems.append(f"Expected at least {task['min_root_turns']} completed root turns")
            if task.get("parallel_agents", 0) > result.get("peak_agents", 0):
                problems.append("The requested agents did not run in parallel")
            for tool in task.get("forbidden_calls", []):
                if tool in result["tool_calls"]:
                    problems.append(f"The task rules out {tool}")
            if problem:
                problems.insert(0, problem)
            return dict(passed=not problems, **result, problems=problems, answer=answer[:2000]), saved
        finally:
            if service.live and place.exists():
                work.mkdir(parents=True, exist_ok=True)
                shutil.move(str(place), str(saved))


def cache_share(item):
    if not item["missing"] and item["input"]:
        return round(item["cached"] / item["input"], 4)
    return None


def total(attempts):
    # Stopping a request, as a new goal does, can lose its token counts. Sums
    # of tokens hold only the attempts that have all of theirs.
    measured = [item for item in attempts if not item["missing"]]
    known = {key: sum(item[key] for item in measured) for key in TOKENS}
    return dict(attempts=len(attempts), passed=sum(item["passed"] for item in attempts),
                requests=sum(item["requests"] for item in attempts),
                tool_rounds=sum(item["tool_rounds"] for item in attempts)
                if all(item.get("tool_rounds") is not None for item in attempts) else None,
                missing=sum(item["missing"] for item in attempts),
                measured=len(measured), **known, **context_metrics(attempts),
                uncached=known["input"] - known["cached"] if measured else None,
                cache_share=round(known["cached"] / known["input"], 4) if known["input"] else None,
                seconds=round(sum(item["seconds"] for item in attempts), 1))


def report(tasks, attempts, **about):
    tasks = [dict(name=task["name"], version=version(task), **total(attempts[task["name"]]),
                  runs=attempts[task["name"]]) for task in tasks if attempts[task["name"]]]
    everything = [item for task in tasks for item in task["runs"]]
    return dict(schema=1, **about, total=total(everything), tasks=tasks)


def source():
    def git(*args):
        return subprocess.run(["git", *args], cwd=ROOT, capture_output=True, text=True).stdout.strip()
    return dict(commit=git("rev-parse", "HEAD"), modified=bool(git("status", "--porcelain")))


def programs(target, live):
    """The live service comes from its own build, its helpers from the fixture bundle."""
    if not live:
        if not (BUNDLE / "helix-service").is_file():
            raise SystemExit("Build the test bundle first: scripts/build.sh --fixture --release")
        return BUNDLE / "helix-service"
    target.mkdir(exist_ok=True)
    for name in ("helix-service", *HELPERS):
        path = (LIVE if name == "helix-service" else BUNDLE) / name
        if not path.is_file():
            raise SystemExit(f"Build {path.name} first. See scripts/eval/README.md")
        # macOS can kill a program whose file was overwritten in place.
        shutil.copy2(path, target / (name + ".new"))
        os.replace(target / (name + ".new"), target / name)
    return target / "helix-service"


def state(path):
    """A folder that keeps the separate sign-in of the live service."""
    home = path.expanduser()
    home.mkdir(mode=0o700, parents=True, exist_ok=True)
    marker = home / "helix-eval"
    if not marker.exists():
        if any(home.iterdir()):
            raise SystemExit("Choose an empty folder or one from an earlier evaluation")
        marker.touch()
    home.chmod(0o700)
    return home.resolve()


def play(service, tasks, work, args, solutions=None):
    options = {key: value for key in ("model", "effort") if (value := getattr(args, key, None))}
    attempts = {task["name"]: [] for task in tasks}
    lock = threading.Lock()
    stop = service.stop

    def one(task):
        if stop.is_set():
            return
        try:
            result, place = judge(service, task, work, options,
                                  solutions and solutions[task["name"]])
        except Exception as error:
            # Keep what the finished attempts cost and showed.
            if not stop.is_set():
                stop.set()
                print(f"Stopped at {task['name']}: {error}", file=sys.stderr)
            return
        with lock:
            attempts[task["name"]].append(result)
            print(f"{'pass' if result['passed'] else 'FAIL'}  {task['name']}  "
                  f"{result['seconds']} s, {result['requests']} requests", flush=True)
            for problem in result["problems"]:
                print(f"      {problem}", flush=True)
            if not result["passed"] and service.live:
                print(f"      Files: {place}", flush=True)

    with ThreadPoolExecutor(args.jobs) as pool:
        try:
            for _ in pool.map(one, [task for _ in range(args.repeat) for task in tasks]):
                pass
        except KeyboardInterrupt:
            stop.set()
            print("Stopped", file=sys.stderr)
    return attempts, stop.is_set()


def solutions(tasks, kind):
    def load_solution(folder):
        # Long deterministic streams would otherwise repeat hundreds of steps.
        if (folder / "solutions.py").is_file():
            return runpy.run_path(str(folder / "solutions.py"))["solutions"]()
        return json.loads((folder / "solutions.json").read_text())

    return {task["name"]: load_solution(task["folder"])[kind] for task in tasks}


def run(args):
    tasks = [load(name) for name in dict.fromkeys(args.tasks) or names()]
    checkout = source()  # A long run can outlive the checkout that started it.
    began = datetime.datetime.now(datetime.timezone.utc)
    if args.no_keychain_ui and not args.live:
        raise SystemExit("--no-keychain-ui requires --live")
    if args.live:
        if args.state is None:
            raise SystemExit("Add --state with the folder of the evaluation sign-in")
        home = state(args.state)
        work = home / "work" / began.strftime("%Y%m%d-%H%M%S")
        with Service(home, programs(home / "bin", True), True, no_keychain_ui=args.no_keychain_ui) as service:
            provider = service.call("snapshot")["provider"]
            if not provider.get("connected"):
                raise SystemExit("Sign in first: scripts/eval/eval.py sign-in --state FOLDER")
            model = args.model or provider["model"]
            try:
                if args.no_keychain_ui:
                    # The snapshot uses cached registration metadata. Check actual
                    # access with the same usage request the service makes at startup.
                    service.call("provider.limits", account=provider["account"], if_stale=True)
            except (RuntimeError, OSError) as error:
                print(f"Stopped before the first attempt. {error}", file=sys.stderr)
                attempts, stopped = {task["name"]: [] for task in tasks}, True
            else:
                print(f"{len(tasks) * args.repeat} attempts will use your ChatGPT plan.", flush=True)
                attempts, stopped = play(service, tasks, work, args)
    else:
        with tempfile.TemporaryDirectory(dir="/tmp", prefix="he-") as path:
            home = Path(path).resolve()
            with Service(home, programs(home, False), False) as service:
                attempts, stopped = play(service, tasks, home / "work", args,
                                         solutions(tasks, "correct"))
                model = "fixture"
    result = report(tasks, attempts, live=args.live, model=model, effort=args.effort,
                    jobs=args.jobs, started=began.isoformat(timespec="seconds"),
                    complete=not stopped, **checkout)
    args.output.write_text(json.dumps(result, indent=1) + "\n")
    summary = result["total"]
    print(f"{summary['passed']} of {summary['attempts']} passed. Result: {args.output}")
    return 1 if stopped or not args.live and summary["passed"] < summary["attempts"] else 0


def prove(args):
    """Every checker accepts its correct solution and rejects the wrong one
    and the untouched files, for the stated reason."""
    tasks = [load(name) for name in dict.fromkeys(args.tasks) or names()]
    failures = []
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="he-") as path:
        home = Path(path).resolve()
        for task in tasks:
            first, second = home / "idle" / task["name"], home / "again" / task["name"]
            prepare(task, first)
            prepare(task, second)
            if not check(task, first, second, ""):
                failures.append(f"{task['name']}: passes without any work")
        with Service(home, programs(home, False), False) as service:
            for kind in ("correct", "wrong"):
                print(f"{kind.capitalize()} solutions")
                attempts, stopped = play(service, tasks, home / "work", args,
                                         solutions(tasks, kind))
                if stopped:
                    return 1
                for task in tasks:
                    problems = attempts[task["name"]][0]["problems"]
                    if kind == "correct" and problems:
                        failures.append(f"{task['name']}: rejects the correct solution")
                    if kind == "wrong":
                        reason = solutions([task], "because")[task["name"]]
                        if not any(reason in problem for problem in problems):
                            failures.append(f"{task['name']}: expected {reason!r}")
    for failure in failures:
        print(failure, file=sys.stderr)
    print(f"{len(tasks)} tasks, {len(failures)} checker problems")
    return 1 if failures else 0


def distribution(runs):
    """Pool individual attempts. Use the nearest rank for tail percentiles."""
    def percentile(values, p):
        return values[math.ceil(p * len(values)) - 1] if values else None

    times = sorted(run["seconds"] for run in runs)
    shares = sorted(value for run in runs if (value := cache_share(run)) is not None)
    failures = Counter()
    for run in runs:
        if not run["passed"]:
            reason = next(iter(run["problems"]), "Unknown failure")
            if reason.startswith("The run ended as "):
                reason = reason.split(":", 1)[0]
            failures[reason] += 1
    return dict(seconds_median=statistics.median(times) if times else None,
                seconds_p95=percentile(times, .95),
                cache_distribution=dict(count=len(shares), p10=percentile(shares, .1),
                                        median=statistics.median(shares) if shares else None,
                                        p90=percentile(shares, .9)),
                cache_key_status=sorted({run["cache_key_status"] for run in runs
                                         if run.get("cache_key_status")}),
                failures=dict(failures), **context_metrics(runs))


def means(task):
    """Older schema 1 reports have no round counts. Leave them unknown."""
    tokens = task["measured"]
    rounds = task.get("tool_rounds")
    return dict({key: task[key] / task["attempts"] for key in ("requests", "seconds")},
                **{key: task[key] / tokens if tokens else None for key in TOKENS},
                uncached=(task["input"] - task["cached"]) / tokens if tokens else None,
                tool_rounds=rounds / task["attempts"] if rounds is not None else None,
                attempts=task["attempts"], passed=task["passed"], measured=tokens,
                **distribution(task["runs"]))


def compare(before, after):
    """Compare the tasks that both results have in the same version."""
    old = {task["name"]: task for task in before["tasks"]}
    new = {task["name"]: task for task in after["tasks"]}
    same = [name for name in old if name in new and old[name]["version"] == new[name]["version"]]
    changed = [name for name in old if name in new and name not in same]
    tasks = [dict(name=name, before=means(old[name]), after=means(new[name])) for name in same]

    def side(which, source):
        # Each task weighs the same, whatever its number of attempts, and each
        # value covers the tasks that have it on both sides.
        found = {key: sum(task[which][key] for task in tasks)
                 for key in ("attempts", "passed", "measured")}
        for key in ("requests", "seconds", "tool_rounds", "uncached", *TOKENS):
            values = [task[which][key] for task in tasks
                      if None not in (task["before"][key], task["after"][key])]
            found[key] = sum(values) / len(values) if values else None
        runs = [run for name in same for run in source[name]["runs"]]
        return dict(found, **distribution(runs))

    return dict(before=side("before", old), after=side("after", new), changed_tasks=changed,
                only_before=sorted(old.keys() - new.keys()),
                only_after=sorted(new.keys() - old.keys()),
                differences=[key for key in ("live", "model", "effort", "jobs")
                             if before[key] != after[key]],
                without_tokens=[task["name"] for task in tasks
                                if not task["before"]["measured"] or not task["after"]["measured"]],
                tasks=tasks)


def table(result):
    def cells(name, a, b):
        def change(key):
            first, last = a[key], b[key]
            if first is None or last is None:
                return "unknown"
            digits = 0 if key in (*TOKENS, "uncached") else 1
            text = f"{first:,.{digits}f} → {last:,.{digits}f}"
            return f"{text} ({(last / first - 1) * 100:+.0f}%)" if first else text

        def share(side):
            return f"{side['cached'] / side['input']:.0%}" if side["input"] else "?"

        return [name, f"{a['passed']}/{a['attempts']} → {b['passed']}/{b['attempts']}",
                change("requests"), change("tool_rounds"), change("input"), change("uncached"), change("output"),
                f"{share(a)} → {share(b)}", change("seconds")]

    rows = [["Task", "Passed", "Requests", "Tool rounds", "Input", "Uncached", "Output", "Cached", "Seconds"]]
    rows += [cells(task["name"], task["before"], task["after"]) for task in result["tasks"]]
    rows.append(cells("All", result["before"], result["after"]))
    widths = [max(len(row[i]) for row in rows) for i in range(len(rows[0]))]
    lines = ["  ".join(cell.ljust(width) for cell, width in zip(row, widths)).rstrip()
             for row in rows]
    lines.append("Requests, rounds, tokens and seconds are means per attempt. In All each task weighs the same.")
    lines.extend(["", "Attempts  Seconds (median / p95)    Cache share (p10 / median / p90)"])
    for label in ("before", "after"):
        side = result[label]
        dist = side["cache_distribution"]
        times = f"{side['seconds_median']:.1f} / {side['seconds_p95']:.1f}"
        shares = " / ".join(f"{dist[k]:.1%}" for k in ("p10", "median", "p90")) if dist["count"] else "unknown"
        lines.append(f"{label.title():10}{times:26}{shares} ({dist['count']}/{side['attempts']} measured)")
    a, b = result["before"], result["after"]
    lines.extend(["", "Pooled model measurements         Before       After"])

    def metric(label, left, right, fmt=","):
        def cell(value):
            return format(value, fmt) if value is not None else "unknown"
        lines.append(f"{label:28} {cell(left):>11} {cell(right):>11}")

    for key, label in (("root_cache_share", "Root cache share"),
                       ("subagent_cache_share", "Subagent cache share"),
                       ("ws_delta_share", "WebSocket delta share")):
        metric(label, a[key], b[key], ".1%")
    for key, label in (("transport_turns", "Turns with transport"), ("peak_input", "Peak input"),
                       ("cache_comparisons", "Cache comparisons"),
                       ("rereads", "Re-read calls"), ("reread_turns", "Re-read turns"),
                       ("reread_input_tokens", "Re-read input upper bound"),
                       ("truncated_reads", "Reads of shortened results"),
                       ("truncated_recalls", "Recalls of shortened results"),
                       ("ccm_full", "CCM_FULL overrides"), ("repeated_sources", "Repeated sources"),
                       ("repeated_files", "Repeated file reads"),
                       ("autonomous_memory_plan", "Unprompted memory plan"),
                       ("autonomous_memory_edit", "Unprompted memory edit"),
                       ("automatic_compactions", "Automatic compactions")):
        metric(label, a[key], b[key])
    for key, title in (("cache_drops", "Cache drops"), ("replay_reasons", "Dispatch reasons")):
        left, right = a[key], b[key]
        metric(title, *(sum(counts.values()) if counts is not None else None for counts in (left, right)))
        for reason in sorted(set(left or {}) | set(right or {})):
            metric("  " + reason, *(counts.get(reason, 0) if counts is not None else None
                                   for counts in (left, right)))
    if a["cache_key_status"] or b["cache_key_status"]:
        labels = [", ".join(side["cache_key_status"]) or "unknown" for side in (a, b)]
        lines.append(f"Cache key support  {labels[0]} → {labels[1]}")
    reasons = a["failures"].keys() | b["failures"].keys()
    if reasons:
        lines.extend(["", "Before  After  First problem per failed attempt"])
        for reason in sorted(reasons):
            lines.append(f"{a['failures'].get(reason, 0):6}  {b['failures'].get(reason, 0):5}  {reason}")
    lost = sum(result[side]["attempts"] - result[side]["measured"] for side in ("before", "after"))
    if lost:
        lines.append(f"Tokens leave out {lost} attempts with missing counts.")
    for key, text in (("without_tokens", "Not in the tokens of All"),
                      ("changed_tasks", "Left out, the task changed"),
                      ("only_before", "Only in the first result"),
                      ("only_after", "Only in the second result"),
                      ("differences", "The results also differ in")):
        if result[key]:
            lines.append(f"{text}: {', '.join(result[key])}")
    return "\n".join(lines)


def show(args):
    results = [json.loads(path.read_text()) for path in (args.before, args.after)]
    if any(result.get("schema") != 1 for result in results):
        raise SystemExit("Unknown result format")
    result = compare(*results)
    if not result["tasks"]:
        raise SystemExit("The results have no task in common")
    for name, one in zip(("first", "second"), results):
        if not one["complete"]:
            print(f"The {name} result is incomplete", file=sys.stderr)
    print(json.dumps(result, indent=1) if args.json else table(result))
    return 0


def sign_in(args):
    home = state(args.state)
    with Service(home, programs(home / "bin", True), True) as service:
        print("Continue in your browser.", flush=True)
        status = service.call("provider.login", timeout=450)
        print("Signed in." if status.get("connected") else "Not signed in.")
        return 0 if status.get("connected") else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)

    def positive(text):
        value = int(text)
        if value < 1:
            raise argparse.ArgumentTypeError("use 1 or more")
        return value

    def add(name, function, help):
        command = commands.add_parser(name, help=help)
        command.set_defaults(function=function)
        return command

    for name, function, help in (
            ("run", run, "run the tasks and write a result"),
            ("prove", prove, "test every checker with the fixture provider")):
        command = add(name, function, help)
        command.add_argument("tasks", nargs="*", metavar="TASK", help="default: all")
        command.add_argument("--jobs", type=positive, default=1 if name == "run" else 4,
                             help="tasks at the same time")
        if name == "prove":
            command.set_defaults(repeat=1)
            continue
        command.add_argument("--output", type=Path, default=Path("eval-result.json"))
        command.add_argument("--repeat", type=positive, default=1, help="attempts per task")
        command.add_argument("--live", action="store_true",
                             help="use the ChatGPT plan instead of the sample solutions")
        command.add_argument("--no-keychain-ui", action="store_true",
                             help="check live plan access without a Keychain dialog before starting tasks")
        command.add_argument("--state", type=Path, help="folder of the live service")
        command.add_argument("--model")
        command.add_argument("--effort")
    command = add("compare", show, "compare two results")
    command.add_argument("before", type=Path)
    command.add_argument("after", type=Path)
    command.add_argument("--json", action="store_true")
    command = add("sign-in", sign_in, "sign in for live runs")
    command.add_argument("--state", type=Path, required=True)
    args = parser.parse_args()

    def leave(*_):
        raise KeyboardInterrupt
    # The service would outlive a closed terminal.
    for name in (signal.SIGHUP, signal.SIGTERM):
        signal.signal(name, leave)
    unknown = set(getattr(args, "tasks", [])) - set(names())
    if unknown:
        parser.error(f"unknown task: {', '.join(sorted(unknown))}")
    raise SystemExit(args.function(args))


if __name__ == "__main__":
    main()
