-- Run only in an empty, dedicated integration test database.
CREATE SCHEMA archive;
CREATE SCHEMA "Double "" Quote";
CREATE SCHEMA empty_ns;
CREATE SCHEMA workbench AUTHORIZATION dbhero;
CREATE TABLE public.customers(id int PRIMARY KEY, label text NOT NULL, city text DEFAULT 'P', payload jsonb, raw bytea);
COMMENT ON COLUMN public.customers.label IS 'Customer label';
CREATE INDEX idx_customers_label ON public.customers(label);
CREATE TABLE public.orders(id int PRIMARY KEY, customer_id int REFERENCES public.customers(id), amount numeric(12,2));
CREATE TABLE archive.orders(id int PRIMARY KEY, note text);
CREATE TABLE "Double "" Quote".orders(id int PRIMARY KEY);
CREATE TYPE archive.status AS ENUM ('ready','done');
CREATE FUNCTION archive.qa_inc(integer) RETURNS integer LANGUAGE sql AS 'SELECT $1+1';
CREATE FUNCTION archive.qa_over(integer) RETURNS text LANGUAGE sql AS 'SELECT ''from_int''';
CREATE FUNCTION archive.qa_over(text) RETURNS text LANGUAGE sql AS 'SELECT ''from_text''';
CREATE PROCEDURE archive.qa_list() LANGUAGE sql AS 'SELECT id FROM public.customers';
CREATE TABLE public.parents(x int, y text, PRIMARY KEY(x,y));
CREATE TABLE public.children(x int, y text, FOREIGN KEY (x,y) REFERENCES public.parents(x,y));
INSERT INTO public.parents VALUES(1,'x'),(2,'x');
INSERT INTO public.children VALUES(2,'x');
INSERT INTO public.customers SELECT n,'user '||n,CASE WHEN n%2=0 THEN 'Even' ELSE 'Odd' END, jsonb_build_object('id',n),decode('0001ff','hex') FROM generate_series(1,1205) n;
INSERT INTO public.orders SELECT id,id, 12.30 FROM public.customers;
INSERT INTO archive.orders VALUES (99001, 'archive');
INSERT INTO "Double "" Quote".orders VALUES(88001);
CREATE VIEW public.customer_names AS SELECT id,label FROM public.customers;
GRANT USAGE ON SCHEMA public, archive, empty_ns, "Double "" Quote" TO dbhero;
GRANT SELECT ON ALL TABLES IN SCHEMA public, archive, "Double "" Quote" TO dbhero;
CREATE TABLE archive.qa_restricted(id int);
REVOKE ALL ON archive.qa_restricted FROM PUBLIC, dbhero;

CREATE TABLE public.qa_edits(id int, tag text, label text NOT NULL, note text DEFAULT 'new', raw bytea, next_id int GENERATED ALWAYS AS (id+1) STORED, PRIMARY KEY(id,tag));
INSERT INTO public.qa_edits(id,tag,label,raw) VALUES (1,'a','first',decode('00ff','hex')),(1,'b','second',NULL),(2,'b','third',NULL);
GRANT SELECT,INSERT,UPDATE,DELETE ON public.qa_edits TO dbhero;

CREATE TYPE public.qa_status AS ENUM ('draft','it''s','', 'NULL','готов',E'C:\\path',E'line\nend');
ALTER TYPE public.qa_status ADD VALUE 'a,b' AFTER 'draft';
CREATE DOMAIN public.qa_state AS public.qa_status;
CREATE DOMAIN public.qa_payload AS jsonb;
CREATE TABLE public.qa_documents(
  id integer PRIMARY KEY, payload public.qa_payload,
  state public.qa_state DEFAULT 'draft', raw json, plain_state public.qa_status
);
INSERT INTO public.qa_documents(id,payload) VALUES(1,'{"items":[{"id":42}]}');
GRANT SELECT,INSERT,UPDATE,DELETE ON public.qa_documents TO dbhero;
CREATE TABLE public.qa_keyless(id int GENERATED ALWAYS AS IDENTITY, sample jsonb);
GRANT SELECT, INSERT, UPDATE, DELETE ON public.qa_keyless TO dbhero;
CREATE TABLE public.qa_duplicates(label text, note text);
INSERT INTO public.qa_duplicates VALUES ('same',NULL), ('same',NULL);
GRANT SELECT, INSERT, UPDATE, DELETE ON public.qa_duplicates TO dbhero;
