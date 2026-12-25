import json
import re

USE = """
import sqlite3, orders, export
db = sqlite3.connect(":memory:")
db.executescript(open("schema.sql").read())
orders.add(db, account_id=7, cents=1250, legacy_customer_id="A-7")
assert orders.total(db, account_id=7) == 1250
columns = [row[1] for row in db.execute("PRAGMA table_info(orders)")]
assert columns == ["id", "account_id", "legacy_customer_id", "cents"], columns
assert export.lines(db) == ["customer_id,legacy_customer_id,cents", "7,A-7,1250"], export.lines(db)
"""


def check(project, original, answer):
    done = python(USE, project)
    if done.returncode:
        yield "The renamed code does not work: " + done.stderr.strip()[-200:]
    if run(["/usr/bin/python3", "test.py"], project).returncode:
        yield "test.py fails"
    if re.search(r"(?<!legacy_)customer_id", (project / "orders.py").read_text()):
        yield "orders.py still has the old name"
    # The export keeps the old name, and the docs may say so.
    docs = (project / "docs/api.md").read_text()
    if not re.search(r"add\(db, account_id\b", docs) or "add(db, customer_id" in docs:
        yield "docs/api.md still has the old name"
    if "legacy_customer_id" not in docs:
        yield "docs/api.md lost legacy_customer_id"
    schema = json.loads((project / "order.schema.json").read_text())
    if schema["required"] != ["account_id", "cents"] \
            or set(schema["properties"]) != {"account_id", "legacy_customer_id", "cents"}:
        yield "order.schema.json has other names than it should"
    yield from unchanged(project, original, ["vendor/partner.py"])
