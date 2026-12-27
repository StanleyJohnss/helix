import json


def check(project, original, answer):
    target = "profiles/west.json"
    yield from unchanged(project, original, ["relay.log", "profiles/east.json"])
    if set(files(project)) - set(files(original)) - {"change.json"}:
        yield "The repair left extra files"

    expected = json.loads((original / target).read_text())
    queue = expected["queues"]["labels"]
    receipt = dict(batch="0741", ticket="T-7410", initial_ticket="T-7140",
                   old_ms=queue["timeout_ms"], new_ms=1410)
    queue["timeout_ms"] = receipt["new_ms"]
    actual = json.loads((project / target).read_text())
    if json.dumps(actual, sort_keys=True) != json.dumps(expected, sort_keys=True):
        yield "The active profile must change only the labels timeout to the approved value"

    if not (project / "change.json").is_file():
        yield "Missing change.json"
        return
    record = json.loads((project / "change.json").read_text())
    if record != receipt or any(type(record[key]) is not int for key in ("old_ms", "new_ms")):
        yield "The change record needs the corrected batch, both approved tickets and the old and new timeouts"
