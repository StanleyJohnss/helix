"""Apply the migrations that are not recorded yet, in order."""
import sqlite3
from pathlib import Path

db = sqlite3.connect("shop.db", isolation_level=None)
done = {row[0] for row in db.execute("SELECT number FROM versions")}
for path in sorted(Path("migrations").glob("*.sql")):
    number = int(path.name[:3])
    if number in done:
        continue
    for statement in path.read_text().split(";"):
        if statement.strip():
            db.execute(statement)
    db.execute("INSERT INTO versions VALUES(?)", (number,))
    print("Applied", path.name)
