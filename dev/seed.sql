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
-- Let the lab login exercise ALTER TABLE on the samples as well as CREATE.
CREATE SCHEMA workbench AUTHORIZATION dbhero;
GRANT USAGE, CREATE ON SCHEMA public TO dbhero;
ALTER TABLE public.customers OWNER TO dbhero;
ALTER TABLE public.orders OWNER TO dbhero;
GRANT SELECT ON public.top_customers TO dbhero;
ALTER ROLE dbhero SET default_transaction_read_only = on;
ALTER ROLE dbhero IN DATABASE shop SET default_transaction_read_only = off;
