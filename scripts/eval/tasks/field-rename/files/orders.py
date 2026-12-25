def add(db, customer_id, cents, legacy_customer_id=None):
    db.execute("INSERT INTO orders(customer_id, legacy_customer_id, cents) VALUES(?,?,?)",
               (customer_id, legacy_customer_id, cents))


def total(db, customer_id):
    query = "SELECT coalesce(sum(cents), 0) FROM orders WHERE customer_id=?"
    return db.execute(query, (customer_id,)).fetchone()[0]
