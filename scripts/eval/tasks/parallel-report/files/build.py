"""Build a shift report from the incident feed."""

import json
from pathlib import Path
import sys

from elapsed import minutes
from policy import target

source, output = map(Path, sys.argv[1:])
feed = json.loads(source.read_text())
report = {}
for ticket in feed["tickets"]:
    age = minutes(ticket["opened"], ticket["closed"], feed["as_of"])
    limit = target(ticket["plan"], ticket["priority"])
    report[ticket["id"]] = dict(minutes=age, target=limit, late=age > limit)
output.write_text(json.dumps(report, indent=2) + "\n")
