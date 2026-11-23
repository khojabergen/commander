--
-- Hand-written: odd but valid input for the scanner. No real data.
--

\restrict Abc123xyz

SET standard_conforming_strings = on;
/* a block comment /* nested; still one */ -- not a line comment; CREATE TABLE public.nope (x int); */
CREATE UNLOGGED TABLE IF NOT EXISTS "Schema"."Mixed ""Q"" Name" (id int);
CREATE TABLE Public.UPPER_case (v text DEFAULT E'it\'s; \\ ok');
DROP TABLE IF EXISTS public.dropped;
DROP VIEW IF EXISTS public.mv;
CREATE MATERIALIZED VIEW public.mv AS SELECT 1 AS one WITH NO DATA;
CREATE OR REPLACE RECURSIVE VIEW public.rv (n) AS VALUES (1);
CREATE FUNCTION public.f() RETURNS text LANGUAGE sql AS $a$ SELECT $$; CREATE TABLE public.nope (x int); $$ $a$;
CREATE SEQUENCE IF NOT EXISTS public.s;
CREATE TABLE public.legacy (v text DEFAULT E'a\'; CREATE TABLE public.nope (x int); \\',
    b bit(2) DEFAULT B'10', n text DEFAULT N'n''x', u text DEFAULT U&'d\0061t''a');
CREATE FUNCTION public.atomic(a int) RETURNS int
    LANGUAGE sql
    BEGIN ATOMIC
  SELECT CASE WHEN (a > 0) THEN 1 ELSE 0 END AS "case";
  SELECT a;
  CREATE TABLE public.nope (x int);
END;
COPY "Schema"."Mixed ""Q"" Name" (id) FROM stdin WITH (FORMAT text);
1
2
\.
COPY public.upper_case (v) FROM STDIN;

\N
	tabbed
\\.
-- PostgreSQL database dump complete
x;y
\.
SELECT 'COPY public.fake FROM stdin;';
SELECT $q$
-- PostgreSQL database dump complete
$q$;

--
-- PostgreSQL database dump complete
--

\unrestrict Abc123xyz

