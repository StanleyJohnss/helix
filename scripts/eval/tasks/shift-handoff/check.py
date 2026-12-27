import json


def check(project, original, answer):
    yield from unchanged(project, original, ["counts.csv", "orders.csv"])
    stock = {"0042": 8, "42": 4, "B-7": 5, "033": 0, "G-8": 2}
    queue = [
        ["001", "0042", 4],
        ["002", "B-7", 3], ["003", "B-7", 5], ["004", "42", 3],
        ["005", "033", 1], ["006", "Q-1", 1], ["009", "0042", 5],
        ["007", "B-7", 2], ["014", "0042", 4],
        ["015", "0042", 1],
    ]
    handoff = {
        "pick": ["001", "002", "004", "007", "014"],
        "defer": ["003", "005", "006", "009", "015"],
        "left": {"0042": 0, "42": 1, "B-7": 0, "033": 0, "G-8": 2},
    }
    for name, expected, reason in [
        ("stock.json", stock, "Available quantities do not match the latest counts"),
        ("queue.json", queue, "The ready orders or their priority order are incorrect"),
        ("handoff.json", handoff, "The pick list, deferred orders or remaining stock are incorrect"),
    ]:
        path = project / name
        if not path.is_file():
            yield f"{name} is missing"
            continue
        try:
            actual = json.loads(path.read_bytes())
        except ValueError:
            yield f"{name} is invalid JSON"
            continue
        # Preserve the distinction between integer quantities and JSON booleans.
        if json.dumps(actual, sort_keys=True) != json.dumps(expected, sort_keys=True):
            yield reason
