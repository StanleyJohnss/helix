def lines(db):
    rows = db.execute("SELECT customer_id, legacy_customer_id, cents FROM orders ORDER BY id")
    return ["customer_id,legacy_customer_id,cents"] + [",".join(map(str, row)) for row in rows]
