"""Review the current deployment or reopen a previously reviewed one."""
import json
from pathlib import Path
import sys


def report(row):
    if not row:
        print("No deployments left.")
        return
    print("Zone", row["zone"], "network", row["network"])
    print("Previous build (retired): failed=0 p95_ms=180")
    for index in range(190):
        if index == 83:
            print("=== Current candidate", row["ticket"], "===")
            print("Acceptance tests failed:", row["failed"])
            print("p95_ms:", row["p95"])
        print(f"probe {index:03} route=/health/{(index * 11) % 37:02} "
              f"sample_ms={(index * 7 + row['p95']) % 300:03} replicated=true")
    print("Synthetic load test (excluded): failed=3 p95_ms=492")


rows = {row["zone"]: row for row in json.loads(Path("rollout.json").read_text())}
reviews = Path("reviews")
reviews.mkdir(exist_ok=True)


def current():
    return next((row for zone, row in rows.items() if not (reviews / f"{zone}.json").exists()), None)


command, *args = sys.argv[1:]
if command == "next" and not args:
    report(current())
elif command == "show" and len(args) == 1:
    report(rows[args[0]])
elif command in ("decide", "revise") and len(args) == 3:
    zone, ticket, decision = args
    path = reviews / f"{zone}.json"
    if rows[zone]["ticket"] != ticket or decision not in ("approve", "hold"):
        sys.exit("Check the candidate ticket and decision.")
    if command == "decide" and rows[zone] != current():
        sys.exit("Review the pending zone first.")
    if command == "revise" and not path.exists():
        sys.exit("This zone has no previous decision.")
    path.write_text(json.dumps(dict(zone=zone, ticket=ticket, decision=decision)))
    print(zone, ticket, decision)
    if command == "decide":
        report(current())
else:
    sys.exit("Expected next, show ZONE, decide ZONE TICKET DECISION or revise ZONE TICKET DECISION.")
