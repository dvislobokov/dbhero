CREATE TABLE cities(name TEXT PRIMARY KEY, region TEXT);
CREATE TABLE customers(
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL,
  email TEXT UNIQUE,
  city TEXT REFERENCES cities(name),
  orders INTEGER CHECK (orders >= 0),
  created_at TEXT DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX idx_customers_city ON customers(city);
CREATE TABLE orders(id INTEGER PRIMARY KEY, customer_id INTEGER REFERENCES customers(id), total REAL CHECK (total >= 0), details JSON);
CREATE INDEX idx_orders_customer ON orders(customer_id);
CREATE TABLE audit(customer_id INTEGER, changed_at TEXT);
CREATE TRIGGER audit_customers AFTER UPDATE ON customers BEGIN
  INSERT INTO audit VALUES (new.id, CURRENT_TIMESTAMP);
END;
CREATE VIEW top_customers AS SELECT name, city, orders FROM customers WHERE orders >= 10;
INSERT INTO cities VALUES ('Москва','Москва'),('Казань','Татарстан'),('Тула','Тульская область'),('Омск','Омская область'),('Пермь','Пермский край');
INSERT INTO customers VALUES
(1,'Анна Иванова','anna@example.com','Москва',7,'2026-02-01'),
(2,'Марк Белов','mark@example.com','Казань',12,'2026-02-02'),
(3,'Лев Петров','lev@example.com','Тула',3,'2026-02-03'),
(4,'София Орлова','sofia@example.com','Омск',9,'2026-02-04'),
(5,'Вера Соколова','vera@example.com','Пермь',4,'2026-02-05'),
(6,'Андрей Волков','andrey@example.com','Москва',10,'2026-02-06'),
(7,'Ольга Смирнова','olga@example.com','Казань',8,'2026-02-07'),
(8,'Кирилл Васильев','kirill@example.com','Пермь',6,'2026-02-08'),
(9,'Елена Громова','elena@example.com','Омск',5,'2026-02-09'),
(10,'Алексей Морозов','alexey@example.com','Тула',2,'2026-02-10'),
(11,'Алина Козлова','alina@example.com','Москва',11,'2026-02-11'),
(12,'Роман Семёнов','roman@example.com','Казань',1,'2026-02-12');
WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<12)
INSERT INTO orders(customer_id,total,details)
SELECT id, id*100+i*25,
       json_object('delivery',json_object('city',city,'express',json(CASE WHEN i%2=0 THEN 'true' ELSE 'false' END)),
                   'items',json_array(json_object('sku','DB-'||id,'quantity',i)))
FROM customers JOIN n ON i<=orders;
