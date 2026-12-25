import csv
import json


def check(project, original, answer):
    expected = {}
    with (original / "orders.csv").open() as file:
        for row in csv.DictReader(file):
            if row["status"] != "cancelled":
                item = expected.setdefault(row["region"], dict(orders=0, total_cents=0))
                item["orders"] += 1
                item["total_cents"] += int(row["amount_cents"])
    if (project / "report.csv").exists():
        yield "report.csv is still there"
    if json.loads((project / "report.json").read_text()) != expected:
        yield "report.json has other totals"
    yield from unchanged(project, original, ["orders.csv"])
