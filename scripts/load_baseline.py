"""Compare fixture measurements without changing the scripts' JSON lines."""

from collections import defaultdict
import json
import math
from pathlib import Path
import statistics
import sys


def parse_args(parser):
    files = parser.add_mutually_exclusive_group()
    files.add_argument("--save-baseline", type=Path, metavar="FILE",
                       help="write a JSON baseline after a successful run")
    files.add_argument("--baseline", type=Path, metavar="FILE",
                       help="compare with a saved baseline on stderr")
    parser.add_argument("--check-thresholds", action="store_true",
                        help="fail if a measurement exceeds its baseline budget (see docs/load.md)")
    args = parser.parse_args()
    if args.check_thresholds and not args.baseline:
        parser.error("--check-thresholds requires --baseline FILE")
    return args


# All summaries in these scripts report milliseconds. Single timings, including
# cancellation measured by polling, need more slack than a median or mean.
def allowance(field):
    if field in ("median", "median_ms", "cpu_ms"):
        return 5
    if field.endswith("_ms"):
        return 100
    if field.endswith("_s"):
        return 0.1
    if field.endswith("_mib"):
        return 4
    return {"bytes": 1024, "wakeups_per_min": 10, "cpu_ms_per_min": 100,
            "energy_mj_per_min": 100}.get(field)


def validate(metrics):
    if not isinstance(metrics, dict) or not metrics:
        raise SystemExit("Expected a nonempty JSON object of baseline metrics")
    for key, value in metrics.items():
        if type(value) not in (int, float) or not math.isfinite(value) or value < 0:
            raise SystemExit(f"Invalid measurement for {key}: expected a finite nonnegative number")


class Baseline:
    def __init__(self, args, script, **workload):
        self.args = args
        self.workload = dict(script=script, **workload)
        self.samples = defaultdict(list)
        if args.baseline:
            try:
                saved = json.loads(args.baseline.read_text())
            except (OSError, ValueError) as error:
                raise SystemExit(f"Cannot read baseline {args.baseline}: {error}") from error
            if not isinstance(saved, dict) or saved.get("workload") != self.workload:
                raise SystemExit(f"Different baseline workload. Expected {self.workload}")
            self.previous = saved.get("metrics")
            validate(self.previous)

    def record(self, group, result):
        if not (self.args.save_baseline or self.args.baseline):
            return
        for field, value in result.items():
            key = f"{group}.{field}"
            if isinstance(value, dict):
                self.record(key, value)
            elif allowance(field) is not None:
                self.samples[key].append(value)

    def finish(self):
        if not (self.args.save_baseline or self.args.baseline):
            return
        metrics = {key: statistics.median(values) for key, values in self.samples.items()}
        validate(metrics)
        if self.args.save_baseline:
            data = dict(workload=self.workload, metrics=metrics)
            try:
                self.args.save_baseline.write_text(json.dumps(data, indent=2, sort_keys=True) + "\n")
            except OSError as error:
                raise SystemExit(f"Cannot write baseline {self.args.save_baseline}: {error}") from error
            return
        changed = metrics.keys() ^ self.previous.keys()
        if changed:
            raise SystemExit("Baseline metrics differ: " + ", ".join(sorted(changed)))
        failures = 0
        for key, now in sorted(metrics.items()):
            before = self.previous[key]
            limit = before + max(before * 0.5, allowance(key.rsplit(".", 1)[-1]))
            exceeded = now > limit and not math.isclose(now, limit)
            failures += exceeded
            print(f"{key}: {before:g} -> {now:g} (limit {limit:g})"
                  + (" OVER" if exceeded else ""), file=sys.stderr)
        print(f"{failures} of {len(metrics)} metrics over budget", file=sys.stderr)
        if failures and self.args.check_thresholds:
            raise SystemExit(1)
