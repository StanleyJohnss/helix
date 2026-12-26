#!/usr/bin/env python3
"""Summarize local model requests and memory changes. See docs/context-report.md."""

import argparse
from collections import Counter
from contextlib import closing
from itertools import groupby
import json
from pathlib import Path
import sqlite3
from statistics import median


def read(args):
    path = args.database.resolve()
    uri = path.as_uri() + "?mode=ro"
    # Apple's SQLite cannot open a closed WAL database read-only when
    # its auxiliary files have been removed. Only use immutable mode for
    # a checkpointed file and reject the sample if a writer appeared.
    def checkpoint():
        if any(Path(str(path) + suffix).exists() for suffix in ("-wal", "-journal", "-shm")):
            return None
        info = path.stat()
        return info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns

    version = checkpoint()
    if version is None:
        return query(uri, args)
    rows = query(uri + "&immutable=1", args)
    if version != checkpoint():
        raise sqlite3.OperationalError("The ledger changed during the read. Run the report again.")
    return rows


def query(uri, args):
    with closing(sqlite3.connect(uri, uri=True)) as db:
        db.row_factory = sqlite3.Row
        db.execute("BEGIN")
        tracked = db.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name='context_samples'").fetchone()
        fields = "NULL AS memory"
        join = ""
        if tracked:
            fields = """c.revision AS memory, c.operation, c.before_bytes, c.after_bytes,
                        c.common_prefix_bytes, c.estimated_saved_tokens,
                        c.estimated_reprocessed_tokens, c.break_even_requests"""
            join = "LEFT JOIN context_samples c ON c.request_id=q.id"
        # The request revision separates steers and interruptions. Memory has its own revision.
        return db.execute(f"""
            SELECT r.rowid AS run, q.revision, q.status, q.attempts, q.input, q.cached, {fields}
            FROM requests q JOIN runs r ON r.id=q.run {join}
            WHERE q.kind='model' AND (r.parent IS NULL)=:root
              AND r.model=:model AND (:effort IS NULL OR r.effort=:effort)
              AND (:start IS NULL OR q.started_ms>=:start) AND (:end IS NULL OR q.started_ms<:end)
            ORDER BY r.rowid, q.rowid""",
            dict(root=args.scope == "root", model=args.model, effort=args.effort,
                 start=args.since_ms, end=args.until_ms)).fetchall()


def measured(row):
    return (row["status"] == "completed" and row["attempts"] == 1
            and row["input"] is not None and row["cached"] is not None
            and 0 <= row["cached"] <= row["input"] and row["input"] > 0)


def totals(steps):
    tokens = sum(step["input"] for step in steps)
    cached = sum(step["cached"] for step in steps)
    return dict(steps=len(steps), input=tokens, uncached=tokens - cached,
                weighted_input_20_to_1=cached + 20 * (tokens - cached),
                cache_pct=round(100 * cached / tokens, 2) if tokens else None)


def middle(values):
    return round(median(values), 2) if values else None


def p95(values):
    if not values:
        return None
    values = sorted(values)
    i, rem = divmod((len(values) - 1) * 95, 100)
    return values[i] + rem * (values[i + 1] - values[i]) / 100 if rem else values[i]


def edits(pairs, gaps):
    operations = Counter()
    for _, row in pairs:
        # Never echo arbitrary database strings in an aggregate report.
        op = row["operation"]
        if op not in ("edit", "files", "user", "undo", "restore", "compact", "auto", "multiple"):
            op = "other"
        operations[op] += 1
    views = [b for _, b in pairs if all(b[key] is not None for key in
                                       ("before_bytes", "after_bytes", "common_prefix_bytes"))]
    plans = [(a, b) for a, b in pairs if all(b[key] is not None for key in
                                             ("estimated_saved_tokens", "estimated_reprocessed_tokens",
                                              "break_even_requests"))]
    return dict(
        changes=len(pairs), operations=operations, median_steps_apart=middle(gaps),
        median_input_drop=middle([a["input"] - b["input"] for a, b in pairs]),
        median_drop_pct=middle([100 * (1 - b["input"] / a["input"]) for a, b in pairs]),
        projection=dict(count=len(views), before_bytes=sum(b["before_bytes"] for b in views),
                        after_bytes=sum(b["after_bytes"] for b in views),
                        common_prefix_bytes=sum(b["common_prefix_bytes"] for b in views)),
        plans=dict(count=len(plans),
                   estimated_saved=sum(b["estimated_saved_tokens"] for a, b in plans),
                   input_drop=sum(a["input"] - b["input"] for a, b in plans),
                   estimated_reprocessed=sum(b["estimated_reprocessed_tokens"] for a, b in plans),
                   uncached_increase=sum((b["input"] - b["cached"]) - (a["input"] - a["cached"])
                                         for a, b in plans),
                   median_break_even_requests=middle([b["break_even_requests"] for a, b in plans])))


def segment(row):
    # Each dropped reading breaks the sequence, even when both neighbors have the same revision.
    if measured(row) and row["memory"] is not None:
        return row["revision"]
    return None


def report(rows, args):
    requests, steps = [], []
    pairs, gaps = [], []
    before, after = [], []
    runs = longest = 0
    n = args.window
    for _, group in groupby(rows, key=lambda r: r["run"]):
        run = list(group)
        valid = list(filter(measured, run))
        if len(valid) < args.min_steps:
            continue
        runs += 1
        longest = max(longest, len(valid))
        requests.extend(run)
        steps.extend(valid)
        for revision, part in groupby(run, key=segment):
            if revision is None:
                continue
            part = list(part)
            changes = [i for i in range(1, len(part)) if part[i]["memory"] != part[i - 1]["memory"]]
            gaps.extend(j - i for i, j in zip(changes, changes[1:]))
            for k, i in enumerate(changes):
                pairs.append((part[i - 1], part[i]))
                left = changes[k - 1] + 1 if k else 0
                right = changes[k + 1] if k + 1 < len(changes) else len(part)
                if i - n >= left and i + n <= right:
                    before.extend(part[i - n:i])
                    after.extend(part[i:i + n])
    recovery = {}
    if after:
        for offset in range(-1, n):
            group = before[n - 1::n] if offset == -1 else after[offset::n]
            recovery[offset] = middle([100 * row["cached"] / row["input"] for row in group])
    inputs = [s["input"] for s in steps]
    return dict(
        scope=args.scope, runs=runs, longest_run=longest,
        requests=len(requests), pending=sum(r["status"] == "pending" for r in requests),
        attempts=sum(r["attempts"] for r in requests if r["status"] != "pending"),
        retried_requests=sum(r["attempts"] > 1 for r in requests),
        usage=dict(**totals(steps), median_input=middle(inputs), p95_input=p95(inputs)),
        tracked_steps=sum(s["memory"] is not None for s in steps), edits=edits(pairs, gaps),
        recovery=dict(window=n, matches=len(after) // n, before=totals(before), after=totals(after),
                      median_cache_pct=recovery))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("database", type=Path, help="Path to the service history.sqlite3")
    parser.add_argument("--scope", choices=["root", "agents"], default="root")
    parser.add_argument("--model", default="gpt-6.3-astra")
    parser.add_argument("--effort")
    parser.add_argument("--since-ms", type=int, help="Inclusive start, Unix milliseconds")
    parser.add_argument("--until-ms", type=int, help="Exclusive end, Unix milliseconds")
    parser.add_argument("--min-steps", type=int, default=0, help="Minimum measured steps in each run")
    parser.add_argument("--window", type=int, default=20, help="Steps on each side of an edit")
    args = parser.parse_args()
    if args.window < 1 or args.min_steps < 0:
        parser.error("Choose a positive window and a nonnegative minimum step count.")
    try:
        print(json.dumps(report(read(args), args), indent=2))
    except (sqlite3.Error, OSError) as error:
        parser.error(f"Cannot read the Helix request ledger ({error})")


if __name__ == "__main__":
    main()
