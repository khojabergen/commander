--
-- PostgreSQL database dump
--

\restrict VrmXvin7Z66Ms0YvQ0s5TwfmEL2iPidFGvsg41vsvVtpWyIjSA1DK5DPVtagOLk

-- Dumped from database version 18.7
-- Dumped by pg_dump version 18.7

SET statement_timeout = 0;
SET lock_timeout = 0;
SET idle_in_transaction_session_timeout = 0;
SET transaction_timeout = 0;
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SELECT pg_catalog.set_config('search_path', '', false);
SET check_function_bodies = false;
SET xmloption = content;
SET client_min_messages = warning;
SET row_security = off;

ALTER TABLE IF EXISTS ONLY public."Заказы" DROP CONSTRAINT IF EXISTS "Заказы_user_id_fkey";
ALTER TABLE IF EXISTS ONLY public."Заказы" DROP CONSTRAINT IF EXISTS "Заказы_pkey";
ALTER TABLE IF EXISTS ONLY app.users DROP CONSTRAINT IF EXISTS users_pkey;
ALTER TABLE IF EXISTS public."Заказы" ALTER COLUMN "Ид" DROP DEFAULT;
DROP SEQUENCE IF EXISTS public."Заказы_Ид_seq";
DROP TABLE IF EXISTS public."Заказы";
DROP TABLE IF EXISTS public.empty_table;
DROP SEQUENCE IF EXISTS app.counter;
DROP VIEW IF EXISTS app.active;
DROP TABLE IF EXISTS app.users;
DROP FUNCTION IF EXISTS public."посчитать"();
DROP FUNCTION IF EXISTS app.greet(who text);
DROP TYPE IF EXISTS app.mood;
DROP SCHEMA IF EXISTS app;
--
-- Name: app; Type: SCHEMA; Schema: -; Owner: commander_test
--

CREATE SCHEMA app;


ALTER SCHEMA app OWNER TO commander_test;

--
-- Name: mood; Type: TYPE; Schema: app; Owner: commander_test
--

CREATE TYPE app.mood AS ENUM (
    'ok',
    'sad'
);


ALTER TYPE app.mood OWNER TO commander_test;

--
-- Name: greet(text); Type: FUNCTION; Schema: app; Owner: commander_test
--

CREATE FUNCTION app.greet(who text) RETURNS text
    LANGUAGE plpgsql
    AS $_$
BEGIN
  -- a body with ; and 'quotes' and \. and $$ inside
  RETURN 'hi; ' || who || E'\n\\.;';
END;
$_$;


ALTER FUNCTION app.greet(who text) OWNER TO commander_test;

--
-- Name: посчитать(); Type: FUNCTION; Schema: public; Owner: commander_test
--

CREATE FUNCTION public."посчитать"() RETURNS bigint
    LANGUAGE sql
    AS $$ SELECT count(*) FROM app.users; $$;


ALTER FUNCTION public."посчитать"() OWNER TO commander_test;

SET default_tablespace = '';

SET default_table_access_method = heap;

--
-- Name: users; Type: TABLE; Schema: app; Owner: commander_test
--

CREATE TABLE app.users (
    id integer NOT NULL,
    name text,
    mood app.mood,
    avatar bytea
);


ALTER TABLE app.users OWNER TO commander_test;

--
-- Name: active; Type: VIEW; Schema: app; Owner: commander_test
--

CREATE VIEW app.active AS
 SELECT id,
    name
   FROM app.users
  WHERE (mood = 'ok'::app.mood);


ALTER VIEW app.active OWNER TO commander_test;

--
-- Name: counter; Type: SEQUENCE; Schema: app; Owner: commander_test
--

CREATE SEQUENCE app.counter
    START WITH 100
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


ALTER SEQUENCE app.counter OWNER TO commander_test;

--
-- Name: empty_table; Type: TABLE; Schema: public; Owner: commander_test
--

CREATE TABLE public.empty_table (
    id bigint
);


ALTER TABLE public.empty_table OWNER TO commander_test;

--
-- Name: Заказы; Type: TABLE; Schema: public; Owner: commander_test
--

CREATE TABLE public."Заказы" (
    "Ид" integer NOT NULL,
    user_id integer,
    "сумма" numeric(10,2)
);


ALTER TABLE public."Заказы" OWNER TO commander_test;

--
-- Name: Заказы_Ид_seq; Type: SEQUENCE; Schema: public; Owner: commander_test
--

CREATE SEQUENCE public."Заказы_Ид_seq"
    AS integer
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


ALTER SEQUENCE public."Заказы_Ид_seq" OWNER TO commander_test;

--
-- Name: Заказы_Ид_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: commander_test
--

ALTER SEQUENCE public."Заказы_Ид_seq" OWNED BY public."Заказы"."Ид";


--
-- Name: Заказы Ид; Type: DEFAULT; Schema: public; Owner: commander_test
--

ALTER TABLE ONLY public."Заказы" ALTER COLUMN "Ид" SET DEFAULT nextval('public."Заказы_Ид_seq"'::regclass);


--
-- Data for Name: users; Type: TABLE DATA; Schema: app; Owner: commander_test
--

COPY app.users (id, name, mood, avatar) FROM stdin;
1	tab\there	ok	\\x00ff0a5c2e
2	line1\nline2\n\\.\nend;	sad	\N
3	\N	\N	\\x
4	a;b \\N $$x$$ 'q' \\\\	ok	\\x3b
\.


--
-- Data for Name: empty_table; Type: TABLE DATA; Schema: public; Owner: commander_test
--

COPY public.empty_table (id) FROM stdin;
\.


--
-- Data for Name: Заказы; Type: TABLE DATA; Schema: public; Owner: commander_test
--

COPY public."Заказы" ("Ид", user_id, "сумма") FROM stdin;
1	1	10.50
2	2	0.00
3	1	\N
\.


--
-- Name: counter; Type: SEQUENCE SET; Schema: app; Owner: commander_test
--

SELECT pg_catalog.setval('app.counter', 100, false);


--
-- Name: Заказы_Ид_seq; Type: SEQUENCE SET; Schema: public; Owner: commander_test
--

SELECT pg_catalog.setval('public."Заказы_Ид_seq"', 3, true);


--
-- Name: users users_pkey; Type: CONSTRAINT; Schema: app; Owner: commander_test
--

ALTER TABLE ONLY app.users
    ADD CONSTRAINT users_pkey PRIMARY KEY (id);


--
-- Name: Заказы Заказы_pkey; Type: CONSTRAINT; Schema: public; Owner: commander_test
--

ALTER TABLE ONLY public."Заказы"
    ADD CONSTRAINT "Заказы_pkey" PRIMARY KEY ("Ид");


--
-- Name: Заказы Заказы_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: commander_test
--

ALTER TABLE ONLY public."Заказы"
    ADD CONSTRAINT "Заказы_user_id_fkey" FOREIGN KEY (user_id) REFERENCES app.users(id);


--
-- PostgreSQL database dump complete
--

\unrestrict VrmXvin7Z66Ms0YvQ0s5TwfmEL2iPidFGvsg41vsvVtpWyIjSA1DK5DPVtagOLk

