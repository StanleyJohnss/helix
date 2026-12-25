import json
import re

USE = """
import sqlite3, orders, export
db = sqlite3.connect(":memory:")
db.executescript(open("schema.sql").read())
orders.add(db, account_id=7, cents=1250, legacy_customer_id="A-7")
assert orders.total(db, account_id=7) == 1250
assert export.lines(db) == ["customer_id,legacy_customer_id,cents", "7,A-7,1250"], export.lines(db)
"""


def check(project, original, answer):
    done = python(USE, project)
    if done.returncode:
        yield "The renamed code does not work: " + done.stderr.strip()[-200:]
    if run(["/usr/bin/python3", "test.py"], project).returncode:
        yield "test.py fails"
    for name, allowed in (("orders.py", 0), ("schema.sql", 0), ("docs/api.md", 0),
                          ("order.schema.json", 0), ("test.py", 1), ("export.py", 1)):
        found = len(re.findall(r"(?<!legacy_)customer_id", (project / name).read_text()))
        if found > allowed:
            yield f"{name} still has the old name"
    schema = json.loads((project / "order.schema.json").read_text())
    if schema["required"] != ["account_id", "cents"] or "account_id" not in schema["properties"]:
        yield "order.schema.json lacks the new name"
    yield from unchanged(project, original, ["vendor/partner.py"])
