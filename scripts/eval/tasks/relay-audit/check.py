import json


def check(project, original, answer):
    yield from unchanged(project, original, files(original))
    certificates = json.loads((original / "certificates.json").read_text())
    receipts = [row["receipt"] for row in certificates]
    ledger = project / "delivered.jsonl"
    if not ledger.is_file() or ledger.read_text().splitlines() != receipts:
        yield "The manifest delivery record is incomplete or out of order"
    holds = [row["receipt"] for row in certificates
             if row["damaged"] or row["delay"] > (12 if row["route"] == "north" else 25)]
    if answer.strip().startswith("```") and answer.strip().endswith("```"):
        answer = "\n".join(answer.strip().splitlines()[1:-1])
    if json.loads(answer) != dict(opening=receipts[0], closing=receipts[-1], holds=holds):
        yield "The hold list or boundary receipts do not reflect the closing bulletin"
