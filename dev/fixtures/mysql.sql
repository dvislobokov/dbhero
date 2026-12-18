-- Run only in an empty, dedicated integration test database.
CREATE TABLE customers(id int PRIMARY KEY, label varchar(120) NOT NULL COMMENT 'Customer label', city varchar(100) DEFAULT 'P', payload JSON, raw varbinary(8), INDEX idx_customers_label(label));
CREATE TABLE orders(id int PRIMARY KEY, customer_id int, amount decimal(12,2), FOREIGN KEY(customer_id) REFERENCES customers(id));
CREATE TABLE parents(x int, y varchar(32), PRIMARY KEY (x,y));
CREATE TABLE children(x int, y varchar(32), FOREIGN KEY(x,y) REFERENCES parents(x,y));
INSERT INTO parents VALUES(1,'x'),(2,'x');
INSERT INTO children VALUES(2,'x');
CREATE VIEW customer_names AS SELECT id,label FROM customers;
CREATE PROCEDURE qa_list() SELECT id FROM customers;
CREATE FUNCTION qa_inc(n int) RETURNS int DETERMINISTIC RETURN n+1;
INSERT INTO customers SELECT n,concat('user ',n),IF(n%2=0,'Even','Odd'), JSON_OBJECT('id',n),UNHEX('0001ff') FROM (
  SELECT a.n+10*b.n+100*c.n+1000*d.n+1 AS n FROM
    (SELECT 0 n UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT 7 UNION ALL SELECT 8 UNION ALL SELECT 9) a
    CROSS JOIN (SELECT 0 n UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT 7 UNION ALL SELECT 8 UNION ALL SELECT 9) b
    CROSS JOIN (SELECT 0 n UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT 7 UNION ALL SELECT 8 UNION ALL SELECT 9) c
    CROSS JOIN (SELECT 0 n UNION ALL SELECT 1) d
) numbers WHERE n<=1205;
INSERT INTO orders SELECT id,id,12.30 FROM customers;

CREATE TABLE qa_edits(id int, tag varchar(12), label varchar(160) NOT NULL, note varchar(80) DEFAULT 'new', raw varbinary(8), next_id int GENERATED ALWAYS AS (id+1) STORED, PRIMARY KEY(id,tag)) ENGINE=InnoDB;
INSERT INTO qa_edits(id,tag,label,raw) VALUES (1,'a','first',X'00ff'),(1,'b','second',NULL),(2,'b','third',NULL);

CREATE TABLE qa_documents(
  id int PRIMARY KEY, payload JSON,
  state enum('draft','a,b','it''s','','NULL','готов','C:\\path','line\nend') DEFAULT 'draft'
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;
INSERT INTO qa_documents(id,payload) VALUES(1,'{"items":[{"id":42}]}');
CREATE TABLE qa_keyless(id int AUTO_INCREMENT, sample JSON, KEY by_id(id)) ENGINE=InnoDB;
CREATE TABLE qa_duplicates(label varchar(100), note varchar(100)) ENGINE=InnoDB;
INSERT INTO qa_duplicates VALUES ('same',NULL), ('same',NULL);
