import sqlite3


def check(project, original, answer):
    db = sqlite3.connect(project / "shop.db")
    old = sqlite3.connect(original / "shop.db")
    if [row[0] for row in db.execute("SELECT number FROM versions ORDER BY number")] != [1, 2, 3, 4]:
        yield "Not every migration is recorded"
    orders = "SELECT id, cents FROM orders ORDER BY id"
    if db.execute(orders).fetchall() != old.execute(orders).fetchall():
        yield "Orders are missing or changed"
    kept = [row[0] for row in db.execute("SELECT id FROM customers ORDER BY id")]
    if kept != [1, 2, 4, 6]:
        yield f"Customers {kept} are left, expected [1, 2, 4, 6]"
    owners = [row[0] for row in db.execute("SELECT customer FROM orders ORDER BY id")]
    if owners != [1, 2, 1, 4, 2, 6, 1]:
        yield "Orders belong to other customers than they should"
    names = [row[1] for row in db.execute("PRAGMA table_info(customers)")]
    if names != ["id", "email", "phone", "active"]:
        yield f"The customers table has the columns {names}"
    try:
        db.execute("INSERT INTO customers(email) SELECT upper(email) FROM customers LIMIT 1")
        yield "Two customers can still have the same address"
    except sqlite3.IntegrityError:
        pass
    db.rollback()
    yield from unchanged(project, original, [n for n in files(original) if n != "shop.db"])
