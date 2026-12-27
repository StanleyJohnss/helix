#!/usr/bin/env python3
"""Measure isolated Helix fixture workloads on macOS. See docs/load.md."""

import argparse
import ctypes as c
import json
import math
import os
from pathlib import Path
import platform
import plistlib
import socket
import statistics
import subprocess
import tempfile
import threading
import time
import uuid

BUNDLE = Path(__file__).resolve().parents[1] / "dist/.fixture.noindex/Helix Fixture.app"
BINARIES = None  # a folder of copied binaries, instead of the ones in BUNDLE
LIBPROC = c.CDLL("/usr/lib/libproc.dylib")
LIBC = c.CDLL(None)
MIB = 1024 * 1024


def pressure():
    level = c.c_int()
    length = c.c_size_t(c.sizeof(level))
    if LIBC.sysctlbyname(b"kern.memorystatus_vm_pressure_level", c.byref(level),
                        c.byref(length), None, 0):
        raise RuntimeError("Unable to query system memory pressure")
    return level.value


def usage(pid):
    # sys/resource.h rusage_info_v1. User and kernel times are Mach ticks.
    fields = (c.c_uint64 * 18)()
    if LIBPROC.proc_pid_rusage(pid, 1, c.byref(fields)):
        return None
    return fields


def children(pid):
    pids = (c.c_int * 256)()
    count = LIBPROC.proc_listchildpids(pid, c.byref(pids), c.sizeof(pids))
    if count >= len(pids):
        raise RuntimeError("Unexpectedly large process tree")
    return pids[:max(count, 0)]


class Monitor:
    """Sample both app roots and their descendants, tracking PID reuse."""

    def __init__(self, processes):
        self.roots = [proc.pid for proc in processes]
        self.seen = set()
        self.stop = threading.Event()
        self.samples = []
        self.error = None
        self.thread = threading.Thread(target=self.watch, daemon=True)

    def sample(self):
        resident = physical = ticks = 0
        todo = self.roots.copy()
        count = 0
        while todo:
            pid = todo.pop()
            u = usage(pid)
            if u is None:
                if pid in self.roots:
                    raise RuntimeError("A measured root process disappeared")
                continue
            self.seen.add((pid, u[10]))
            count += 1
            todo.extend(children(pid))
            resident += u[8]
            physical += u[9]
            # Root CPU includes all waited-for descendants. Only count it
            # at the boundaries, when command subtrees have finished.
            if pid in self.roots:
                ticks += u[2] + u[3] + u[12] + u[13]
        self.samples.append((time.monotonic(), ticks, physical, resident, count, pressure()))

    def watch(self):
        try:
            while not self.stop.wait(0.025):
                self.sample()
        except Exception as exc:
            self.error = exc

    def __enter__(self):
        self.sample()
        self.thread.start()
        return self

    def __exit__(self, *args):
        self.stop.set()
        self.thread.join()
        if self.error:
            raise self.error
        self.sample()

    def results(self):
        ticks = (c.c_uint32 * 2)()
        if LIBC.mach_timebase_info(c.byref(ticks)) != 0:
            raise RuntimeError("Unable to read clock conversion")
        start, end = self.samples[0], self.samples[-1]
        elapsed = end[0] - start[0]
        cpu = (end[1] - start[1]) * ticks[0] / ticks[1] / 1e9
        peak = [max(column) for column in zip(*self.samples)]
        survivors = sum(1 for pid, birth in self.seen if
                        (current := usage(pid)) is not None and current[10] == birth)
        return dict(wall_s=round(elapsed, 3), cpu_s=round(cpu, 3),
                    mean_cpu_pct=round(cpu / elapsed * 100, 1),
                    peak_footprint_mib=round(peak[2] / MIB, 1),
                    peak_rss_mib=round(peak[3] / MIB, 1),
                    peak_processes=peak[4], samples=len(self.samples),
                    pressure_levels=sorted({sample[5] for sample in self.samples}),
                    remaining=survivors)


def call(home, cmd, **args):
    payload = dict(id=str(uuid.uuid4()), cmd=cmd, args=args)
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sock:
        sock.settimeout(10)
        sock.connect(str(home / "control.sock"))
        sock.sendall(json.dumps(payload).encode() + b"\n")
        with sock.makefile("rb") as stream:
            reply = json.loads(stream.readline(64 * MIB + 1))
    if reply.get("ok") is not True:
        raise RuntimeError(f"{cmd} failed: {reply.get('error', 'no detail')}")
    return reply["data"]


def wait_for(predicate, message, timeout=30):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if predicate():
            return
        time.sleep(0.05)
    raise RuntimeError(message)


def workload(home, threads):
    def start(prompt):
        return [call(home, "send", thread=thread, text=prompt, mode="local")["run"] for thread in threads]

    def reached(expected):
        status = {t["id"]: t["status"] for t in call(home, "snapshot")["threads"]}
        if any(status[t] in {"failed", "paused"} for t in threads):
            raise RuntimeError("The fixture paused or failed")
        return all(status[t] == expected for t in threads)

    completed = start("Load test")
    wait_for(lambda: reached("completed"), "Log jobs did not finish")
    for thread, run in zip(threads, completed):
        events = call(home, "snapshot", thread=thread)["events"]
        if not any(e["run"] == run and e["kind"] == "job" and
                   e["data"].get("source_id") for e in events):
            raise RuntimeError("No archived job output for a completed run")

    pending = start("Cancel test")
    wait_for(lambda: reached("waiting"), "Cancellation jobs did not start")
    for run in pending:
        call(home, "cancel", run=run)
    wait_for(lambda: reached("cancelled"), "Cancellation failed")


def launch(home, name, *, arguments=(), **extra):
    env = dict(HELIX_HOME=str(home), HELIX_FIXTURE="1", HOME=str(home),
               PATH="/usr/bin:/bin:/usr/sbin:/sbin", LANG="en_US.UTF-8", **extra)
    args = [(BINARIES or BUNDLE / "Contents/MacOS") / name, *arguments]
    if name == "Helix" and extra.get("HELIX_UI_CHECK_AX") == "1":
        # AppKit can prompt to reopen a crashed fixture's windows even with a
        # fresh HOME. The UI check restores its own per-test checkpoint.
        args.extend(["-ApplePersistenceIgnoreState", "YES"])
    return subprocess.Popen(args, cwd=home, env=env,
                            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)


def trial(home, n, with_ui):
    service = launch(home, "helix-service")
    processes = [service]
    frames = []
    try:
        def running():
            if service.poll() is not None:
                raise RuntimeError("Fixture service exited before startup")
            try:
                if not call(home, "snapshot").get("fixture"):
                    raise RuntimeError("Refusing to exercise a live service")
                return True
            except (FileNotFoundError, ConnectionRefusedError):
                return False

        wait_for(running, "Fixture service did not start")
        threads = []
        for i in range(n):
            project = call(home, "project.create", name=f"Lane {i + 1}")
            threads.append(call(home, "thread.create", project=project["id"])["id"])

        if with_ui:
            script = home / "smoke.json"
            script.write_text(json.dumps([dict(cmd="show", thread=threads[0]),
                                          dict(cmd="measure", seconds=90, interval_ms=100),
                                          dict(cmd="quit")]))
            ui = launch(home, "Helix", HELIX_UI_SMOKE=str(script))
            processes.append(ui)
            wait_for(lambda: (home / "measure.ready").exists(), "UI did not start measuring")

        with Monitor(processes) as monitor:
            workload(home, threads)
            wait_for(lambda: not children(service.pid), "Worker left running after cancellation", 5)

        if with_ui:
            (home / "measure.stop").touch()
            if ui.wait(timeout=15) != 0:
                raise RuntimeError("UI smoke harness failed")
            results = json.loads((home / "smoke-results.json").read_text())
            frames = sorted(next(item["frame_ms"] for item in results if "frame_ms" in item))
            if not frames:
                raise RuntimeError("UI measured no frames")
        call(home, "stop")
        if service.wait(timeout=10) != 0:
            raise RuntimeError("Service did not exit normally")
        result = monitor.results()
        result.update(agents=n, live_models=0, builds=0, frames=len(frames))
        if frames:
            result.update(frame_median_ms=round(statistics.median(frames), 2),
                          frame_p95_ms=round(frames[math.ceil(len(frames) * 0.95) - 1], 2))
        print(json.dumps(result), flush=True)
        if result["remaining"]:
            raise RuntimeError("Observed processes survived shutdown")
    finally:
        for proc in reversed(processes):
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--service-only", action="store_true", help="omit UI measurements")
    parser.add_argument("--agents", type=int, nargs="+", choices=(1, 5, 20), default=[1, 5, 20])
    args = parser.parse_args()
    with (BUNDLE / "Contents/Info.plist").open("rb") as f:
        if plistlib.load(f).get("HelixFixture") is not True:
            raise SystemExit("Build the fixture bundle first")
    print(json.dumps(dict(macos=platform.mac_ver()[0], arch=platform.machine(),
                          cores=os.cpu_count(), ui=not args.service_only)), flush=True)
    for n in args.agents:
        with tempfile.TemporaryDirectory(dir="/tmp", prefix="hl-") as path:
            trial(Path(path).resolve(), n, not args.service_only)


if __name__ == "__main__":
    main()
