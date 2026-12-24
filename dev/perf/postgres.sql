\set ON_ERROR_STOP on
-- Run once per empty disposable database with psql, as its owner.
-- The four reference tables are identical on both sides of the comparison.
BEGIN;
DO $$
BEGIN
    IF current_database() NOT IN ('dbhero_small', 'dbhero_perf')
       OR EXISTS (SELECT FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
                  WHERE n.nspname !~ '^pg_' AND n.nspname <> 'information_schema'
                    AND c.relkind IN ('r', 'v', 'm', 'p', 'f')) THEN
        RAISE EXCEPTION 'Expected an empty dbhero_small or dbhero_perf test database';
    END IF;
END $$;

SET LOCAL TIME ZONE 'UTC';
CREATE SCHEMA lab;
CREATE TYPE lab.state AS ENUM ('new', 'queued', 'готово', 'archived');
CREATE DOMAIN lab.positive_id AS integer CHECK (VALUE > 0);
CREATE TYPE lab.position AS (lat double precision, lon double precision);
CREATE TYPE lab.period AS RANGE (subtype = integer);

CREATE TABLE public.narrow_rows (
    id integer PRIMARY KEY,
    label text NOT NULL,
    active boolean NOT NULL,
    created_at timestamptz NOT NULL
);
INSERT INTO public.narrow_rows
SELECT i, 'Запись ' || i, i % 2 = 0, timestamptz '2026-01-01' + i * interval '1 minute'
FROM generate_series(1, 20000) i;

CREATE TABLE public.typed_rows (
    id lab.positive_id PRIMARY KEY REFERENCES public.narrow_rows,
    state lab.state NOT NULL,
    trail lab.state[] NOT NULL,
    point lab.position,
    validity lab.period NOT NULL,
    periods lab.period_multirange NOT NULL,
    token uuid NOT NULL UNIQUE,
    amount numeric(18,4),
    address inet,
    tags text[],
    metadata jsonb NOT NULL,
    sample bytea
);
INSERT INTO public.typed_rows
SELECT i, (enum_range(NULL::lab.state))[1 + i % 4],
       ARRAY['new', 'готово']::lab.state[],
       CASE WHEN i % 5 <> 0 THEN ROW(55 + i * 0.0001, 37 - i * 0.0001)::lab.position END,
       lab.period(i, i + 10), lab.period_multirange(lab.period(i, i + 10), lab.period(i + 20, i + 30)),
       md5(i::text)::uuid, CASE WHEN i % 7 <> 0 THEN i / 3.0 END, inet '10.0.0.0' + i,
       ARRAY['λ', 'Привет, мир', NULL], jsonb_build_object('id', i, 'flags', jsonb_build_array(true, NULL)),
       decode(md5(i::text), 'hex')
FROM generate_series(1, 20000) i;
CREATE INDEX typed_rows_state ON public.typed_rows (state, id);
CREATE VIEW lab.recent AS SELECT * FROM public.typed_rows WHERE id > 19000;
CREATE MATERIALIZED VIEW lab.totals AS SELECT state, count(*) FROM public.typed_rows GROUP BY state;

-- Same approximate byte count on 1,000 or 200 rows. Keep the payload on disk
-- without TOAST compression and keep the payload in the visible grid columns.
CREATE TABLE public.wide_rows (
    id integer PRIMARY KEY REFERENCES public.narrow_rows,
    payload jsonb NOT NULL,
    label text NOT NULL
);
CREATE TABLE public.wide_200 (LIKE public.wide_rows INCLUDING ALL);
ALTER TABLE public.wide_rows ALTER COLUMN payload SET STORAGE EXTERNAL;
ALTER TABLE public.wide_200 ALTER COLUMN payload SET STORAGE EXTERNAL;
INSERT INTO public.wide_rows
SELECT i, jsonb_build_object('id', i, 'body', repeat(md5(i::text), 1750), 'values', jsonb_build_array('тест', i, NULL)),
       'Record ' || i
FROM generate_series(1, 1000) i;
INSERT INTO public.wide_200
SELECT i, jsonb_build_object('id', i, 'body', repeat(md5(i::text), 8750), 'values', jsonb_build_array('тест', i, NULL)),
       'Record ' || i
FROM generate_series(1, 200) i;

DO $$
DECLARE
    ns text;
    tbl text;
BEGIN
    IF current_database() = 'dbhero_perf' THEN
        CREATE SCHEMA archive;
        CREATE SCHEMA billing;
        FOR i IN 1..128 LOOP
            ns := CASE WHEN i <= 96 THEN 'public' WHEN i <= 112 THEN 'archive' ELSE 'billing' END;
            tbl := 'events_' || lpad(i::text, 3, '0');
            EXECUTE format('CREATE TABLE %I.%I (
                id integer PRIMARY KEY,
                owner_id integer NOT NULL REFERENCES public.narrow_rows,
                state lab.state NOT NULL,
                recorded_at timestamptz NOT NULL,
                amount numeric(18,4),
                attributes jsonb NOT NULL,
                note text
            )', ns, tbl);
            EXECUTE format('INSERT INTO %I.%I
                SELECT id, id, state, timestamptz ''2026-01-01'' + id * interval ''1 second'',
                       amount, metadata, repeat(md5(token::text || $1), 4)
                FROM public.typed_rows', ns, tbl) USING i;
            EXECUTE format('CREATE INDEX ON %I.%I (state, recorded_at)', ns, tbl);
        END LOOP;
        GRANT USAGE ON SCHEMA archive, billing TO dbhero_probe;
        GRANT SELECT ON ALL TABLES IN SCHEMA archive, billing TO dbhero_probe;
    END IF;
END $$;
GRANT USAGE ON SCHEMA public, lab TO dbhero_probe;
GRANT SELECT ON ALL TABLES IN SCHEMA public, lab TO dbhero_probe;
COMMIT;
ANALYZE;
SELECT current_database(), count(*) AS tables, sum(n_live_tup) AS estimated_rows,
       pg_size_pretty(pg_database_size(current_database())) AS size
FROM pg_stat_user_tables WHERE relid IN (SELECT oid FROM pg_class WHERE relkind = 'r');
