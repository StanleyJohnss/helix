ALTER TABLE customers ADD COLUMN phone TEXT;
CREATE UNIQUE INDEX customers_email ON customers(lower(email));
