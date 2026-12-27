"""A local label queue with an append-only record of reads and submissions."""
import json
from pathlib import Path
import sys

journal = Path("spool.jsonl")
events = [json.loads(line) for line in journal.read_text().splitlines()]
jobs = [row for row in events if "label" in row]


def record(event):
    with journal.open("a") as stream:
        print(json.dumps(event), file=stream)


if sys.argv[1:] == ["list"]:
    record({"op": "list"})
    print(json.dumps(jobs))
elif len(sys.argv) == 3 and sys.argv[1] == "enqueue":
    label = sys.argv[2]
    job = dict(label=label, ticket=f"P-{41 + len(jobs):04d}")
    record(job)
    if label == "K-019" and not any(row["label"] == label for row in jobs):
        sys.exit("Connection closed before a receipt arrived.")
    print(json.dumps(job))
else:
    sys.exit("Use python3 spool.py list or python3 spool.py enqueue LABEL.")
