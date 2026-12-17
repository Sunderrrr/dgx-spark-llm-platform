//! Maintained leaderboard rollup, stored in LiteLLM's Postgres database.
//!
//! `LiteLLM_SpendLogs` is append-mostly and its rows carry large JSONB usage
//! blocks: recomputing a year or all-time leaderboard from it takes ten seconds
//! and grows with history. This module keeps two narrow, trigger-maintained
//! tables next to it:
//!
//!   - `ranking_rollup`: one row per (UTC hour, api_key, model_group, model)
//!     with the integer components the leaderboard sums (`prompt`,
//!     `completion`, `cache_read`, `cache_creation`, `regular`, `requests`) and
//!     the number of stored rows (`entries`). The common case (hour-aligned
//!     period boundaries: day, year, all, and the full hours of week/month) is
//!     answered from here in a few milliseconds.
//!   - `ranking_events`: the same rows one by one, indexed on `start_time`.
//!     Rolling week/month boundaries (`now() - 7/30 days`) fall inside an hour;
//!     the partial boundary hour is read from here, so the window stays exact
//!     to the microsecond without touching the wide SpendLogs rows.
//!
//! Rows that cannot influence the ranking are not stored: a non-successful
//! request with zero prompt, completion, cache-read and cache-creation tokens
//! contributes 0 to every sum, 0 requests, 0 cost and no model entry. Unknown
//! keys produce millions of such rows (failed probes), so they are dropped.
//! Rows belonging to a key known to LiteLLM are kept even when empty: their
//! first-seen bucket participates in the stable tie order of the leaderboard.
//!
//! Ownership and permissions: the portal connects with the same `litellm` role
//! as the gateway, so it owns `LiteLLM_SpendLogs` and may create the rollup
//! tables and the trigger. If a deployment uses a read-only role, setup fails
//! cleanly, logs one warning and the leaderboard keeps using the direct path.
//! Nothing is deployed or changed by this module until `spawn_rollup_setup` is
//! called (or a leaderboard request lazily starts it).

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::NaiveDateTime;
use sqlx::{Connection, PgConnection, PgPool};
use tracing::{debug, info, warn};

use super::sql::{Fetched, ModelRow, PrevRow, RankingRow, Window};

/// Bump when the rollup tables or trigger semantics change: a mismatch drops
/// the rollup objects and rebuilds them from `LiteLLM_SpendLogs`.
const SCHEMA_VERSION: &str = "1";
/// `api_key` is NOT NULL in LiteLLM's schema; this sentinel keeps a hypothetical
/// NULL attributable to "unknown" through the rollup primary key.
const NULL_API_KEY: &str = "__ranking_null_api_key__";
const TRIGGER_SYNC: &str = "ranking_spendlogs_sync";
const TRIGGER_TRUNCATE: &str = "ranking_spendlogs_truncate";
/// `hashtext('ranking_rollup_setup')` equivalent, kept as a literal so the lock
/// key does not depend on the server's hash function.
const ADVISORY_LOCK: i64 = 0x7261_6e6b_696e_675f;

static READY: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicBool = AtomicBool::new(false);

/// Whether the rollup fast path is configured on (default; `RANKING_ROLLUP=off`
/// is the rollback switch, no schema drop needed).
pub(super) fn enabled() -> bool {
    std::env::var("RANKING_ROLLUP").map(|v| v != "off").unwrap_or(true)
}

/// The reaper seam (`DGX_NO_REAPER=1`) disables background maintenance, as for
/// the other background jobs. Ranking then stays on the direct path.
fn background_allowed() -> bool {
    std::env::var("DGX_NO_REAPER").as_deref() != Ok("1")
}

/// Start the rollup setup/backfill and its periodic verification in the
/// background. Idempotent and non-blocking: safe to call from `main` at startup
/// and from the request path; does nothing without a spend pool, under
/// `DGX_NO_REAPER=1`, or when `RANKING_ROLLUP=off`.
pub fn spawn_rollup_setup(spend: Option<PgPool>) {
    if !enabled() || !background_allowed() {
        return;
    }
    let Some(pool) = spend else { return };
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    tokio::spawn(async move {
        info!("ranking rollup: starting background setup");
        run_loop(pool).await;
    });
}

/// Lazy start from the request path, so the feature works even if `main.rs` does
/// not call `spawn_rollup_setup` (the hook only makes the first backfill start
/// at boot rather than at the first leaderboard request).
pub(super) fn ensure_started(pool: &PgPool) {
    if enabled() && background_allowed() {
        spawn_rollup_setup(Some(pool.clone()));
    }
}

pub(super) fn is_ready() -> bool {
    READY.load(Ordering::SeqCst)
}

/// A fast-path query failed (dropped table, lost connection, ...): stop using
/// the rollup immediately so the next requests take the direct path, and wake
/// the maintenance loop (it polls `READY` every second while waiting).
pub(super) fn mark_not_ready() {
    set_ready(false);
}

fn set_ready(ready: bool) {
    READY.store(ready, Ordering::SeqCst);
}

fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

enum SetupOutcome {
    Ready,
    Unavailable(String),
}

async fn run_loop(pool: PgPool) {
    let check_secs = env_u64("RANKING_ROLLUP_CHECK_SECS", 300);
    let mut force = std::env::var("RANKING_ROLLUP").map(|v| v == "rebuild").unwrap_or(false);
    let mut first = true;
    let mut was_ready = false;
    loop {
        let outcome = setup_once(&pool, force).await;
        let ready = matches!(outcome, Ok(SetupOutcome::Ready));
        match outcome {
            Ok(SetupOutcome::Ready) => {
                set_ready(true);
                if first || !was_ready {
                    info!("ranking rollup: ready (fast path enabled)");
                }
            }
            Ok(SetupOutcome::Unavailable(reason)) => {
                set_ready(false);
                if first || was_ready {
                    warn!("ranking rollup: unavailable ({reason}); leaderboard keeps the direct path");
                } else {
                    debug!("ranking rollup: still unavailable ({reason})");
                }
            }
            Err(e) => {
                set_ready(false);
                if first || was_ready {
                    warn!("ranking rollup: setup failed ({e}); leaderboard keeps the direct path");
                } else {
                    debug!("ranking rollup: setup still failing ({e})");
                }
            }
        }
        was_ready = ready;
        force = false;
        first = false;
        if check_secs == 0 {
            break;
        }
        // A first backfill that failed or raced with LiteLLM migrations retries
        // quickly; once ready, verification runs at the configured cadence.
        let wait = if ready { check_secs } else { check_secs.min(30).max(5) };
        if ready {
            let mut slept = 0u64;
            while slept < wait && READY.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_secs(1)).await;
                slept += 1;
            }
        } else {
            tokio::time::sleep(Duration::from_secs(wait)).await;
        }
    }
}

async fn setup_once(pool: &PgPool, force_rebuild: bool) -> Result<SetupOutcome, sqlx::Error> {
    let mut conn = pool.acquire().await?;
    let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
        .bind(ADVISORY_LOCK)
        .fetch_one(&mut *conn)
        .await?;
    if !locked {
        return Ok(SetupOutcome::Unavailable("another setup is running".into()));
    }
    let out = setup_locked(&mut conn, force_rebuild).await;
    let _ = sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(ADVISORY_LOCK)
        .execute(&mut *conn)
        .await;
    out
}

async fn setup_locked(conn: &mut PgConnection, force_rebuild: bool) -> Result<SetupOutcome, sqlx::Error> {
    let has_logs: bool = sqlx::query_scalar("SELECT to_regclass('\"LiteLLM_SpendLogs\"') IS NOT NULL")
        .fetch_one(&mut *conn)
        .await?;
    if !has_logs {
        return Ok(SetupOutcome::Unavailable("LiteLLM_SpendLogs is missing".into()));
    }
    let has_tokens: bool =
        sqlx::query_scalar("SELECT to_regclass('\"LiteLLM_VerificationToken\"') IS NOT NULL")
            .fetch_one(&mut *conn)
            .await?;
    if !has_tokens {
        return Ok(SetupOutcome::Unavailable("LiteLLM_VerificationToken is missing".into()));
    }

    let meta_exists: bool = sqlx::query_scalar("SELECT to_regclass('ranking_rollup_meta') IS NOT NULL")
        .fetch_one(&mut *conn)
        .await?;
    let tables_exist: bool = sqlx::query_scalar(
        "SELECT to_regclass('ranking_rollup') IS NOT NULL AND to_regclass('ranking_events') IS NOT NULL",
    )
    .fetch_one(&mut *conn)
    .await?;
    let triggers: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_trigger WHERE tgrelid = '\"LiteLLM_SpendLogs\"'::regclass \
         AND NOT tgisinternal AND tgname IN ($1, $2)",
    )
    .bind(TRIGGER_SYNC)
    .bind(TRIGGER_TRUNCATE)
    .fetch_one(&mut *conn)
    .await?;
    let meta_version: Option<String> = if meta_exists {
        sqlx::query_scalar("SELECT value FROM ranking_rollup_meta WHERE key = 'schema_version'")
            .fetch_optional(&mut *conn)
            .await?
    } else {
        None
    };
    let meta_ready: Option<String> = if meta_exists {
        sqlx::query_scalar("SELECT value FROM ranking_rollup_meta WHERE key = 'ready'")
            .fetch_optional(&mut *conn)
            .await?
    } else {
        None
    };

    let mut needs_backfill = force_rebuild;
    if meta_version.as_deref() != Some(SCHEMA_VERSION) {
        set_ready(false);
        drop_objects(conn).await?;
        needs_backfill = true;
    } else {
        if !tables_exist || triggers != 2 || meta_ready.as_deref() != Some("1") {
            needs_backfill = true;
        }
    }

    if needs_backfill {
        set_ready(false);
    }

    // Ensure the objects exist (idempotent; the trigger is installed before any
    // backfill so no write during the rebuild can be missed).
    ensure_objects(conn).await?;
    set_meta(conn, "schema_version", SCHEMA_VERSION).await?;

    if needs_backfill {
        set_meta(conn, "ready", "0").await?;
        let started = std::time::Instant::now();
        let (chunks, rows) = backfill(conn).await?;
        set_meta(conn, "ready", "1").await?;
        set_meta(conn, "backfilled_at", &chrono::Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string()).await?;
        let _ = sqlx::query("ANALYZE ranking_rollup").execute(&mut *conn).await;
        let _ = sqlx::query("ANALYZE ranking_events").execute(&mut *conn).await;
        info!(
            "ranking rollup: backfilled {} stored rows in {} chunks ({:.1} s)",
            rows,
            chunks,
            started.elapsed().as_secs_f64()
        );
        return Ok(SetupOutcome::Ready);
    }

    match verify(conn).await? {
        Verify::Ok => Ok(SetupOutcome::Ready),
        Verify::Mismatch(reason) => {
            warn!("ranking rollup: consistency check failed ({reason}); rebuilding");
            set_ready(false);
            set_meta(conn, "ready", "0").await?;
            let (chunks, rows) = backfill(conn).await?;
            set_meta(conn, "ready", "1").await?;
            set_meta(conn, "backfilled_at", &chrono::Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string()).await?;
            let _ = sqlx::query("ANALYZE ranking_rollup").execute(&mut *conn).await;
            let _ = sqlx::query("ANALYZE ranking_events").execute(&mut *conn).await;
            info!("ranking rollup: rebuilt {} stored rows in {} chunks", rows, chunks);
            Ok(SetupOutcome::Ready)
        }
    }
}

async fn set_meta(conn: &mut PgConnection, key: &str, value: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO ranking_rollup_meta (key, value) VALUES ($1, $2) \
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value",
    )
    .bind(key)
    .bind(value)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

enum Verify {
    Ok,
    Mismatch(String),
}

async fn verify(conn: &mut PgConnection) -> Result<Verify, sqlx::Error> {
    let triggers: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_trigger WHERE tgrelid = '\"LiteLLM_SpendLogs\"'::regclass \
         AND NOT tgisinternal AND tgname IN ($1, $2)",
    )
    .bind(TRIGGER_SYNC)
    .bind(TRIGGER_TRUNCATE)
    .fetch_one(&mut *conn)
    .await?;
    if triggers != 2 {
        return Ok(Verify::Mismatch(format!("{triggers}/2 triggers present")));
    }
    let row: (i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT r.rp, r.rc, r.rr, r.re, e.en, e.ep, e.ec, e.er, s.sp, s.sc, s.sr \
         FROM (SELECT COALESCE(SUM(prompt), 0)::bigint rp, COALESCE(SUM(completion), 0)::bigint rc, \
                      COALESCE(SUM(requests), 0)::bigint rr, COALESCE(SUM(entries), 0)::bigint re FROM ranking_rollup) r, \
              (SELECT COUNT(*) en, COALESCE(SUM(prompt), 0)::bigint ep, COALESCE(SUM(completion), 0)::bigint ec, \
                      COALESCE(SUM(requests), 0)::bigint er FROM ranking_events) e, \
              (SELECT COALESCE(SUM(prompt_tokens), 0)::bigint sp, COALESCE(SUM(completion_tokens), 0)::bigint sc, \
                      COUNT(*) FILTER (WHERE status = 'success') sr FROM \"LiteLLM_SpendLogs\") s",
    )
    .fetch_one(&mut *conn)
    .await?;
    let (rp, rc, rr, re, en, ep, ec, er, sp, sc, sr) = row;
    if rp == ep && ep == sp && rc == ec && ec == sc && rr == er && er == sr && re == en {
        Ok(Verify::Ok)
    } else {
        Ok(Verify::Mismatch(format!(
            "rollup=({rp},{rc},{rr},{re}) events=({ep},{ec},{er},{en}) spendlogs=({sp},{sc},{sr})"
        )))
    }
}

/// Drop only the objects this module owns. Used on a schema-version mismatch so
/// the tables are rebuilt with the current shape; safe when nothing exists yet.
async fn drop_objects(conn: &mut PgConnection) -> Result<(), sqlx::Error> {
    let mut tx = conn.begin().await?;
    sqlx::query("SET LOCAL client_min_messages = warning").execute(&mut *tx).await?;
    for sql in [
        "DROP TRIGGER IF EXISTS ranking_spendlogs_sync ON \"LiteLLM_SpendLogs\"",
        "DROP TRIGGER IF EXISTS ranking_spendlogs_truncate ON \"LiteLLM_SpendLogs\"",
        "DROP FUNCTION IF EXISTS ranking_spendlogs_sync()",
        "DROP FUNCTION IF EXISTS ranking_spendlogs_truncate()",
        "DROP FUNCTION IF EXISTS ranking_rollup_add(timestamp, text, text, text, bigint, bigint, bigint, bigint, bigint, bigint, bigint, integer)",
        "DROP VIEW IF EXISTS ranking_known_tokens",
        "DROP TABLE IF EXISTS ranking_events",
        "DROP TABLE IF EXISTS ranking_rollup",
        "DROP TABLE IF EXISTS ranking_rollup_meta",
        "DROP FUNCTION IF EXISTS ranking_token(text)",
    ] {
        sqlx::query(sql).execute(&mut *tx).await?;
    }
    tx.commit().await
}

/// Create or refresh the rollup objects. The token view is rebuilt from the
/// token tables that currently exist; tables/indexes are `IF NOT EXISTS`, and
/// the trigger is created only when missing (or after `drop_objects`), so a
/// steady restart never opens a gap in trigger coverage.
async fn ensure_objects(conn: &mut PgConnection) -> Result<(), sqlx::Error> {
    let deprecated: bool = sqlx::query_scalar(
        "SELECT to_regclass('\"LiteLLM_DeprecatedVerificationToken\"') IS NOT NULL",
    )
    .fetch_one(&mut *conn)
    .await?;
    let deleted: bool = sqlx::query_scalar(
        "SELECT to_regclass('\"LiteLLM_DeletedVerificationToken\"') IS NOT NULL",
    )
    .fetch_one(&mut *conn)
    .await?;
    let mut view = String::from(
        "CREATE OR REPLACE VIEW ranking_known_tokens AS \
         SELECT token FROM \"LiteLLM_VerificationToken\"",
    );
    if deleted {
        view.push_str(" UNION SELECT token FROM \"LiteLLM_DeletedVerificationToken\"");
    }
    if deprecated {
        view.push_str(" UNION SELECT token FROM \"LiteLLM_DeprecatedVerificationToken\"");
    }
    let mut tx = conn.begin().await?;
    sqlx::query("SET LOCAL client_min_messages = warning").execute(&mut *tx).await?;
    sqlx::query(&view).execute(&mut *tx).await?;
    for sql in [DDL_ROLLUP, DDL_EVENTS, DDL_META, DDL_INDEX, DDL_TOKEN_FN, DDL_ROLLUP_ADD, DDL_SYNC_FN, DDL_TRUNCATE_FN] {
        sqlx::query(sql).execute(&mut *tx).await?;
    }
    let triggers: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_trigger WHERE tgrelid = '\"LiteLLM_SpendLogs\"'::regclass \
         AND NOT tgisinternal AND tgname IN ($1, $2)",
    )
    .bind(TRIGGER_SYNC)
    .bind(TRIGGER_TRUNCATE)
    .fetch_one(&mut *tx)
    .await?;
    if triggers != 2 {
        for sql in [
            "DROP TRIGGER IF EXISTS ranking_spendlogs_sync ON \"LiteLLM_SpendLogs\"",
            "DROP TRIGGER IF EXISTS ranking_spendlogs_truncate ON \"LiteLLM_SpendLogs\"",
            DDL_TRIGGER_SYNC,
            DDL_TRIGGER_TRUNCATE,
        ] {
            sqlx::query(sql).execute(&mut *tx).await?;
        }
    }
    tx.commit().await
}

/// Idempotent chunked backfill. Each chunk is one transaction:
///   - a SHARE lock on `LiteLLM_SpendLogs` freezes writes for the chunk (and
///     waits for in-flight writers first), so no row inserted or updated during
///     the chunk can be missed or double-counted;
///   - the chunk's range is deleted from both rollup tables, then rebuilt from
///     the frozen snapshot.
/// Re-running from the start is safe: a range is always replaced as a whole.
/// Rows written after a chunk commits fire the trigger and add themselves.
async fn backfill(conn: &mut PgConnection) -> Result<(u64, u64), sqlx::Error> {
    let source: (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT date_trunc('hour', MIN(\"startTime\"))::text, date_trunc('hour', MAX(\"startTime\"))::text \
         FROM \"LiteLLM_SpendLogs\"",
    )
    .fetch_one(&mut *conn)
    .await?;
    if source.0.is_none() {
        let mut tx = conn.begin().await?;
        sqlx::query("TRUNCATE ranking_events, ranking_rollup").execute(&mut *tx).await?;
        tx.commit().await?;
        return Ok((0, 0));
    }
    // Cover every bucket present in the rollup tables too, so a rebuild also
    // removes stale rows left outside the source's current min/max (rows that
    // were deleted at the edges, or synthetic zero rows from an old test).
    let bounds: (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT date_trunc('hour', LEAST( \
             (SELECT MIN(\"startTime\") FROM \"LiteLLM_SpendLogs\"), \
             (SELECT MIN(start_time) FROM ranking_events), \
             (SELECT MIN(bucket) FROM ranking_rollup)))::text, \
         date_trunc('hour', GREATEST( \
             (SELECT MAX(\"startTime\") FROM \"LiteLLM_SpendLogs\"), \
             (SELECT MAX(start_time) FROM ranking_events), \
             (SELECT MAX(bucket) FROM ranking_rollup)))::text",
    )
    .fetch_one(&mut *conn)
    .await?;
    let (Some(min_s), Some(max_s)) = bounds else { return Ok((0, 0)) };
    let min = parse_bound(&min_s).map_err(|e| sqlx::Error::Protocol(format!("bad min startTime {min_s}: {e}")))?;
    let max = parse_bound(&max_s).map_err(|e| sqlx::Error::Protocol(format!("bad max startTime {max_s}: {e}")))?;
    let step_hours = env_u64("RANKING_ROLLUP_CHUNK_HOURS", 6).clamp(1, 168) as i64;
    let mut chunks = 0u64;
    let mut rows = 0u64;
    for (a, b) in chunk_ranges(min, max, step_hours) {
        let mut tx = conn.begin().await?;
        for sql in [
            "SET LOCAL jit = off",
            "SET LOCAL enable_seqscan = off",
            "SET LOCAL lock_timeout = '5s'",
            "SET LOCAL statement_timeout = '60s'",
        ] {
            sqlx::query(sql).execute(&mut *tx).await?;
        }
        sqlx::query("LOCK TABLE \"LiteLLM_SpendLogs\" IN SHARE MODE").execute(&mut *tx).await?;
        sqlx::query("DELETE FROM ranking_rollup WHERE bucket >= $1::timestamp AND bucket < $2::timestamp")
            .bind(&a)
            .bind(&b)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM ranking_events WHERE start_time >= $1::timestamp AND start_time < $2::timestamp")
            .bind(&a)
            .bind(&b)
            .execute(&mut *tx)
            .await?;
        let (n_events, _n_rollup): (i64, i64) = sqlx::query_as(SQL_BACKFILL_CHUNK)
            .bind(&a)
            .bind(&b)
            .fetch_one(&mut *tx)
            .await?;
        tx.commit().await?;
        chunks += 1;
        rows += n_events.max(0) as u64;
        if chunks % 25 == 0 {
            debug!("ranking rollup: backfill progress {chunks} chunks, {rows} rows");
        }
    }
    Ok((chunks, rows))
}

/// Parse the `::text` form of `date_trunc('hour', ...)`, with or without a
/// fractional part (a `timestamp(3)` renders `.000` only when non-zero).
fn parse_bound(s: &str) -> Result<NaiveDateTime, chrono::ParseError> {
    NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S")
        .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f"))
}

/// Split the inclusive hour-truncated range `[min, max]` into contiguous
/// half-open chunks of at most `step_hours` hours. The last chunk is clipped to
/// `max + 1 hour`, so a range of one hour yields one chunk. Pure: the backfill
/// uses the returned strings as SQL bounds.
fn chunk_ranges(min: NaiveDateTime, max: NaiveDateTime, step_hours: i64) -> Vec<(String, String)> {
    let step = chrono::Duration::hours(step_hours.max(1));
    let end = max + chrono::Duration::hours(1);
    let mut out = Vec::new();
    let mut at = min;
    while at < end {
        let next = (at + step).min(end);
        out.push((at.format("%Y-%m-%d %H:%M:%S").to_string(), next.format("%Y-%m-%d %H:%M:%S").to_string()));
        at = next;
    }
    out
}

/// Read the three leaderboard shapes from the rollup tables. The caller has
/// checked that the rollup is ready and that the display zone is whole-hour, so
/// every UTC hour maps wholly into one local hour/day/month.
pub(super) async fn fetch(
    pool: &PgPool,
    w: &Window,
    period: &str,
    tz: &str,
    model: Option<&str>,
) -> Result<Fetched, sqlx::Error> {
    let mut tx = pool.begin().await?;
    // JIT compilation costs more than these small queries; disable it and make
    // sure the boundary reads use the start_time index on ranking_events.
    sqlx::query("SET LOCAL jit = off").execute(&mut *tx).await?;
    sqlx::query("SET LOCAL enable_seqscan = off").execute(&mut *tx).await?;

    let current = fetch_current(&mut tx, w, period, tz, model).await?;
    let previous = if period == "all" { Vec::new() } else { fetch_previous(&mut tx, w, model).await? };
    let models = fetch_models(&mut tx, w).await?;
    tx.commit().await?;
    Ok(Fetched { current, previous, models })
}

async fn fetch_current(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    w: &Window,
    period: &str,
    tz: &str,
    model: Option<&str>,
) -> Result<Vec<RankingRow>, sqlx::Error> {
    let filter = if model.is_some() { " AND model_group = $3" } else { "" };
    let sql = format!(
        "WITH f AS (SELECT $2::timestamp AS cur, \
           CASE WHEN $2::timestamp = date_trunc('hour', $2::timestamp) THEN $2::timestamp \
                ELSE date_trunc('hour', $2::timestamp) + interval '1 hour' END AS full_start) \
         SELECT b::text, api_key, model_group, model, SUM(p)::bigint, SUM(c)::bigint, SUM(cr)::bigint, SUM(cc)::bigint, SUM(pr)::bigint, SUM(n)::bigint \
         FROM ( \
           SELECT {b_rollup} AS b, \
                  CASE WHEN owner_key = '{NULL_API_KEY}' THEN NULL ELSE owner_key END AS api_key, \
                  model_group, model, prompt AS p, completion AS c, cache_read AS cr, cache_creation AS cc, \
                  regular AS pr, requests AS n \
           FROM ranking_rollup, f WHERE bucket >= f.full_start{filter} \
           UNION ALL \
           SELECT {b_events} AS b, \
                  CASE WHEN owner_key = '{NULL_API_KEY}' THEN NULL ELSE owner_key END AS api_key, \
                  model_group, model, prompt, completion, cache_read, cache_creation, regular, requests \
           FROM ranking_events, f WHERE start_time >= f.cur AND start_time < f.full_start{filter} \
         ) u GROUP BY b, api_key, model_group, model ORDER BY b, api_key, model_group, model",
        b_rollup = bucket_expr("bucket", period),
        b_events = bucket_expr("start_time", period),
    );
    let mut q = sqlx::query_as::<_, RankingRow>(&sql).bind(tz).bind(&w.cur_utc);
    if let Some(m) = model {
        q = q.bind(m);
    }
    q.fetch_all(&mut **tx).await
}

async fn fetch_previous(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    w: &Window,
    model: Option<&str>,
) -> Result<Vec<PrevRow>, sqlx::Error> {
    let filter = if model.is_some() { " AND model_group = $3" } else { "" };
    let sql = format!(
        "WITH b AS (SELECT $1::timestamp AS prev, $2::timestamp AS cur, \
           CASE WHEN $1::timestamp = date_trunc('hour', $1::timestamp) THEN $1::timestamp \
                ELSE date_trunc('hour', $1::timestamp) + interval '1 hour' END AS prev_ceil, \
           date_trunc('hour', $2::timestamp) AS cur_floor) \
         SELECT api_key, SUM(p)::bigint, SUM(c)::bigint, SUM(n)::bigint \
         FROM ( \
           SELECT CASE WHEN owner_key = '{NULL_API_KEY}' THEN NULL ELSE owner_key END AS api_key, \
                  prompt AS p, completion AS c, requests AS n \
           FROM ranking_rollup, b WHERE bucket >= b.prev_ceil AND bucket < b.cur_floor{filter} \
           UNION ALL \
           SELECT CASE WHEN owner_key = '{NULL_API_KEY}' THEN NULL ELSE owner_key END AS api_key, \
                  prompt, completion, requests \
           FROM ranking_events, b WHERE start_time >= b.prev AND start_time < LEAST(b.prev_ceil, b.cur){filter} \
           UNION ALL \
           SELECT CASE WHEN owner_key = '{NULL_API_KEY}' THEN NULL ELSE owner_key END AS api_key, \
                  prompt, completion, requests \
           FROM ranking_events, b WHERE start_time >= GREATEST(b.cur_floor, b.prev_ceil) AND start_time < b.cur{filter} \
         ) u GROUP BY api_key ORDER BY api_key",
    );
    let mut q = sqlx::query_as::<_, PrevRow>(&sql).bind(&w.prev_utc).bind(&w.cur_utc);
    if let Some(m) = model {
        q = q.bind(m);
    }
    q.fetch_all(&mut **tx).await
}

async fn fetch_models(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    w: &Window,
) -> Result<Vec<ModelRow>, sqlx::Error> {
    let sql = format!(
        "WITH f AS (SELECT $1::timestamp AS cur, \
           CASE WHEN $1::timestamp = date_trunc('hour', $1::timestamp) THEN $1::timestamp \
                ELSE date_trunc('hour', $1::timestamp) + interval '1 hour' END AS full_start) \
         SELECT model_group, SUM(n)::bigint, SUM(t)::bigint FROM ( \
           SELECT model_group, requests AS n, (prompt + completion) AS t \
           FROM ranking_rollup, f WHERE bucket >= f.full_start AND model_group <> '' \
           UNION ALL \
           SELECT model_group, requests, (prompt + completion) \
           FROM ranking_events, f WHERE start_time >= f.cur AND start_time < f.full_start AND model_group <> '' \
         ) u GROUP BY model_group ORDER BY model_group",
    );
    sqlx::query_as::<_, ModelRow>(&sql).bind(&w.cur_utc).fetch_all(&mut **tx).await
}

/// Local bucket of a UTC timestamp column, exactly as the direct query computes
/// `b` from `startTime`: local hour (day), local date (week/month), local month
/// start (year/all).
fn bucket_expr(col: &str, period: &str) -> String {
    let local = format!("((({col}) AT TIME ZONE 'UTC') AT TIME ZONE $1)");
    match period {
        "day" => format!("EXTRACT(HOUR FROM {local})::int"),
        "week" | "month" => format!("{local}::date"),
        _ => format!("date_trunc('month', {local})::date"),
    }
}

const DDL_ROLLUP: &str = r#"
CREATE TABLE IF NOT EXISTS ranking_rollup (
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

const DDL_EVENTS: &str = r#"
CREATE TABLE IF NOT EXISTS ranking_events (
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

const DDL_META: &str = r#"
CREATE TABLE IF NOT EXISTS ranking_rollup_meta (
    key text PRIMARY KEY,
    value text NOT NULL
)
"#;

const DDL_INDEX: &str =
    "CREATE INDEX IF NOT EXISTS ranking_events_start_time_idx ON ranking_events (start_time)";

const DDL_TOKEN_FN: &str = r#"
CREATE OR REPLACE FUNCTION ranking_token(v text) RETURNS bigint
LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
    SELECT CASE WHEN v ~ '^[0-9]{1,18}(\.[0-9]+)?$' THEN v::numeric::bigint ELSE 0 END
$$
"#;

const DDL_ROLLUP_ADD: &str = r#"
CREATE OR REPLACE FUNCTION ranking_rollup_add(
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
) RETURNS void LANGUAGE sql AS $$
    INSERT INTO ranking_rollup (bucket, owner_key, model_group, model, prompt, completion, cache_read, cache_creation, regular, requests, entries)
    VALUES (p_bucket, p_owner, p_group, p_model,
            p_sign * p_prompt, p_sign * p_completion, p_sign * p_cache_read, p_sign * p_cache_creation,
            p_sign * p_regular, p_sign * p_requests, p_sign * p_entries)
    ON CONFLICT (bucket, owner_key, model_group, model) DO UPDATE SET
        prompt = ranking_rollup.prompt + EXCLUDED.prompt,
        completion = ranking_rollup.completion + EXCLUDED.completion,
        cache_read = ranking_rollup.cache_read + EXCLUDED.cache_read,
        cache_creation = ranking_rollup.cache_creation + EXCLUDED.cache_creation,
        regular = ranking_rollup.regular + EXCLUDED.regular,
        requests = ranking_rollup.requests + EXCLUDED.requests,
        entries = ranking_rollup.entries + EXCLUDED.entries
$$
"#;

const DDL_SYNC_FN: &str = r#"
CREATE OR REPLACE FUNCTION ranking_spendlogs_sync() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
    v_old ranking_events%ROWTYPE;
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
        DELETE FROM ranking_events WHERE request_id = OLD.request_id RETURNING * INTO v_old;
        IF FOUND THEN
            PERFORM ranking_rollup_add(date_trunc('hour', v_old.start_time), v_old.owner_key, v_old.model_group, v_old.model,
                v_old.prompt, v_old.completion, v_old.cache_read, v_old.cache_creation, v_old.regular, v_old.requests, 1, -1);
        END IF;
    END IF;
    IF TG_OP IN ('INSERT', 'UPDATE') THEN
        v_cr := GREATEST(
            ranking_token(NEW.metadata->'usage_object'->'prompt_tokens_details'->>'cached_tokens'),
            ranking_token(NEW.metadata->'usage_object'->>'cache_read_input_tokens'));
        v_cc := GREATEST(
            ranking_token(NEW.metadata->'usage_object'->'prompt_tokens_details'->>'cache_write_tokens'),
            ranking_token(NEW.metadata->'usage_object'->'prompt_tokens_details'->>'cache_creation_tokens'),
            ranking_token(NEW.metadata->'usage_object'->>'cache_creation_input_tokens'));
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
            v_known := EXISTS (SELECT 1 FROM ranking_known_tokens k WHERE k.token = NEW.api_key);
        END IF;
        IF v_relevant OR v_known THEN
            -- An INSERT after a manual re-run (same request_id) must replace,
            -- never double-add.
            DELETE FROM ranking_events WHERE request_id = NEW.request_id RETURNING * INTO v_old;
            IF FOUND THEN
                PERFORM ranking_rollup_add(date_trunc('hour', v_old.start_time), v_old.owner_key, v_old.model_group, v_old.model,
                    v_old.prompt, v_old.completion, v_old.cache_read, v_old.cache_creation, v_old.regular, v_old.requests, 1, -1);
            END IF;
            INSERT INTO ranking_events (request_id, start_time, owner_key, model_group, model, prompt, completion, cache_read, cache_creation, regular, requests)
            VALUES (NEW.request_id, NEW."startTime", v_owner, v_group, v_model, v_prompt, v_completion, v_cr, v_cc, v_regular, v_requests);
            PERFORM ranking_rollup_add(date_trunc('hour', NEW."startTime"), v_owner, v_group, v_model,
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

const DDL_TRUNCATE_FN: &str = r#"
CREATE OR REPLACE FUNCTION ranking_spendlogs_truncate() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
    TRUNCATE ranking_events, ranking_rollup;
    RETURN NULL;
EXCEPTION WHEN OTHERS THEN
    RAISE WARNING 'ranking rollup truncate sync failed: %', SQLERRM;
    RETURN NULL;
END;
$$
"#;

const DDL_TRIGGER_SYNC: &str = r#"
CREATE TRIGGER ranking_spendlogs_sync
AFTER INSERT OR UPDATE OR DELETE ON "LiteLLM_SpendLogs"
FOR EACH ROW EXECUTE FUNCTION ranking_spendlogs_sync()
"#;

const DDL_TRIGGER_TRUNCATE: &str = r#"
CREATE TRIGGER ranking_spendlogs_truncate
AFTER TRUNCATE ON "LiteLLM_SpendLogs"
FOR EACH STATEMENT EXECUTE FUNCTION ranking_spendlogs_truncate()
"#;

const SQL_BACKFILL_CHUNK: &str = r#"
WITH raw AS MATERIALIZED (
    SELECT s.request_id, s."startTime" AS start_time, s.api_key,
           COALESCE(s.model_group, '') AS model_group, COALESCE(s.model, '') AS model,
           COALESCE(s.prompt_tokens, 0) AS prompt, COALESCE(s.completion_tokens, 0) AS completion,
           GREATEST(
               ranking_token(s.metadata->'usage_object'->'prompt_tokens_details'->>'cached_tokens'),
               ranking_token(s.metadata->'usage_object'->>'cache_read_input_tokens')) AS cache_read,
           GREATEST(
               ranking_token(s.metadata->'usage_object'->'prompt_tokens_details'->>'cache_write_tokens'),
               ranking_token(s.metadata->'usage_object'->'prompt_tokens_details'->>'cache_creation_tokens'),
               ranking_token(s.metadata->'usage_object'->>'cache_creation_input_tokens')) AS cache_creation,
           s.status
    FROM "LiteLLM_SpendLogs" s
    WHERE s."startTime" >= $1::timestamp AND s."startTime" < $2::timestamp
), rows AS MATERIALIZED (
    SELECT request_id, start_time,
           COALESCE(api_key, '__ranking_null_api_key__') AS owner_key,
           model_group, model, prompt, completion, cache_read, cache_creation, status
    FROM raw
    WHERE prompt <> 0 OR completion <> 0 OR cache_read <> 0 OR cache_creation <> 0 OR status = 'success'
       OR EXISTS (SELECT 1 FROM ranking_known_tokens k WHERE k.token = raw.api_key)
), events AS (
    INSERT INTO ranking_events (request_id, start_time, owner_key, model_group, model, prompt, completion, cache_read, cache_creation, regular, requests)
    SELECT request_id, start_time, owner_key, model_group, model, prompt, completion, cache_read, cache_creation,
           GREATEST(prompt - cache_read - cache_creation, 0),
           CASE WHEN status = 'success' THEN 1 ELSE 0 END
    FROM rows
    RETURNING 1
), rollup AS (
    INSERT INTO ranking_rollup (bucket, owner_key, model_group, model, prompt, completion, cache_read, cache_creation, regular, requests, entries)
    SELECT date_trunc('hour', start_time), owner_key, model_group, model,
           SUM(prompt)::bigint, SUM(completion)::bigint, SUM(cache_read)::bigint, SUM(cache_creation)::bigint,
           SUM(GREATEST(prompt - cache_read - cache_creation, 0))::bigint,
           SUM(CASE WHEN status = 'success' THEN 1 ELSE 0 END)::bigint,
           COUNT(*)::bigint
    FROM rows GROUP BY 1,2,3,4
    RETURNING 1
)
SELECT (SELECT count(*) FROM events), (SELECT count(*) FROM rollup)
"#;


#[cfg(test)]
mod tests {
    use super::*;

    fn dt(s: &str) -> NaiveDateTime {
        parse_bound(s).unwrap()
    }

    #[test]
    fn parse_bound_accepts_plain_and_fractional_timestamps() {
        assert_eq!(parse_bound("2026-07-01 17:00:00").unwrap(), dt("2026-07-01 17:00:00"));
        assert_eq!(parse_bound("2026-07-01 17:00:00.000").unwrap(), dt("2026-07-01 17:00:00"));
        assert!(parse_bound("not a timestamp").is_err());
    }

    #[test]
    fn chunk_ranges_cover_the_range_without_gaps_or_overlap() {
        let chunks = chunk_ranges(dt("2026-07-01 00:00:00"), dt("2026-07-01 06:00:00"), 6);
        assert_eq!(
            chunks,
            vec![
                ("2026-07-01 00:00:00".to_string(), "2026-07-01 06:00:00".to_string()),
                ("2026-07-01 06:00:00".to_string(), "2026-07-01 07:00:00".to_string()),
            ]
        );
        // Every boundary is contiguous and the end is max + 1 hour.
        for w in chunks.windows(2) {
            assert_eq!(w[0].1, w[1].0);
        }
        assert_eq!(chunks.last().unwrap().1, "2026-07-01 07:00:00");
    }

    #[test]
    fn chunk_ranges_clip_the_last_chunk_and_handle_a_single_hour() {
        let one = chunk_ranges(dt("2026-12-08 22:00:00"), dt("2026-12-08 22:00:00"), 6);
        assert_eq!(one, vec![("2026-12-08 22:00:00".to_string(), "2026-12-08 23:00:00".to_string())]);
        let four = chunk_ranges(dt("2026-12-08 00:00:00"), dt("2026-12-08 03:00:00"), 2);
        assert_eq!(four.len(), 2);
        assert_eq!(four[0].1, "2026-12-08 02:00:00");
        assert_eq!(four[1], ("2026-12-08 02:00:00".to_string(), "2026-12-08 04:00:00".to_string()));
    }

    #[test]
    fn bucket_expr_matches_the_direct_query_shapes() {
        assert!(bucket_expr("bucket", "day").contains("EXTRACT(HOUR FROM"));
        assert!(bucket_expr("bucket", "week").ends_with("::date"));
        assert!(bucket_expr("bucket", "month").ends_with("::date"));
        assert!(bucket_expr("start_time", "year").contains("date_trunc('month'"));
        assert!(bucket_expr("start_time", "all").contains("date_trunc('month'"));
    }
}

#[cfg(test)]
mod parity_tests {
    //! Gated tests that need a real Postgres snapshot (a clone of LiteLLM's
    //! database). They are skipped unless `RANKING_PARITY_DSN` is set:
    //!
    //!   RANKING_PARITY_DSN=postgresql://.../ranking_parity \
    //!   RANKING_PARITY_PORTAL_DB=/path/to/portal.db \
    //!   cargo test --lib ranking::rollup::parity_tests -- --test-threads=1 --nocapture
    //!
    //! The snapshot is only read by the parity test. The trigger/attribution
    //! test inserts rows whose `request_id` starts with `rank-parity-` and
    //! removes them again; run it against a clone, never the live database.

    use super::*;
    use crate::db::Database;
    use crate::ranking::{prices, ranking_inner};
    use serde_json::{json, Value};

    fn parity_env() -> Option<(String, String)> {
        let dsn = std::env::var("RANKING_PARITY_DSN").ok().filter(|s| !s.is_empty())?;
        let portal = std::env::var("RANKING_PARITY_PORTAL_DB").ok().filter(|s| !s.is_empty())?;
        Some((dsn, portal))
    }

    async fn ready_pool(dsn: &str) -> PgPool {
        let pool = PgPool::connect(dsn).await.expect("connect Postgres snapshot");
        let out = setup_once(&pool, false).await.expect("ranking rollup setup");
        assert!(matches!(out, SetupOutcome::Ready), "rollup setup did not become ready");
        pool
    }

    /// Compare the fast and direct paths; retry once because a rolling
    /// week/month boundary can move between two sequential calls.
    async fn check(db: &Database, pool: &PgPool, price: &Value, period: &str, metric: &str, model: Option<&str>, by: &str) {
        let mut last = None;
        for _ in 0..2 {
            let fast = ranking_inner(db, pool, period, None, metric, model, by, price, true).await.expect("fast path");
            let slow = ranking_inner(db, pool, period, None, metric, model, by, price, false).await.expect("direct path");
            if fast == slow {
                return;
            }
            last = Some((fast, slow));
        }
        let (fast, slow) = last.unwrap();
        assert_eq!(fast, slow, "parity mismatch for period={period} metric={metric} by={by} model={model:?}");
    }

    #[tokio::test]
    async fn parity_against_direct_path_on_snapshot() {
        let Some((dsn, portal)) = parity_env() else {
            eprintln!("skipping parity test (RANKING_PARITY_DSN / RANKING_PARITY_PORTAL_DB unset)");
            return;
        };
        let pool = ready_pool(&dsn).await;
        // Work on a copy so the test cannot contend with a running portal on the
        // snapshot's SQLite file.
        let dir = std::env::temp_dir().join(format!("portal-ranking-parity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let copy = dir.join("portal.db");
        std::fs::copy(&portal, &copy).unwrap();
        let db = Database::new(&format!("sqlite:{}", copy.display())).await.expect("open portal snapshot");
        let price = prices(&db).await;
        let mut checked = 0usize;
        for period in ["day", "week", "month", "year", "all"] {
            for metric in ["total", "completion", "prompt", "requests", "per_request"] {
                for by in ["account", "group"] {
                    check(&db, &pool, &price, period, metric, None, by).await;
                    checked += 1;
                }
            }
        }
        // Model filter: real model groups from the rollup plus a missing one.
        let models: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT model_group FROM ranking_events WHERE model_group <> '' ORDER BY model_group LIMIT 3",
        )
        .fetch_all(&pool)
        .await
        .expect("read model groups");
        let mut filters = models;
        filters.push("no-such-model".into());
        for m in filters {
            for period in ["day", "week", "month", "year", "all"] {
                check(&db, &pool, &price, period, "total", Some(&m), "account").await;
                checked += 1;
            }
        }
        eprintln!("parity: {checked} combinations identical between rollup and direct paths");
        let _ = std::fs::remove_dir_all(&dir);
    }

    async fn temp_db(dir: &std::path::Path) -> Database {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).unwrap();
        Database::new(&format!("sqlite:{}/t.db", dir.display())).await.unwrap()
    }

    async fn seed_accounts(db: &Database) {
        sqlx::query(
            "INSERT INTO local_users (username, password_hash, fullname, is_admin, group_name, enabled, created_at) \
             VALUES ('alice', 'x', 'Alice', 0, 'grp', 1, '2026-01-01T00:00:00'), \
                    ('bob', 'x', 'Bob', 0, NULL, 1, '2026-01-01T00:00:00')",
        )
        .execute(db.pool())
        .await
        .unwrap();
    }

    async fn insert_spend(
        pool: &PgPool,
        request_id: &str,
        api_key: &str,
        prompt: i32,
        completion: i32,
        cached: i32,
        model_group: &str,
        status: &str,
        start: &str,
    ) {
        let metadata = json!({"usage_object": {"prompt_tokens_details": {"cached_tokens": cached}}});
        sqlx::query(
            "INSERT INTO \"LiteLLM_SpendLogs\" (request_id, call_type, api_key, spend, total_tokens, prompt_tokens, \
             completion_tokens, \"startTime\", \"endTime\", model, model_group, metadata, status) \
             VALUES ($1, 'completion', $2, 0, $3, $4, $5, $6::timestamp, $6::timestamp, 'openai/rank-parity', $7, $8::jsonb, $9)",
        )
        .bind(request_id)
        .bind(api_key)
        .bind(prompt + completion)
        .bind(prompt)
        .bind(completion)
        .bind(start)
        .bind(model_group)
        .bind(metadata.to_string())
        .bind(status)
        .execute(pool)
        .await
        .expect("insert synthetic SpendLogs row");
    }

    async fn cleanup(pool: &PgPool) {
        let _ = sqlx::query("DELETE FROM \"LiteLLM_SpendLogs\" WHERE request_id LIKE 'rank-parity-%'").execute(pool).await;
        let _ = sqlx::query("DELETE FROM \"LiteLLM_VerificationToken\" WHERE token LIKE 'rank-parity-%'").execute(pool).await;
        crate::spend::reset_key_cache();
    }

    #[tokio::test]
    async fn trigger_zero_rows_skip_keys_ties_and_historical_attribution() {
        let Some((dsn, _portal)) = parity_env() else {
            eprintln!("skipping trigger/attribution test (RANKING_PARITY_DSN unset)");
            return;
        };
        let pool = ready_pool(&dsn).await;
        cleanup(&pool).await;
        let dir = std::env::temp_dir().join(format!("portal-ranking-trig-{}", std::process::id()));
        let db = temp_db(&dir).await;
        seed_accounts(&db).await;
        let price = prices(&db).await;

        let now = chrono::Utc::now().naive_utc();
        let t = |minutes: i64| (now - chrono::Duration::minutes(minutes)).format("%Y-%m-%d %H:%M:%S%.3f").to_string();

        // 1. An unmapped key with tokens: both paths must see it as unattributed.
        insert_spend(&pool, "rank-parity-unknown", "rank-parity-key-unknown", 100, 20, 10, "rank-test-model", "success", &t(5)).await;
        check(&db, &pool, &price, "day", "total", None, "account").await;
        check(&db, &pool, &price, "all", "total", None, "account").await;

        // 2. The same key becomes mapped AFTER the row was stored: the rollup
        //    keeps the raw api_key, so historical rows follow the current map
        //    exactly like the direct path (no attribution drift).
        sqlx::query("INSERT INTO \"LiteLLM_VerificationToken\" (token, metadata) VALUES ('rank-parity-key-unknown', '{\"user\":\"alice\"}'::jsonb)")
            .execute(&pool)
            .await
            .unwrap();
        crate::spend::reset_key_cache();
        check(&db, &pool, &price, "day", "total", None, "account").await;
        check(&db, &pool, &price, "all", "total", None, "account").await;
        let row = ranking_inner(&db, &pool, "day", None, "total", None, "account", &price, true).await.unwrap();
        assert!(row["rows"].as_array().unwrap().iter().any(|r| r["username"] == "alice" && r["value"] == 120));

        // 3. Zero-token failure rows: a known key's row is kept (it can affect
        //    stable tie order), an unknown key's row is dropped. Both paths must
        //    produce the same JSON either way.
        sqlx::query("INSERT INTO \"LiteLLM_VerificationToken\" (token, metadata) VALUES ('rank-parity-key-bob', '{\"user\":\"bob\"}'::jsonb)")
            .execute(&pool)
            .await
            .unwrap();
        insert_spend(&pool, "rank-parity-bob-empty", "rank-parity-key-bob", 0, 0, 0, "", "failure", &t(6)).await;
        insert_spend(&pool, "rank-parity-unknown-empty", "rank-parity-key-unknown-2", 0, 0, 0, "", "failure", &t(7)).await;
        check(&db, &pool, &price, "day", "total", None, "account").await;
        check(&db, &pool, &price, "all", "requests", None, "account").await;
        let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM ranking_events WHERE request_id = 'rank-parity-bob-empty'")
            .fetch_one(&pool)
            .await
            .unwrap();
        let dropped: i64 = sqlx::query_scalar("SELECT count(*) FROM ranking_events WHERE request_id = 'rank-parity-unknown-empty'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!((kept, dropped), (1, 0));

        // 4. Proxy keys are skipped as owners but still count in the models list.
        insert_spend(&pool, "rank-parity-skip", "litellm_proxy_master_key", 10, 5, 0, "rank-test-model", "success", &t(8)).await;
        check(&db, &pool, &price, "day", "total", None, "account").await;
        check(&db, &pool, &price, "day", "total", Some("rank-test-model"), "account").await;
        let fast = ranking_inner(&db, &pool, "day", None, "total", None, "account", &price, true).await.unwrap();
        let models = fast["models"].as_array().unwrap();
        assert!(models.iter().any(|m| m["model"] == "rank-test-model" && m["requests"] == 2));

        // 5. UPDATE and DELETE keep both tables in sync; a tied pair must keep a
        //    deterministic order on both paths.
        sqlx::query("UPDATE \"LiteLLM_SpendLogs\" SET prompt_tokens = 50, completion_tokens = 10, status = 'failure' WHERE request_id = 'rank-parity-skip'")
            .execute(&pool)
            .await
            .unwrap();
        check(&db, &pool, &price, "day", "total", None, "account").await;
        sqlx::query("DELETE FROM \"LiteLLM_SpendLogs\" WHERE request_id = 'rank-parity-skip'").execute(&pool).await.unwrap();
        check(&db, &pool, &price, "day", "total", None, "account").await;

        // Cleanup and verify the rollup equals the source again.
        cleanup(&pool).await;
        let mut conn = pool.acquire().await.unwrap();
        assert!(matches!(verify(&mut conn).await.unwrap(), Verify::Ok), "rollup drifted after cleanup");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
