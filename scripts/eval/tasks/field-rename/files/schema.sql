CREATE TABLE orders(
    id INTEGER PRIMARY KEY,
    customer_id INTEGER NOT NULL,
    legacy_customer_id TEXT,
    cents INTEGER NOT NULL
);
CREATE INDEX orders_customer ON orders(customer_id);
