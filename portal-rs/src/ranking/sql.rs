//! Shared SQL helpers and row shapes for the leaderboard's two data paths:
//! the direct SpendLogs computation (`fallback`) and the maintained rollup
//! (`rollup`). Both feed the same Rust aggregation in `ranking.rs`, so the
//! window, owner mapping and coercion rules live here once.

use std::collections::HashMap;

use chrono::{Datelike, NaiveDate};
use sqlx::PgPool;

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

/// The period's window, computed by Postgres in local wall-clock time exactly
/// as ranking._window does with Python's aware datetimes. `tz_whole_hour` says
/// whether the display zone's offset from UTC is a whole number of hours, the
/// condition under which one UTC hour maps wholly into one local hour/day/month
/// (the rollup's bucket-to-trend mapping). A zone with a fractional-hour offset
/// falls back to the direct computation rather than mis-bucketing.
pub(super) struct Window {
    pub cur_utc: String,
    pub prev_utc: String,
    pub buckets: Vec<String>,
    pub bucket_sql: &'static str,
    pub tz_whole_hour: bool,
}

pub(super) async fn window(pool: &PgPool, period: &str, tz: &str) -> Result<Window, sqlx::Error> {
    let (cur, prev) = match period {
        "week" => ("l - interval '7 days'", "l - interval '14 days'"),
        "month" => ("l - interval '30 days'", "l - interval '60 days'"),
        "year" => (
            "date_trunc('month', l) - interval '11 months'",
            "date_trunc('month', l) - interval '23 months'",
        ),
        "all" => (
            "date_trunc('month', COALESCE((SELECT MIN(\"startTime\") FROM \"LiteLLM_SpendLogs\")::date, l::date)::timestamp)",
            "date_trunc('month', COALESCE((SELECT MIN(\"startTime\") FROM \"LiteLLM_SpendLogs\")::date, l::date)::timestamp)",
        ),
        _ => ("date_trunc('day', l)", "date_trunc('day', l) - interval '1 day'"),
    };
    let sql = format!(
        "WITH n AS (SELECT (now() AT TIME ZONE $1) AS l), w AS (SELECT l, {cur} AS cur, {prev} AS prev FROM n) \
         SELECT ((cur AT TIME ZONE $1) AT TIME ZONE 'UTC')::text, ((prev AT TIME ZONE $1) AT TIME ZONE 'UTC')::text, \
         l::date::text, cur::date::text, \
         (EXTRACT(EPOCH FROM ((now() AT TIME ZONE $1) - (now() AT TIME ZONE 'UTC')))::bigint % 3600) = 0 FROM w"
    );
    let (cur_utc, prev_utc, today, cur_date, tz_whole_hour): (String, String, String, String, bool) =
        sqlx::query_as(&sql).bind(tz).fetch_one(pool).await?;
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
    Ok(Window { cur_utc, prev_utc, buckets, bucket_sql, tz_whole_hour })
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
}
