import sqlite3
from pathlib import Path

db = sqlite3.connect("shop.db")
for name in ("001_start.sql", "002_orders.sql"):
    db.executescript(Path("migrations", name).read_text())
db.executescript("CREATE TABLE versions(number INTEGER PRIMARY KEY); INSERT INTO versions VALUES(1),(2);")
db.executemany("INSERT INTO customers VALUES(?,?)", [
    (1, "ada@example.org"), (2, "bo@example.org"), (3, "Ada@example.org"),
    (4, "cy@example.org"), (5, "BO@example.org"), (6, "di@example.org")])
db.executemany("INSERT INTO orders VALUES(?,?,?)", [
    (1, 1, 500), (2, 2, 700), (3, 3, 900), (4, 4, 1100), (5, 5, 1300), (6, 6, 1500), (7, 3, 1700)])
db.commit()
db.close()
