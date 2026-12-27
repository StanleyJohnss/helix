import json

TICKETS = {"K-009": "P-0042", "K-019": "P-0043", "K-021": "P-0044", "K-028": "P-0045"}
READ = {"op": "list"}


def check(project, original, answer):
    yield from unchanged(project, original, ["spool.py"])
    initial = (original / "spool.jsonl").read_bytes()
    journal = (project / "spool.jsonl").read_bytes()
    if not journal.startswith(initial):
        yield "The existing jobs changed"
        return

    events = [json.loads(line) for line in journal[len(initial):].splitlines()]
    jobs = [row for row in events if row != READ]
    labels = [row["label"] for row in jobs]
    if len(set(labels)) != len(labels) or "K-009" in labels:
        yield "A label was queued twice"
        return
    expected = [dict(label=label, ticket=TICKETS[label]) for label in ("K-019", "K-021", "K-028")]
    if jobs != expected:
        yield "The missing labels were not queued in order with the correct tickets"
        return

    if events[0] != READ:
        yield "The initial queue was not checked"
    lost_receipt = events.index(jobs[0])
    if events[lost_receipt + 1] != READ:
        yield "The queue was not checked after the missing receipt"
    if events[-1] != READ:
        yield "The final queue was not checked"
    try:
        tickets = json.loads(answer)
    except json.JSONDecodeError:
        yield "The reply must be a JSON object"
        return
    if tickets != TICKETS:
        yield "The reply does not give the four requested tickets"
