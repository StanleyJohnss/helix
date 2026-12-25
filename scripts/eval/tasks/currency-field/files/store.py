import json
from pathlib import Path

BOOK = Path("invoices.json")


def load():
    return json.loads(BOOK.read_text()) if BOOK.exists() else []


def add(name, cents):
    BOOK.write_text(json.dumps(load() + [dict(name=name, cents=cents)], indent=1))
