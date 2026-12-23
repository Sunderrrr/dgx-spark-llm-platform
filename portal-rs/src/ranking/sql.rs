//! Shared SQL helpers and row shapes for the leaderboard's two data paths:
//! the direct SpendLogs computation (`fallback`) and the maintained rollup
//! (`rollup`). Both feed the same Rust aggregation in `ranking.rs`, so the
//! window, owner mapping, schema resolution and coercion rules live here once.
//!
//! Schema safety: every table is resolved to the schema that actually holds
//! `LiteLLM_SpendLogs` and then addressed with a quoted, schema-qualified name.
//! A stray `litellm` schema on the gateway connection's `search_path` can
//! therefore never make the rollup read one table and the trigger update
//! another.

use std::collections::HashMap;
use std::sync::Mutex;

use chrono::{Datelike, Duration as ChronoDuration, NaiveDate, NaiveDateTime, Timelike};
use sqlx::{PgConnection, PgPool};

/// One integer token count read from a SpendLogs JSON path, guarding the cast.
///
/// A single row whose usage block holds a non-numeric scalar (a string, a
/// boolean, a malformed value) would make PostgreSQL abort the whole
/// aggregation on `::bigint`, and the leaderboard would silently blank for
/// everyone. Only a plain non-negative number is read — JSON numbers may render
/// as `12.0`, hence the optional decimal part, and more than 18 integer digits
/// could overflow `bigint` — anything else is 0. The `CASE` form is the exact
/// equivalent of the previous `substring(... FROM '^…$')::numeric::bigint`
/// validation, without paying for the regex capture twice per field.
pub(super) fn spend_token_sql(path: &str) -> String {
    format!("(CASE WHEN ({path}) ~ '^[0-9]{{1,18}}(\\.[0-9]+)?$' THEN ({path})::numeric::bigint ELSE 0 END)")
}

/// Cache tokens of one SpendLogs row, as LiteLLM's custom-pricing helper reads
/// them for OpenAI-compatible providers (all our routes: `openai/` and
/// `hosted_vllm/`): prompt_tokens already includes cache reads and cache
/// creations. The top-level `cache_*_input_tokens` fields are the fallback for
/// usage blocks that carry them directly; `GREATEST` keeps a non-zero value
/// from either shape (a row can carry both with the same count).
pub(super) fn spend_cache_sql() -> (String, String) {
    let read = format!(
        "GREATEST({}, {})",
        spend_token_sql("metadata->'usage_object'->'prompt_tokens_details'->>'cached_tokens'"),
        spend_token_sql("metadata->'usage_object'->>'cache_read_input_tokens'"),
    );
    let creation = format!(
        "GREATEST({}, {}, {})",
        spend_token_sql("metadata->'usage_object'->'prompt_tokens_details'->>'cache_write_tokens'"),
        spend_token_sql("metadata->'usage_object'->'prompt_tokens_details'->>'cache_creation_tokens'"),
        spend_token_sql("metadata->'usage_object'->>'cache_creation_input_tokens'"),
    );
    (read, creation)
}

/// A current-period row: (bucket, api_key, model_group, actual model, prompt,
/// completion, cache reads, cache creations, regular input, successful requests).
pub(super) type RankingRow = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<i64>,
    i64,
    i64,
    i64,
    i64,
);

/// A previous-period row: (api_key, prompt, completion, successful requests).
pub(super) type PrevRow = (Option<String>, Option<i64>, Option<i64>, i64);

/// A model seen over the period: (model_group, successful requests, tokens).
pub(super) type ModelRow = (Option<String>, i64, Option<i64>);

/// `user_detail`'s row: (day, model_group, actual model, prompt, completion,
/// cache reads, cache creations, regular input, requests).
pub(super) type DetailRow =
    (String, Option<String>, Option<String>, Option<i64>, Option<i64>, i64, i64, i64, i64);

/// What one fetch returns: the same three shapes whichever path produced them.
pub(super) struct Fetched {
    pub current: Vec<RankingRow>,
    pub previous: Vec<PrevRow>,
    pub models: Vec<ModelRow>,
}

/// A SQL identifier, double-quoted (embedded quotes doubled). Schema names come
/// from `pg_namespace`, but quoting them keeps odd deployments safe too.
pub(super) fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// `"schema"."relation"`, safe to interpolate in SQL.
pub(super) fn qualified(schema: &str, relation: &str) -> String {
    format!("{}.{}", quote_ident(schema), quote_ident(relation))
}

/// `"schema".` — the prefix used in `@S@` SQL templates.
pub(super) fn schema_prefix(schema: &str) -> String {
    format!("{}.", quote_ident(schema))
}

/// The schema holding a relation as resolved through the connection's current
/// `search_path`, or None when no such relation is visible.
pub(super) async fn relation_schema(
    conn: &mut PgConnection,
    relation: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT n.nspname FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE c.oid = to_regclass($1)",
    )
    .bind(quote_ident(relation))
    .fetch_one(&mut *conn)
    .await
}

/// Parse a UTC timestamp rendered by PostgreSQL (`::text`, optional fraction).
pub(super) fn parse_utc(s: &str) -> Result<NaiveDateTime, chrono::ParseError> {
    NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S")
        .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f"))
}

fn floor_hour(t: NaiveDateTime) -> NaiveDateTime {
    t.date()
        .and_hms_opt(t.hour(), 0, 0)
        .expect("valid hour")
}

fn ceil_hour(t: NaiveDateTime) -> NaiveDateTime {
    let f = floor_hour(t);
    if f == t {
        f
    } else {
        f + ChronoDuration::hours(1)
    }
}

/// The period's window, computed by Postgres in local wall-clock time exactly
/// as ranking._window does with Python's aware datetimes. `schema` is the
/// resolved schema of `LiteLLM_SpendLogs`, used to qualify every read. The
/// schema-versioned trigger/rollup objects are created in that same schema.
pub(super) struct Window {
    pub cur_utc: String,
    pub prev_utc: String,
    pub buckets: Vec<String>,
    pub bucket_sql: &'static str,
    /// False when the display zone has a fractional-hour offset (or a
    /// sub-hour offset change) inside the queried window: hourly UTC buckets
    /// would not map cleanly into local hours/days/months, so the caller falls
    /// back to the direct computation.
    pub tz_whole_hour: bool,
    pub schema: String,
}

pub(super) async fn window(pool: &PgPool, period: &str, tz: &str) -> Result<Window, sqlx::Error> {
    let mut conn = pool.acquire().await?;
    let schema = relation_schema(&mut conn, "LiteLLM_SpendLogs")
        .await?
        .ok_or_else(|| sqlx::Error::Protocol("LiteLLM_SpendLogs is missing".into()))?;
    let sp = schema_prefix(&schema);
    let (cur, prev) = match period {
        "week" => ("l - interval '7 days'", "l - interval '14 days'"),
        "month" => ("l - interval '30 days'", "l - interval '60 days'"),
        "year" => (
            "date_trunc('month', l) - interval '11 months'",
            "date_trunc('month', l) - interval '23 months'",
        ),
        "all" => (
            "date_trunc('month', COALESCE((SELECT MIN(\"startTime\") FROM @S@\"LiteLLM_SpendLogs\")::date, l::date)::timestamp)",
            "date_trunc('month', COALESCE((SELECT MIN(\"startTime\") FROM @S@\"LiteLLM_SpendLogs\")::date, l::date)::timestamp)",
        ),
        _ => ("date_trunc('day', l)", "date_trunc('day', l) - interval '1 day'"),
    };
    let sql = format!(
        "WITH n AS (SELECT (now() AT TIME ZONE $1) AS l), w AS (SELECT l, {cur} AS cur, {prev} AS prev FROM n) \
         SELECT ((cur AT TIME ZONE $1) AT TIME ZONE 'UTC')::text, ((prev AT TIME ZONE $1) AT TIME ZONE 'UTC')::text, \
         l::date::text, cur::date::text, (now() AT TIME ZONE 'UTC')::text, \
         (SELECT MAX(\"startTime\") FROM @S@\"LiteLLM_SpendLogs\")::text FROM w"
    )
    .replace("@S@", &sp);
    // `cur`/`prev` come from the fixed `period` match above and `sp` is a quoted
    // schema resolved from the catalog; the display zone is bound.
    let (cur_utc, prev_utc, today, cur_date, now_utc, max_start): (
        String,
        String,
        String,
        String,
        String,
        Option<String>,
    ) = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(tz).fetch_one(&mut *conn).await?;

    // Check the display zone across every UTC hour this request can read from
    // the rollup (current + previous period, up to the newest stored row) and
    // cache the verified interval. A fractional offset, or a transition inside
    // an hour, disables the fast path; transitions exactly on hour boundaries
    // between whole-hour offsets keep every bucket unambiguous.
    let cur_t = parse_utc(&cur_utc).unwrap_or_else(|_| chrono::Utc::now().naive_utc());
    let prev_t = parse_utc(&prev_utc).unwrap_or(cur_t);
    let now_t = parse_utc(&now_utc).unwrap_or(cur_t);
    let max_t = max_start
        .as_deref()
        .and_then(|s| parse_utc(s).ok())
        .map(|m| m.max(now_t))
        .unwrap_or(now_t);
    let start = floor_hour(cur_t.min(prev_t));
    let end = floor_hour(max_t) + ChronoDuration::hours(1);
    let tz_whole_hour = tz_whole_hours(&mut conn, tz, start, end).await?;

    let parse = |d: &str| NaiveDate::parse_from_str(d, "%Y-%m-%d").unwrap_or_default();
    let today = parse(&today);
    let days = |n: i64| -> Vec<String> {
        (0..n).rev().map(|i| (today - chrono::Duration::days(i)).format("%Y-%m-%d").to_string()).collect()
    };
    let (buckets, bucket_sql) = match period {
        "week" => (days(7), "day"),
        "month" => (days(30), "day"),
        "year" | "all" => {
            let start = parse(&cur_date);
            let mut out = Vec::new();
            let (mut y, mut m) = (start.year(), start.month());
            while (y, m) <= (today.year(), today.month()) {
                out.push(format!("{y:04}-{m:02}-01"));
                m += 1;
                if m > 12 {
                    m = 1;
                    y += 1;
                }
            }
            (out, "month")
        }
        _ => ((0..24).map(|h| h.to_string()).collect(), "hour"),
    };
    let bucket_sql = match bucket_sql {
        "hour" => "EXTRACT(HOUR FROM ((\"startTime\" AT TIME ZONE 'UTC') AT TIME ZONE $1))::int",
        "month" => "date_trunc('month', ((\"startTime\" AT TIME ZONE 'UTC') AT TIME ZONE $1))::date",
        _ => "((\"startTime\" AT TIME ZONE 'UTC') AT TIME ZONE $1)::date",
    };
    Ok(Window { cur_utc, prev_utc, buckets, bucket_sql, tz_whole_hour, schema })
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum TzState {
    /// A fractional offset or sub-hour transition was found in a verified
    /// window; conservatively keep this zone on the direct path.
    Bad,
    /// Every UTC hour bucket in `[lo, hi)` was verified to start and end with
    /// the same whole-hour offset.
    Verified { lo: NaiveDateTime, hi: NaiveDateTime },
}

static TZ_CACHE: Mutex<Option<HashMap<String, TzState>>> = Mutex::new(None);

/// Missing hour-aligned intervals to verify to cover `[start, end)`, plus the
/// interval that will be verified once they pass. Pure, so the incremental
/// cache logic is unit-tested without Postgres.
fn tz_missing(
    state: Option<TzState>,
    start: NaiveDateTime,
    end: NaiveDateTime,
) -> (Vec<(NaiveDateTime, NaiveDateTime)>, Option<(NaiveDateTime, NaiveDateTime)>) {
    if end <= start {
        return (Vec::new(), None);
    }
    match state {
        None => (vec![(start, end)], Some((start, end))),
        Some(TzState::Bad) => (Vec::new(), None),
        Some(TzState::Verified { lo, hi }) => {
            if start >= lo && end <= hi {
                (Vec::new(), Some((lo, hi)))
            } else if end < lo || start > hi {
                // Disjoint window: re-verify the gap too rather than claim it.
                let a = start.min(lo);
                let b = end.max(hi);
                (vec![(a, b)], Some((a, b)))
            } else {
                let mut out = Vec::new();
                if start < lo {
                    out.push((start, lo));
                }
                if end > hi {
                    out.push((hi, end));
                }
                (out, Some((start.min(lo), end.max(hi))))
            }
        }
    }
}

async fn verify_tz_interval(
    conn: &mut PgConnection,
    tz: &str,
    start: NaiveDateTime,
    end: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let a = start.format("%Y-%m-%d %H:%M:%S").to_string();
    let b = end.format("%Y-%m-%d %H:%M:%S").to_string();
    sqlx::query_scalar(
        "WITH b AS ( \
           SELECT t, t + interval '1 hour' - interval '1 microsecond' AS e \
           FROM generate_series($1::timestamp, $2::timestamp - interval '1 hour', interval '1 hour') AS t \
         ) \
         SELECT COALESCE(bool_and(o1 % 3600 = 0 AND o2 % 3600 = 0 AND o1 = o2), true) \
         FROM (SELECT EXTRACT(EPOCH FROM ((t AT TIME ZONE $3) - (t AT TIME ZONE 'UTC')))::bigint AS o1, \
                      EXTRACT(EPOCH FROM ((e AT TIME ZONE $3) - (e AT TIME ZONE 'UTC')))::bigint AS o2 \
               FROM b) s",
    )
    .bind(a)
    .bind(b)
    .bind(tz)
    .fetch_one(&mut *conn)
    .await
}

/// Whether every UTC hour bucket in `[start, end)` maps wholly into one local
/// hour/day/month: the offset at each bucket start and end must be a whole
/// number of hours and identical within the bucket. The answer is cached per
/// zone and verified intervals are extended incrementally, so the steady-state
/// request only checks newly elapsed hours.
pub(super) async fn tz_whole_hours(
    conn: &mut PgConnection,
    tz: &str,
    start: NaiveDateTime,
    end: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let start = floor_hour(start);
    let end = ceil_hour(end);
    if end <= start {
        return Ok(true);
    }
    let state = {
        let guard = TZ_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        guard.as_ref().and_then(|m| m.get(tz).copied())
    };
    if matches!(state, Some(TzState::Bad)) {
        return Ok(false);
    }
    let (ranges, new_state) = tz_missing(state, start, end);
    for (a, b) in ranges {
        if !verify_tz_interval(&mut *conn, tz, a, b).await? {
            let mut guard = TZ_CACHE.lock().unwrap_or_else(|e| e.into_inner());
            guard.get_or_insert_with(HashMap::new).insert(tz.to_string(), TzState::Bad);
            return Ok(false);
        }
    }
    if let Some((lo, hi)) = new_state {
        let mut guard = TZ_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        let map = guard.get_or_insert_with(HashMap::new);
        if matches!(map.get(tz), Some(TzState::Bad)) {
            return Ok(false);
        }
        map.insert(tz.to_string(), TzState::Verified { lo, hi });
    }
    Ok(true)
}

/// Resolve the schema of `LiteLLM_SpendLogs` for the current connection's
/// `search_path`. Used by the rollup setup and tests.
pub(super) async fn spendlogs_schema(conn: &mut PgConnection) -> Result<Option<String>, sqlx::Error> {
    relation_schema(&mut *conn, "LiteLLM_SpendLogs").await
}

/// Warm the display zone's hourly-offset check for a wide window in the
/// background, so the first leaderboard request does not pay the one-time
/// scan over years of hours. Fractional zones are remembered as bad at once.
pub(super) async fn prewarm_tz_cache(pool: &PgPool) {
    let tz = crate::spend::local_tz();
    let Ok(mut conn) = pool.acquire().await else { return };
    let now: Option<String> = sqlx::query_scalar("SELECT (now() AT TIME ZONE 'UTC')::text")
        .fetch_optional(&mut *conn)
        .await
        .ok()
        .flatten();
    let Some(now) = now.as_deref().and_then(|s| parse_utc(s).ok()) else { return };
    let start = floor_hour(now - ChronoDuration::days(365 * 5));
    let end = floor_hour(now) + ChronoDuration::hours(25);
    let _ = tz_whole_hours(&mut conn, &tz, start, end).await;
}

#[cfg(test)]
pub(super) fn reset_tz_cache() {
    *TZ_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Who a key belongs to, or None for the proxy's own keys (skipped).
pub(super) fn owner_of(api_key: &Option<String>, umap: &HashMap<String, String>) -> Option<String> {
    match api_key {
        Some(k) if crate::spend::NON_USER_KEYS.contains(&k.as_str()) => None,
        Some(k) => Some(umap.get(k).cloned().unwrap_or_else(|| "unknown".to_string())),
        // Python: None is not in _NON_USER_KEYS, umap.get(None) → 'unknown'.
        None => Some("unknown".to_string()),
    }
}

/// Today's local date and the UTC instant of local midnight `back` days ago,
/// from Postgres (the portal image carries no time zone database). Without
/// the database, UTC's today — only the empty grid's dates depend on it.
pub(super) async fn local_today(pool: Option<&PgPool>, tz: &str, back: i64) -> (NaiveDate, Option<String>) {
    if let Some(pool) = pool {
        let row: Result<(String, String), _> = sqlx::query_as(
            "SELECT (now() AT TIME ZONE $1)::date::text, \
             ((((now() AT TIME ZONE $1)::date - $2::int)::timestamp AT TIME ZONE $1) AT TIME ZONE 'UTC')::text",
        )
        .bind(tz)
        .bind(back as i32)
        .fetch_one(pool)
        .await;
        if let Ok((today, since)) = row {
            if let Ok(d) = NaiveDate::parse_from_str(&today, "%Y-%m-%d") {
                return (d, Some(since));
            }
        }
    }
    (chrono::Utc::now().date_naive(), None)
}

pub(super) fn iso(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect()
    }

    fn dt(s: &str) -> NaiveDateTime {
        parse_utc(s).unwrap()
    }

    #[test]
    fn owner_of_skips_proxy_keys_and_maps_unknown() {
        let umap = map(&[("key-alice", "alice")]);
        assert_eq!(owner_of(&Some("litellm_proxy_master_key".into()), &umap), None);
        assert_eq!(owner_of(&Some("None".into()), &umap), None);
        assert_eq!(owner_of(&Some(String::new()), &umap), None);
        assert_eq!(owner_of(&Some("key-alice".into()), &umap).as_deref(), Some("alice"));
        assert_eq!(owner_of(&Some("key-unknown".into()), &umap).as_deref(), Some("unknown"));
        assert_eq!(owner_of(&None, &umap).as_deref(), Some("unknown"));
    }

    #[test]
    fn token_sql_is_a_guarded_case_expression() {
        let sql = spend_token_sql("metadata->'x'");
        assert!(sql.starts_with("(CASE WHEN (metadata->'x') ~"));
        assert!(sql.contains("::numeric::bigint"));
        assert!(sql.contains("ELSE 0 END)"));
        let (read, creation) = spend_cache_sql();
        assert!(read.contains("cached_tokens") && read.contains("cache_read_input_tokens"));
        assert!(creation.contains("cache_write_tokens") && creation.contains("cache_creation_input_tokens"));
    }

    #[test]
    fn identifiers_are_quoted_for_any_schema_name() {
        assert_eq!(quote_ident("public"), "\"public\"");
        assert_eq!(quote_ident("odd\"name"), "\"odd\"\"name\"");
        assert_eq!(qualified("litellm", "ranking_rollup"), "\"litellm\".\"ranking_rollup\"");
        assert_eq!(schema_prefix("litellm"), "\"litellm\".");
    }

    #[test]
    fn parse_utc_accepts_plain_and_fractional_timestamps() {
        assert_eq!(dt("2026-07-01 17:00:00"), dt("2026-07-01 17:00:00"));
        assert_eq!(parse_utc("2026-07-01 17:00:00.123456").unwrap(), dt("2026-07-01 17:00:00.123456"));
        assert!(parse_utc("nope").is_err());
    }

    #[test]
    fn tz_missing_verifies_only_the_unseen_edges() {
        let lo = dt("2026-01-01 00:00:00");
        let hi = dt("2026-01-02 00:00:00");
        // First window: verify everything.
        let (ranges, next) = tz_missing(None, lo, hi);
        assert_eq!(ranges, vec![(lo, hi)]);
        assert_eq!(next, Some((lo, hi)));
        // Inside the verified interval: nothing to verify.
        let mid = dt("2026-01-01 12:00:00");
        let (ranges, _) = tz_missing(Some(TzState::Verified { lo, hi }), mid, hi);
        assert!(ranges.is_empty());
        // Extending forward: only the new tail.
        let new_hi = dt("2026-01-02 03:00:00");
        let (ranges, next) = tz_missing(Some(TzState::Verified { lo, hi }), hi, new_hi);
        assert_eq!(ranges, vec![(hi, new_hi)]);
        assert_eq!(next, Some((lo, new_hi)));
        // Extending both ways (year/all window moves): both edges.
        let old_lo = dt("2025-12-31 00:00:00");
        let (ranges, next) = tz_missing(Some(TzState::Verified { lo, hi }), old_lo, new_hi);
        assert_eq!(ranges, vec![(old_lo, lo), (hi, new_hi)]);
        assert_eq!(next, Some((old_lo, new_hi)));
        // A truly disjoint window re-verifies the gap instead of trusting it.
        let later = dt("2026-01-05 00:00:00");
        let (ranges, next) = tz_missing(Some(TzState::Verified { lo, hi }), later, later + ChronoDuration::hours(24));
        assert_eq!(ranges, vec![(lo, later + ChronoDuration::hours(24))]);
        assert_eq!(next, Some((lo, later + ChronoDuration::hours(24))));
        // Touching the interval on either side extends only the new edge.
        let (ranges, next) = tz_missing(Some(TzState::Verified { lo, hi }), hi, hi + ChronoDuration::hours(2));
        assert_eq!(ranges, vec![(hi, hi + ChronoDuration::hours(2))]);
        assert_eq!(next, Some((lo, hi + ChronoDuration::hours(2))));
        let before = lo - ChronoDuration::hours(2);
        let (ranges, next) = tz_missing(Some(TzState::Verified { lo, hi }), before, lo);
        assert_eq!(ranges, vec![(before, lo)]);
        assert_eq!(next, Some((before, hi)));
        // Bad stays bad.
        let (ranges, next) = tz_missing(Some(TzState::Bad), lo, hi);
        assert!(ranges.is_empty() && next.is_none());
    }
}
