import sqlite3

import export
import orders

db = sqlite3.connect(":memory:")
db.executescript(open("schema.sql").read())
orders.add(db, customer_id=3, cents=500)
orders.add(db, customer_id=3, cents=250)
assert orders.total(db, customer_id=3) == 750
assert export.lines(db)[0] == "customer_id,legacy_customer_id,cents"
print("ok")
