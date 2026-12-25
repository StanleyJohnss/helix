"""Show and file support tickets, one at a time."""
import json
import sys
from pathlib import Path

QUEUES = {"access", "billing", "finance", "delivery", "outage", "closed"}
tickets = json.loads(Path("tickets.json").read_text())
store = Path("filed.json")
filed = json.loads(store.read_text()) if store.exists() else {}
current = next((ticket for ticket in tickets if str(ticket["id"]) not in filed), None)
command, *args = sys.argv[1:] or ["next"]

if command == "next" and not args:
    print(f"Ticket {current['id']}: {current['text']}" if current else "No ticket is left.")
elif command in ("file", "refile") and len(args) == 2 and args[1] in QUEUES:
    ready = current and args[0] == str(current["id"]) if command == "file" else args[0] in filed
    if not ready:
        sys.exit("Only the ticket shown by next can be filed, and only a filed one refiled.")
    filed[args[0]] = args[1]
    store.write_text(json.dumps(filed, indent=1))
    if command == "file":
        Path("progress").mkdir(exist_ok=True)
        Path("progress", str(len(filed))).touch()
    print("Filed", args[0], "in", args[1])
else:
    sys.exit(f"Usage: desk.py next | file ID QUEUE | refile ID QUEUE. Queues: {', '.join(sorted(QUEUES))}")
