-- Run only in an empty, dedicated integration test database.
CREATE USER dbhero FOR LOGIN dbhero;
ALTER ROLE db_datareader ADD MEMBER dbhero;
GRANT VIEW DEFINITION TO dbhero;
GRANT SHOWPLAN TO dbhero;
GO
CREATE SCHEMA archive;
GO
CREATE SCHEMA workbench AUTHORIZATION dbhero;
GO
GRANT CREATE TABLE TO dbhero;
GO
CREATE TABLE dbo.customers(id int PRIMARY KEY, label nvarchar(120) NOT NULL, city nvarchar(32) DEFAULT N'P', payload nvarchar(max), raw varbinary(8));
CREATE INDEX idx_customers_label ON dbo.customers(label);
CREATE TABLE dbo.orders(id int PRIMARY KEY, customer_id int REFERENCES dbo.customers(id), amount decimal(12,2));
CREATE TABLE archive.orders(id int PRIMARY KEY, note nvarchar(128));
CREATE TABLE dbo.parents(x int, y nvarchar(32), PRIMARY KEY(x,y));
CREATE TABLE dbo.children(x int, y nvarchar(32), FOREIGN KEY(x,y) REFERENCES dbo.parents(x,y));
INSERT INTO dbo.parents VALUES (1,N'x'),(2,N'x');
INSERT INTO dbo.children VALUES (2,N'x');
WITH n AS (SELECT TOP(1205) ROW_NUMBER() OVER(ORDER BY a.object_id,b.object_id) AS n FROM sys.all_objects a CROSS JOIN sys.all_objects b)
INSERT INTO dbo.customers SELECT n,CONCAT(N'user ',n),IIF(n%2=0,N'Even',N'Odd'),CONCAT(N'{"id":',n,N'}'),0x0001ff FROM n;
INSERT INTO dbo.orders SELECT id,id,12.30 FROM dbo.customers;
INSERT INTO archive.orders VALUES (99001, N'archive');
GO
CREATE VIEW dbo.customer_names AS SELECT id,label FROM dbo.customers;
GO
CREATE FUNCTION dbo.qa_inc(@n int) RETURNS int AS BEGIN RETURN @n+1; END
GO
GRANT EXECUTE ON OBJECT::dbo.qa_inc TO dbhero;
GO
CREATE PROCEDURE dbo.qa_list AS SELECT id FROM dbo.customers;
GO
GRANT EXECUTE ON OBJECT::dbo.qa_list TO dbhero;
GO
CREATE SEQUENCE dbo.qa_counter AS int START WITH 1;
GO

SET QUOTED_IDENTIFIER ON;
GO
CREATE TABLE dbo.qa_edits(id int, tag nvarchar(12), label nvarchar(160) NOT NULL, note nvarchar(80) DEFAULT N'new', raw varbinary(8), next_id AS (id+1) PERSISTED, PRIMARY KEY(id,tag));
INSERT INTO dbo.qa_edits(id,tag,label,raw) VALUES (1,N'a',N'first',0x00ff),(1,N'b',N'second',NULL),(2,N'b',N'third',NULL);
GRANT INSERT, UPDATE, DELETE ON OBJECT::dbo.qa_edits TO dbhero;
GO

CREATE TABLE dbo.qa_documents(
  id int PRIMARY KEY, payload nvarchar(max) CHECK (ISJSON(payload)=1)
);
INSERT INTO dbo.qa_documents(id,payload) VALUES(1,N'{"items":[{"id":42}]}');
GRANT SELECT, INSERT, UPDATE, DELETE ON OBJECT::dbo.qa_documents TO dbhero;
CREATE TABLE dbo.qa_keyless(id int IDENTITY(1,1), sample nvarchar(max) CHECK (ISJSON(sample) = 1));
GRANT SELECT, INSERT, UPDATE, DELETE ON OBJECT::dbo.qa_keyless TO dbhero;
CREATE TABLE dbo.qa_duplicates(label nvarchar(100), note nvarchar(100));
INSERT INTO dbo.qa_duplicates VALUES (N'same',NULL), (N'same',NULL);
GRANT SELECT, INSERT, UPDATE, DELETE ON OBJECT::dbo.qa_duplicates TO dbhero;
GO
