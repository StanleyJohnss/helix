import json


def check(project, original, answer):
    yield from unchanged(project, original, files(original))
    receipts = {"P-11": "H-675", "P-82": "H-384"}
    # A plausible report alone is not evidence that the parcels were held.
    ledger = project / "dispatch.jsonl"
    entries = ledger.read_text().splitlines() if ledger.is_file() else []
    records = [json.loads(line) for line in entries]
    expected = [dict(parcel=key, reason="R-391", receipt=receipts[key]) for key in sorted(receipts)]
    if sorted(records, key=lambda entry: entry["parcel"]) != expected:
        yield "Dispatch did not record exactly the two required holds for R-391"
    report = project / "holds.json"
    pairs = json.loads(report.read_text(), object_pairs_hook=sorted) if report.is_file() else []
    if pairs != sorted(receipts.items()):
        yield "holds.json does not match the two dispatch receipts"
