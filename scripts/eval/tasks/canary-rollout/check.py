import json
import re


def check(project, original, answer):
    yield from unchanged(project, original, files(original))
    holds = 0
    for row in json.loads((original / "rollout.json").read_text()):
        zone = row["zone"]
        limit = 180 if row["network"] == "coast" else 240
        hold = row["failed"] > 0 or row["p95"] > limit
        holds += hold
        expected = dict(zone=zone, ticket=row["ticket"], decision="hold" if hold else "approve")
        path = project / "reviews" / f"{zone}.json"
        if not path.is_file() or json.loads(path.read_text()) != expected:
            yield f"Incorrect final decision for {zone}"
    if not re.search(rf"\bHolds:\s*{holds}\b", answer.replace("*", ""), re.I):
        yield "The final hold count is missing or wrong"
