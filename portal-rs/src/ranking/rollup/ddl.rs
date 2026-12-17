//! SQL templates for the leaderboard rollup.
//!
//! Every object is addressed with `@S@` (the quoted schema prefix, e.g.
//! `"public".`) or `@Q@` (the quoted schema name, for `SET search_path`) so the
//! trigger always reads and writes the same schema that holds
//! `LiteLLM_SpendLogs`, whatever the connection's search_path is. Templates are
//! rendered once at setup by `render()` in `rollup.rs`.

pub(super) const DDL_ROLLUP: &str = r#"
CREATE TABLE IF NOT EXISTS @S@ranking_rollup (
    bucket timestamp(3) NOT NULL,
    owner_key text NOT NULL,
    model_group text NOT NULL DEFAULT '',
    model text NOT NULL DEFAULT '',
    prompt bigint NOT NULL DEFAULT 0,
    completion bigint NOT NULL DEFAULT 0,
    cache_read bigint NOT NULL DEFAULT 0,
    cache_creation bigint NOT NULL DEFAULT 0,
    regular bigint NOT NULL DEFAULT 0,
    requests bigint NOT NULL DEFAULT 0,
    entries bigint NOT NULL DEFAULT 0,
    PRIMARY KEY (bucket, owner_key, model_group, model)
)
"#;

pub(super) const DDL_EVENTS: &str = r#"
CREATE TABLE IF NOT EXISTS @S@ranking_events (
    request_id text PRIMARY KEY,
    start_time timestamp(3) NOT NULL,
    owner_key text NOT NULL,
    model_group text NOT NULL DEFAULT '',
    model text NOT NULL DEFAULT '',
    prompt bigint NOT NULL DEFAULT 0,
    completion bigint NOT NULL DEFAULT 0,
    cache_read bigint NOT NULL DEFAULT 0,
    cache_creation bigint NOT NULL DEFAULT 0,
    regular bigint NOT NULL DEFAULT 0,
    requests bigint NOT NULL DEFAULT 0
)
"#;

pub(super) const DDL_META: &str = r#"
CREATE TABLE IF NOT EXISTS @S@ranking_rollup_meta (
    key text PRIMARY KEY,
    value text NOT NULL
)
"#;

pub(super) const DDL_INDEX: &str =
    "CREATE INDEX IF NOT EXISTS ranking_events_start_time_idx ON @S@ranking_events (start_time)";

pub(super) const DDL_TOKEN_FN: &str = r#"
CREATE OR REPLACE FUNCTION @S@ranking_token(v text) RETURNS bigint
LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
    SELECT CASE WHEN v ~ '^[0-9]{1,18}(\.[0-9]+)?$' THEN v::numeric::bigint ELSE 0 END
$$
"#;

/// Upserts one additive component into the hourly rollup. Deletion rows are
/// removed as soon as every counter and `entries` reach zero, so tombstones
/// cannot accumulate or affect first-seen tie order; a subtraction is the only
/// case that can bring a row to zero.
pub(super) const DDL_ROLLUP_ADD: &str = r#"
CREATE OR REPLACE FUNCTION @S@ranking_rollup_add(
    p_bucket timestamp,
    p_owner text,
    p_group text,
    p_model text,
    p_prompt bigint,
    p_completion bigint,
    p_cache_read bigint,
    p_cache_creation bigint,
    p_regular bigint,
    p_requests bigint,
    p_entries bigint,
    p_sign int
) RETURNS void LANGUAGE plpgsql SET search_path = @Q@, pg_temp AS $$
BEGIN
    INSERT INTO @S@ranking_rollup AS r (bucket, owner_key, model_group, model, prompt, completion, cache_read, cache_creation, regular, requests, entries)
    VALUES (p_bucket, p_owner, p_group, p_model,
            p_sign * p_prompt, p_sign * p_completion, p_sign * p_cache_read, p_sign * p_cache_creation,
            p_sign * p_regular, p_sign * p_requests, p_sign * p_entries)
    ON CONFLICT (bucket, owner_key, model_group, model) DO UPDATE SET
        prompt = r.prompt + EXCLUDED.prompt,
        completion = r.completion + EXCLUDED.completion,
        cache_read = r.cache_read + EXCLUDED.cache_read,
        cache_creation = r.cache_creation + EXCLUDED.cache_creation,
        regular = r.regular + EXCLUDED.regular,
        requests = r.requests + EXCLUDED.requests,
        entries = r.entries + EXCLUDED.entries;
    IF p_sign < 0 THEN
        DELETE FROM @S@ranking_rollup r
        WHERE r.bucket = p_bucket AND r.owner_key = p_owner
          AND r.model_group = p_group AND r.model = p_model
          AND r.prompt = 0 AND r.completion = 0 AND r.cache_read = 0 AND r.cache_creation = 0
          AND r.regular = 0 AND r.requests = 0 AND r.entries = 0;
    END IF;
END;
$$
"#;

pub(super) const DDL_SYNC_FN: &str = r#"
CREATE OR REPLACE FUNCTION @S@ranking_spendlogs_sync() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = @Q@, pg_temp AS $$
DECLARE
    v_old @S@ranking_events%ROWTYPE;
    v_cr bigint;
    v_cc bigint;
    v_regular bigint;
    v_requests bigint;
    v_owner text;
    v_group text;
    v_model text;
    v_known boolean;
    v_relevant boolean;
    v_prompt bigint;
    v_completion bigint;
BEGIN
    IF TG_OP IN ('UPDATE', 'DELETE') THEN
        DELETE FROM @S@ranking_events WHERE request_id = OLD.request_id RETURNING * INTO v_old;
        IF FOUND THEN
            PERFORM @S@ranking_rollup_add(date_trunc('hour', v_old.start_time), v_old.owner_key, v_old.model_group, v_old.model,
                v_old.prompt, v_old.completion, v_old.cache_read, v_old.cache_creation, v_old.regular, v_old.requests, 1, -1);
        END IF;
    END IF;
    IF TG_OP IN ('INSERT', 'UPDATE') THEN
        v_cr := GREATEST(
            @S@ranking_token(NEW.metadata->'usage_object'->'prompt_tokens_details'->>'cached_tokens'),
            @S@ranking_token(NEW.metadata->'usage_object'->>'cache_read_input_tokens'));
        v_cc := GREATEST(
            @S@ranking_token(NEW.metadata->'usage_object'->'prompt_tokens_details'->>'cache_write_tokens'),
            @S@ranking_token(NEW.metadata->'usage_object'->'prompt_tokens_details'->>'cache_creation_tokens'),
            @S@ranking_token(NEW.metadata->'usage_object'->>'cache_creation_input_tokens'));
        v_prompt := COALESCE(NEW.prompt_tokens, 0);
        v_completion := COALESCE(NEW.completion_tokens, 0);
        v_regular := GREATEST(v_prompt - v_cr - v_cc, 0);
        v_requests := CASE WHEN NEW.status = 'success' THEN 1 ELSE 0 END;
        v_owner := COALESCE(NEW.api_key, '__ranking_null_api_key__');
        v_group := COALESCE(NEW.model_group, '');
        v_model := COALESCE(NEW.model, '');
        v_relevant := v_prompt <> 0 OR v_completion <> 0 OR v_cr <> 0 OR v_cc <> 0 OR NEW.status = 'success';
        IF v_relevant THEN
            v_known := true;
        ELSE
            v_known := EXISTS (SELECT 1 FROM @S@ranking_known_tokens k WHERE k.token = NEW.api_key);
        END IF;
        IF v_relevant OR v_known THEN
            -- An INSERT after a manual re-run (same request_id) must replace,
            -- never double-add.
            DELETE FROM @S@ranking_events WHERE request_id = NEW.request_id RETURNING * INTO v_old;
            IF FOUND THEN
                PERFORM @S@ranking_rollup_add(date_trunc('hour', v_old.start_time), v_old.owner_key, v_old.model_group, v_old.model,
                    v_old.prompt, v_old.completion, v_old.cache_read, v_old.cache_creation, v_old.regular, v_old.requests, 1, -1);
            END IF;
            INSERT INTO @S@ranking_events (request_id, start_time, owner_key, model_group, model, prompt, completion, cache_read, cache_creation, regular, requests)
            VALUES (NEW.request_id, NEW."startTime", v_owner, v_group, v_model, v_prompt, v_completion, v_cr, v_cc, v_regular, v_requests);
            PERFORM @S@ranking_rollup_add(date_trunc('hour', NEW."startTime"), v_owner, v_group, v_model,
                v_prompt, v_completion, v_cr, v_cc, v_regular, v_requests, 1, 1);
        END IF;
    END IF;
    RETURN NULL;
EXCEPTION WHEN OTHERS THEN
    RAISE WARNING 'ranking rollup sync failed (%): %', TG_OP, SQLERRM;
    RETURN NULL;
END;
$$
"#;

pub(super) const DDL_TRUNCATE_FN: &str = r#"
CREATE OR REPLACE FUNCTION @S@ranking_spendlogs_truncate() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = @Q@, pg_temp AS $$
BEGIN
    TRUNCATE @S@ranking_events, @S@ranking_rollup;
    RETURN NULL;
EXCEPTION WHEN OTHERS THEN
    RAISE WARNING 'ranking rollup truncate sync failed: %', SQLERRM;
    RETURN NULL;
END;
$$
"#;

pub(super) const DDL_TRIGGER_SYNC: &str = r#"
CREATE TRIGGER ranking_spendlogs_sync
AFTER INSERT OR UPDATE OR DELETE ON @S@"LiteLLM_SpendLogs"
FOR EACH ROW EXECUTE FUNCTION @S@ranking_spendlogs_sync()
"#;

pub(super) const DDL_TRIGGER_TRUNCATE: &str = r#"
CREATE TRIGGER ranking_spendlogs_truncate
AFTER TRUNCATE ON @S@"LiteLLM_SpendLogs"
FOR EACH STATEMENT EXECUTE FUNCTION @S@ranking_spendlogs_truncate()
"#;

pub(super) const SQL_LOCK_CHUNK: &str =
    "LOCK TABLE @S@\"LiteLLM_SpendLogs\" IN SHARE MODE NOWAIT";

pub(super) const SQL_BOUNDS_SOURCE: &str = r#"
SELECT date_trunc('hour', MIN("startTime"))::text, date_trunc('hour', MAX("startTime"))::text
FROM @S@"LiteLLM_SpendLogs"
"#;

pub(super) const SQL_BOUNDS: &str = r#"
SELECT date_trunc('hour', LEAST(
           (SELECT MIN("startTime") FROM @S@"LiteLLM_SpendLogs"),
           (SELECT MIN(start_time) FROM @S@ranking_events),
           (SELECT MIN(bucket) FROM @S@ranking_rollup)))::text,
       date_trunc('hour', GREATEST(
           (SELECT MAX("startTime") FROM @S@"LiteLLM_SpendLogs"),
           (SELECT MAX(start_time) FROM @S@ranking_events),
           (SELECT MAX(bucket) FROM @S@ranking_rollup)))::text
"#;

pub(super) const SQL_CLEAR_CURSOR: &str =
    "DELETE FROM @S@ranking_rollup_meta WHERE key = 'backfill_cursor'";

pub(super) const SQL_READ_CURSOR: &str =
    "SELECT value FROM @S@ranking_rollup_meta WHERE key = 'backfill_cursor'";

pub(super) const SQL_ANALYZE_ROLLUP: &str = "ANALYZE @S@ranking_rollup";
pub(super) const SQL_ANALYZE_EVENTS: &str = "ANALYZE @S@ranking_events";

pub(super) const SQL_VERIFY: &str = r#"
SELECT r.rp, r.rc, r.rr, r.re, e.en, e.ep, e.ec, e.er, s.sp, s.sc, s.sr
FROM (SELECT COALESCE(SUM(prompt), 0)::bigint rp, COALESCE(SUM(completion), 0)::bigint rc,
             COALESCE(SUM(requests), 0)::bigint rr, COALESCE(SUM(entries), 0)::bigint re FROM @S@ranking_rollup) r,
     (SELECT COUNT(*) en, COALESCE(SUM(prompt), 0)::bigint ep, COALESCE(SUM(completion), 0)::bigint ec,
             COALESCE(SUM(requests), 0)::bigint er FROM @S@ranking_events) e,
     (SELECT COALESCE(SUM(prompt_tokens), 0)::bigint sp, COALESCE(SUM(completion_tokens), 0)::bigint sc,
             COUNT(*) FILTER (WHERE status = 'success') sr FROM @S@"LiteLLM_SpendLogs") s
"#;

/// Statements to drop everything this module owns, in dependency order.
pub(super) const DROP_STMTS: &[&str] = &[
    "DROP TRIGGER IF EXISTS ranking_spendlogs_sync ON @S@\"LiteLLM_SpendLogs\"",
    "DROP TRIGGER IF EXISTS ranking_spendlogs_truncate ON @S@\"LiteLLM_SpendLogs\"",
    "DROP FUNCTION IF EXISTS @S@ranking_spendlogs_sync()",
    "DROP FUNCTION IF EXISTS @S@ranking_spendlogs_truncate()",
    "DROP FUNCTION IF EXISTS @S@ranking_rollup_add(timestamp, text, text, text, bigint, bigint, bigint, bigint, bigint, bigint, bigint, integer)",
    "DROP VIEW IF EXISTS @S@ranking_known_tokens",
    "DROP TABLE IF EXISTS @S@ranking_events",
    "DROP TABLE IF EXISTS @S@ranking_rollup",
    "DROP TABLE IF EXISTS @S@ranking_rollup_meta",
    "DROP FUNCTION IF EXISTS @S@ranking_token(text)",
];

/// Backfill one chunk inside an already-locked transaction. Reads the chunk
/// from SpendLogs, writes `ranking_events` and `ranking_rollup`, and persists
/// the resume cursor in `ranking_rollup_meta` atomically with the data, so an
/// interrupted run resumes after the last committed chunk.
pub(super) const SQL_BACKFILL_CHUNK: &str = r#"
WITH raw AS MATERIALIZED (
    SELECT s.request_id, s."startTime" AS start_time, s.api_key,
           COALESCE(s.model_group, '') AS model_group, COALESCE(s.model, '') AS model,
           COALESCE(s.prompt_tokens, 0) AS prompt, COALESCE(s.completion_tokens, 0) AS completion,
           GREATEST(
               @S@ranking_token(s.metadata->'usage_object'->'prompt_tokens_details'->>'cached_tokens'),
               @S@ranking_token(s.metadata->'usage_object'->>'cache_read_input_tokens')) AS cache_read,
           GREATEST(
               @S@ranking_token(s.metadata->'usage_object'->'prompt_tokens_details'->>'cache_write_tokens'),
               @S@ranking_token(s.metadata->'usage_object'->'prompt_tokens_details'->>'cache_creation_tokens'),
               @S@ranking_token(s.metadata->'usage_object'->>'cache_creation_input_tokens')) AS cache_creation,
           s.status
    FROM @S@"LiteLLM_SpendLogs" s
    WHERE s."startTime" >= $1::timestamp AND s."startTime" < $2::timestamp
), rows AS MATERIALIZED (
    SELECT request_id, start_time,
           COALESCE(api_key, '__ranking_null_api_key__') AS owner_key,
           model_group, model, prompt, completion, cache_read, cache_creation, status
    FROM raw
    WHERE prompt <> 0 OR completion <> 0 OR cache_read <> 0 OR cache_creation <> 0 OR status = 'success'
       OR EXISTS (SELECT 1 FROM @S@ranking_known_tokens k WHERE k.token = raw.api_key)
), events AS (
    INSERT INTO @S@ranking_events (request_id, start_time, owner_key, model_group, model, prompt, completion, cache_read, cache_creation, regular, requests)
    SELECT request_id, start_time, owner_key, model_group, model, prompt, completion, cache_read, cache_creation,
           GREATEST(prompt - cache_read - cache_creation, 0),
           CASE WHEN status = 'success' THEN 1 ELSE 0 END
    FROM rows
    RETURNING 1
), rollup AS (
    INSERT INTO @S@ranking_rollup (bucket, owner_key, model_group, model, prompt, completion, cache_read, cache_creation, regular, requests, entries)
    SELECT date_trunc('hour', start_time), owner_key, model_group, model,
           SUM(prompt)::bigint, SUM(completion)::bigint, SUM(cache_read)::bigint, SUM(cache_creation)::bigint,
           SUM(GREATEST(prompt - cache_read - cache_creation, 0))::bigint,
           SUM(CASE WHEN status = 'success' THEN 1 ELSE 0 END)::bigint,
           COUNT(*)::bigint
    FROM rows GROUP BY 1,2,3,4
    RETURNING 1
), cursor AS (
    INSERT INTO @S@ranking_rollup_meta (key, value) VALUES ('backfill_cursor', ($2::timestamp)::text)
    ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value
    RETURNING 1
)
SELECT (SELECT count(*) FROM events), (SELECT count(*) FROM rollup), (SELECT count(*) FROM cursor)
"#;
