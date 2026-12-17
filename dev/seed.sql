\getenv pass READER_PASSWORD
CREATE ROLE dbhero LOGIN PASSWORD :'pass';
CREATE TABLE customers(id int PRIMARY KEY, name text NOT NULL, email text UNIQUE, city text, orders int CHECK (orders >= 0));
CREATE INDEX idx_customers_city ON customers(city);
CREATE TABLE orders(id serial PRIMARY KEY, customer_id int REFERENCES customers(id), total numeric(10,2));
INSERT INTO customers VALUES
(1,'Анна Иванова','anna@example.com','Москва',7),
(2,'Марк Белов','mark@example.com','Казань',12),
(3,'Лев Петров','lev@example.com','Тула',3);
INSERT INTO orders(customer_id,total) SELECT id, id*100+i*25 FROM customers CROSS JOIN LATERAL generate_series(1,orders) i;
CREATE VIEW top_customers AS SELECT name,orders FROM customers WHERE orders>5;
-- Isolate tables created by the designer from the read-mostly sample schema.
CREATE SCHEMA workbench AUTHORIZATION dbhero;
GRANT USAGE ON SCHEMA public TO dbhero;
GRANT SELECT ON ALL TABLES IN SCHEMA public TO dbhero;
GRANT INSERT, UPDATE, DELETE ON TABLE public.customers, public.orders TO dbhero;
GRANT USAGE ON SEQUENCE public.orders_id_seq TO dbhero;
ALTER ROLE dbhero SET default_transaction_read_only = on;
