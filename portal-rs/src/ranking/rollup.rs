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
//! Schema safety: the objects are created in the schema that holds
//! `LiteLLM_SpendLogs` (resolved from the catalog, not assumed to be `public`),
//! every query qualifies its tables with that schema, and the trigger functions
//! pin `search_path` to it. A shadowing schema on the connection cannot make the
//! trigger update one table while the portal reads another.
//!
//! Backfill: one-hour chunks with a `LOCK TABLE ... IN SHARE MODE NOWAIT`
//! per chunk. If a chunk cannot take the lock the task backs off and retries;
//! after a bounded retry budget it pauses and the maintenance loop resumes
//! from the persisted `backfill_cursor`. When all chunks are done the rollup is
//! verified and the fast path is enabled; until then requests use the direct
//! path.
//!
//! Ownership and permissions: the portal connects with the same `litellm` role
//! as the gateway, so it owns `LiteLLM_SpendLogs` and may create the rollup
//! tables and the trigger. If a deployment uses a read-only role, setup fails
//! cleanly, logs one warning and the leaderboard keeps using the direct path.
//! Nothing is deployed or changed by this module until `spawn_rollup_setup` is
//! called (or a leaderboard request lazily starts it).

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use chrono::NaiveDateTime;
use sqlx::{Connection, PgConnection, PgPool};
use tracing::{debug, info, warn};

use super::sql::{self, Fetched, ModelRow, PrevRow, RankingRow, Window};

mod ddl;
#[cfg(test)]
mod tests;

/// Bump when the rollup tables or trigger semantics change: a mismatch drops
/// the rollup objects and rebuilds them from `LiteLLM_SpendLogs`.
const SCHEMA_VERSION: &str = "2";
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
static TZ_WARMED: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
pub(super) static DDL_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(test)]
pub(super) static VERIFY_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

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
/// the rollup immediately so the next requests take the direct path. The
/// maintenance loop probes lightly and backs off; it does not run the full
/// verify/DDL on every wake unless objects are missing or the periodic check is
/// due.
pub(super) fn mark_not_ready() {
    set_ready(false);
}

fn set_ready(ready: bool) {
    READY.store(ready, Ordering::SeqCst);
}

fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

/// The schema being maintained, quoted once for SQL interpolation.
struct Ctx {
    schema: String,
}

impl Ctx {
    fn new(schema: String) -> Self {
        Self { schema }
    }

    /// `"schema"."relation"`.
    fn q(&self, name: &str) -> String {
        sql::qualified(&self.schema, name)
    }

    /// Render a template: `@S@` becomes `"schema".`, `@Q@` becomes `"schema"`.
    /// Only compile-time templates and the catalog-resolved schema (quoted via
    /// `quote_ident`) are interpolated, so query callers wrap the result in
    /// `AssertSqlSafe`.
    fn render(&self, template: &str) -> String {
        template
            .replace("@S@", &sql::schema_prefix(&self.schema))
            .replace("@Q@", &sql::quote_ident(&self.schema))
    }

    fn logs(&self) -> String {
        self.q("LiteLLM_SpendLogs")
    }
}

enum SetupOutcome {
    Ready,
    Unavailable(String),
}

/// What `setup_locked` has to do for one maintenance pass. Pure, so the
/// "periodic verify does not recreate objects" rule is unit-tested.
#[derive(Debug, PartialEq)]
struct Plan {
    needs_ddl: bool,
    needs_backfill: bool,
    resume: bool,
    verify: bool,
}

fn plan(
    meta_version: Option<&str>,
    meta_ready: Option<&str>,
    tables_exist: bool,
    objects_present: bool,
    triggers: i64,
    force_rebuild: bool,
) -> Plan {
    if meta_version != Some(SCHEMA_VERSION) {
        return Plan { needs_ddl: true, needs_backfill: true, resume: false, verify: false };
    }
    if !tables_exist || !objects_present || triggers != 2 {
        // Missing tables/objects/triggers: repair the shape and rebuild because
        // rows written while the trigger was absent may have been missed.
        return Plan { needs_ddl: true, needs_backfill: true, resume: false, verify: false };
    }
    if force_rebuild {
        return Plan { needs_ddl: false, needs_backfill: true, resume: false, verify: false };
    }
    if meta_ready != Some("1") {
        // Interrupted backfill: objects and triggers are present, so resume from
        // the persisted cursor instead of recreating anything.
        return Plan { needs_ddl: false, needs_backfill: true, resume: true, verify: false };
    }
    // Steady state: a periodic consistency check only; no DDL, no writes.
    Plan { needs_ddl: false, needs_backfill: false, resume: false, verify: true }
}

/// Options for a backfill chunk blocked by gateway writes.
#[derive(Clone, Copy, Debug)]
struct LockRetry {
    attempts: u32,
    initial: Duration,
    max: Duration,
}

impl Default for LockRetry {
    fn default() -> Self {
        Self { attempts: 12, initial: Duration::from_millis(50), max: Duration::from_secs(2) }
    }
}

fn backoff_step(current: Duration, max: Duration) -> Duration {
    (current * 2).min(max)
}

fn is_lock_unavailable(e: &sqlx::Error) -> bool {
    matches!(e, sqlx::Error::Database(db) if db.code().as_deref() == Some("55P03"))
}

enum BackfillOutcome {
    Completed { chunks: u64, rows: u64 },
    Paused { chunks: u64, rows: u64, chunk: String },
}

async fn run_loop(pool: PgPool) {
    let check_secs = env_u64("RANKING_ROLLUP_CHECK_SECS", 300);
    let mut force = std::env::var("RANKING_ROLLUP").map(|v| v == "rebuild").unwrap_or(false);
    if check_secs == 0 {
        // Single-shot mode: one setup attempt, no periodic maintenance. Used by
        // local benchmarks and tests; production keeps the default loop.
        let outcome = setup_once(&pool, force).await;
        let ready = matches!(outcome, Ok(SetupOutcome::Ready));
        log_outcome(&outcome, true, false);
        set_ready(ready);
        if ready {
            warm_tz_once(&pool).await;
        }
        return;
    }
    let mut was_ready = false;
    let mut last_restore: Option<Instant> = None;
    let mut flap_backoff = Duration::from_millis(250);
    loop {
        let outcome = setup_once(&pool, force).await;
        let ready = matches!(outcome, Ok(SetupOutcome::Ready));
        log_outcome(&outcome, last_restore.is_none() && !was_ready, was_ready);
        set_ready(ready);
        if ready {
            warm_tz_once(&pool).await;
            last_restore = None;
            flap_backoff = Duration::from_millis(250);
        }
        was_ready = ready;
        force = false;
        let wait = if ready { check_secs } else { check_secs.min(30).max(5) };
        let next_check = Instant::now() + Duration::from_secs(wait);

        // Wait for the next periodic check, or react when a fast-path query
        // clears READY. A wake only runs a lightweight probe; the full
        // verify/DDL runs when the probe reports missing objects or when the
        // periodic check is due. Repeated flaps grow a backoff.
        loop {
            let now = Instant::now();
            if now >= next_check {
                break;
            }
            let step = (next_check - now).min(Duration::from_millis(250));
            tokio::time::sleep(step).await;
            if READY.load(Ordering::SeqCst) {
                continue;
            }
            if !was_ready {
                // Not ready after a failed/paused setup: wait for the retry.
                continue;
            }
            let flapping = last_restore.is_some_and(|t| t.elapsed() < Duration::from_secs(10));
            let mut backoff = if flapping { flap_backoff } else { Duration::from_millis(250) };
            let mut restored = false;
            loop {
                if Instant::now() >= next_check {
                    break;
                }
                tokio::time::sleep(backoff).await;
                match probe_ready(&pool).await {
                    Ok(true) => {
                        if flapping {
                            flap_backoff = backoff_step(flap_backoff, Duration::from_secs(30));
                        } else {
                            flap_backoff = Duration::from_millis(250);
                        }
                        last_restore = Some(Instant::now());
                        set_ready(true);
                        restored = true;
                        break;
                    }
                    Ok(false) => {
                        // Structural problem (missing tables/objects/triggers or
                        // meta not ready): let the full setup repair it.
                        break;
                    }
                    Err(e) => {
                        debug!("ranking rollup: readiness probe failed: {e}");
                        backoff = backoff_step(backoff, Duration::from_secs(30));
                    }
                }
            }
            if restored {
                was_ready = true;
                continue;
            }
            was_ready = false;
            break;
        }
    }
}

fn log_outcome(outcome: &Result<SetupOutcome, sqlx::Error>, first: bool, was_ready: bool) {
    match outcome {
        Ok(SetupOutcome::Ready) => {
            if first || !was_ready {
                info!("ranking rollup: ready (fast path enabled)");
            }
        }
        Ok(SetupOutcome::Unavailable(reason)) => {
            if first || was_ready {
                warn!("ranking rollup: unavailable ({reason}); leaderboard keeps the direct path");
            } else {
                debug!("ranking rollup: still unavailable ({reason})");
            }
        }
        Err(e) => {
            if first || was_ready {
                warn!("ranking rollup: setup failed ({e}); leaderboard keeps the direct path");
            } else {
                debug!("ranking rollup: setup still failing ({e})");
            }
        }
    }
}

async fn warm_tz_once(pool: &PgPool) {
    if TZ_WARMED.swap(true, Ordering::SeqCst) {
        return;
    }
    sql::prewarm_tz_cache(pool).await;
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

/// Resolved qualified names of the LiteLLM token tables (their own schema is
/// resolved too, in case a deployment moved them).
struct TokenTables {
    verification: String,
    deleted: Option<String>,
    deprecated: Option<String>,
}

async fn resolve_token_table(
    conn: &mut PgConnection,
    name: &str,
) -> Result<Option<String>, sqlx::Error> {
    let schema = sql::relation_schema(&mut *conn, name).await?;
    Ok(schema.map(|s| sql::qualified(&s, name)))
}

async fn token_tables(conn: &mut PgConnection) -> Result<Option<TokenTables>, sqlx::Error> {
    let verification = match resolve_token_table(&mut *conn, "LiteLLM_VerificationToken").await? {
        Some(q) => q,
        None => return Ok(None),
    };
    let deleted = resolve_token_table(&mut *conn, "LiteLLM_DeletedVerificationToken").await?;
    let deprecated = resolve_token_table(&mut *conn, "LiteLLM_DeprecatedVerificationToken").await?;
    Ok(Some(TokenTables { verification, deleted, deprecated }))
}

async fn tables_exist(conn: &mut PgConnection, ctx: &Ctx) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT to_regclass($1) IS NOT NULL AND to_regclass($2) IS NOT NULL AND to_regclass($3) IS NOT NULL",
    )
    .bind(ctx.q("ranking_rollup"))
    .bind(ctx.q("ranking_events"))
    .bind(ctx.q("ranking_rollup_meta"))
    .fetch_one(&mut *conn)
    .await
}

async fn objects_present(conn: &mut PgConnection, ctx: &Ctx) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT to_regclass($1) IS NOT NULL AND \
         (SELECT count(DISTINCT p.proname) FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
          WHERE n.nspname = $2 AND p.proname IN ('ranking_token', 'ranking_rollup_add', \
                 'ranking_spendlogs_sync', 'ranking_spendlogs_truncate')) = 4",
    )
    .bind(ctx.q("ranking_known_tokens"))
    .bind(&ctx.schema)
    .fetch_one(&mut *conn)
    .await
}

async fn trigger_count(conn: &mut PgConnection, logs_q: &str) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT count(*) FROM pg_trigger WHERE tgrelid = to_regclass($1) \
         AND NOT tgisinternal AND tgname IN ($2, $3)",
    )
    .bind(logs_q)
    .bind(TRIGGER_SYNC)
    .bind(TRIGGER_TRUNCATE)
    .fetch_one(&mut *conn)
    .await
}

async fn meta_get(conn: &mut PgConnection, ctx: &Ctx, key: &str) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(ctx.render("SELECT value FROM @S@ranking_rollup_meta WHERE key = $1")))
        .bind(key)
        .fetch_optional(&mut *conn)
        .await
}

async fn set_meta(conn: &mut PgConnection, ctx: &Ctx, key: &str, value: &str) -> Result<(), sqlx::Error> {
    sqlx::query(sqlx::AssertSqlSafe(ctx.render(
        "INSERT INTO @S@ranking_rollup_meta (key, value) VALUES ($1, $2) \
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value",
    )))
    .bind(key)
    .bind(value)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn setup_locked(conn: &mut PgConnection, force_rebuild: bool) -> Result<SetupOutcome, sqlx::Error> {
    let schema = match sql::spendlogs_schema(&mut *conn).await? {
        Some(s) => s,
        None => return Ok(SetupOutcome::Unavailable("LiteLLM_SpendLogs is missing".into())),
    };
    let ctx = Ctx::new(schema);
    let tokens = match token_tables(&mut *conn).await? {
        Some(t) => t,
        None => return Ok(SetupOutcome::Unavailable("LiteLLM_VerificationToken is missing".into())),
    };
    let logs_q = ctx.logs();
    let tables = tables_exist(&mut *conn, &ctx).await?;
    let objects = objects_present(&mut *conn, &ctx).await?;
    let triggers = trigger_count(&mut *conn, &logs_q).await?;
    let (meta_version, meta_ready) = if tables {
        (
            meta_get(&mut *conn, &ctx, "schema_version").await?,
            meta_get(&mut *conn, &ctx, "ready").await?,
        )
    } else {
        (None, None)
    };
    let plan = plan(
        meta_version.as_deref(),
        meta_ready.as_deref(),
        tables,
        objects,
        triggers,
        force_rebuild,
    );

    if meta_version.as_deref() != Some(SCHEMA_VERSION) {
        set_ready(false);
        drop_objects(&mut *conn, &ctx).await?;
    }
    if plan.needs_ddl {
        set_ready(false);
        ensure_objects(&mut *conn, &ctx, &tokens).await?;
        set_meta(&mut *conn, &ctx, "schema_version", SCHEMA_VERSION).await?;
    }

    if plan.verify {
        match verify(&mut *conn, &ctx).await? {
            Verify::Ok => return Ok(SetupOutcome::Ready),
            Verify::MissingTriggers(n) => {
                warn!("ranking rollup: consistency check found {n}/2 triggers; reinstalling and rebuilding");
                set_ready(false);
                ensure_objects(&mut *conn, &ctx, &tokens).await?;
                return backfill_phase(&mut *conn, &ctx, false).await;
            }
            Verify::Mismatch(reason) => {
                warn!("ranking rollup: consistency check failed ({reason}); rebuilding");
                set_ready(false);
                return backfill_phase(&mut *conn, &ctx, false).await;
            }
        }
    }
    if plan.needs_backfill {
        set_ready(false);
        return backfill_phase(&mut *conn, &ctx, plan.resume).await;
    }
    Ok(SetupOutcome::Ready)
}

/// Run (or resume) the chunked backfill, then flip `ready`. On a lock pause the
/// cursor is already persisted; the caller returns Unavailable and retries on
/// its next cycle, resuming after the last committed chunk.
async fn backfill_phase(
    conn: &mut PgConnection,
    ctx: &Ctx,
    resume: bool,
) -> Result<SetupOutcome, sqlx::Error> {
    set_meta(conn, ctx, "ready", "0").await?;
    if !resume {
        sqlx::query(sqlx::AssertSqlSafe(ctx.render(ddl::SQL_CLEAR_CURSOR))).execute(&mut *conn).await?;
    }
    let step_hours = env_u64("RANKING_ROLLUP_CHUNK_HOURS", 1).clamp(1, 24) as i64;
    let started = Instant::now();
    match backfill(conn, ctx, resume, step_hours, LockRetry::default()).await? {
        BackfillOutcome::Completed { chunks, rows } => {
            set_meta(conn, ctx, "ready", "1").await?;
            set_meta(
                conn,
                ctx,
                "backfilled_at",
                &chrono::Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string(),
            )
            .await?;
            let _ = sqlx::query(sqlx::AssertSqlSafe(ctx.render(ddl::SQL_ANALYZE_ROLLUP))).execute(&mut *conn).await;
            let _ = sqlx::query(sqlx::AssertSqlSafe(ctx.render(ddl::SQL_ANALYZE_EVENTS))).execute(&mut *conn).await;
            info!(
                "ranking rollup: backfilled {} stored rows in {} chunks ({:.1} s)",
                rows,
                chunks,
                started.elapsed().as_secs_f64()
            );
            Ok(SetupOutcome::Ready)
        }
        BackfillOutcome::Paused { chunks, rows, chunk } => {
            warn!(
                "ranking rollup: backfill paused on SpendLogs lock at {chunk} after {chunks} chunks ({rows} rows) in {:.1} s; resuming next cycle",
                started.elapsed().as_secs_f64()
            );
            Ok(SetupOutcome::Unavailable(format!("backfill paused at {chunk}")))
        }
    }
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

/// Drop chunks already covered by a persisted cursor (chunks are contiguous
/// from the minimum bound, so everything with `end <= cursor` is complete).
fn pending_chunks(
    ranges: Vec<(String, String)>,
    cursor: Option<NaiveDateTime>,
) -> Vec<(String, String)> {
    match cursor {
        None => ranges,
        Some(c) => ranges
            .into_iter()
            .filter(|(_, b)| parse_bound(b).map(|end| end > c).unwrap_or(true))
            .collect(),
    }
}

/// Idempotent chunked backfill. Each chunk is one short transaction:
///   - a `NOWAIT` SHARE lock on `LiteLLM_SpendLogs` freezes writes for that one
///     hour (NOWAIT avoids queuing in front of gateway inserts; the caller
///     retries with backoff if a writer is in flight);
///   - the chunk's range is deleted from both rollup tables, then rebuilt from
///     the frozen snapshot, and the resume cursor is written atomically with
///     the data.
/// Re-running from the cursor is safe: ranges are replaced as a whole. Rows
/// written after a chunk commits fire the trigger and add themselves.
async fn backfill(
    conn: &mut PgConnection,
    ctx: &Ctx,
    resume: bool,
    step_hours: i64,
    retry: LockRetry,
) -> Result<BackfillOutcome, sqlx::Error> {
    let source: (Option<String>, Option<String>) =
        sqlx::query_as(sqlx::AssertSqlSafe(ctx.render(ddl::SQL_BOUNDS_SOURCE))).fetch_one(&mut *conn).await?;
    if source.0.is_none() {
        // Both fragments are quoted identifiers from `ctx.q`; no input.
        let clear = format!(
            "TRUNCATE {}, {}",
            ctx.q("ranking_events"),
            ctx.q("ranking_rollup")
        );
        let mut tx = conn.begin().await?;
        sqlx::query(sqlx::AssertSqlSafe(clear)).execute(&mut *tx).await?;
        sqlx::query(sqlx::AssertSqlSafe(ctx.render(ddl::SQL_CLEAR_CURSOR))).execute(&mut *tx).await?;
        tx.commit().await?;
        return Ok(BackfillOutcome::Completed { chunks: 0, rows: 0 });
    }
    // Cover every bucket present in the rollup tables too, so a rebuild also
    // removes stale rows left outside the source's current min/max.
    let bounds: (Option<String>, Option<String>) =
        sqlx::query_as(sqlx::AssertSqlSafe(ctx.render(ddl::SQL_BOUNDS))).fetch_one(&mut *conn).await?;
    let (Some(min_s), Some(max_s)) = bounds else {
        return Ok(BackfillOutcome::Completed { chunks: 0, rows: 0 });
    };
    let min = parse_bound(&min_s).map_err(|e| sqlx::Error::Protocol(format!("bad min startTime {min_s}: {e}")))?;
    let max = parse_bound(&max_s).map_err(|e| sqlx::Error::Protocol(format!("bad max startTime {max_s}: {e}")))?;

    let cursor = if resume {
        let raw: Option<String> =
            sqlx::query_scalar(sqlx::AssertSqlSafe(ctx.render(ddl::SQL_READ_CURSOR))).fetch_optional(&mut *conn).await?;
        match raw.as_deref().map(parse_bound) {
            Some(Ok(c)) => Some(c),
            Some(Err(e)) => {
                warn!("ranking rollup: unreadable backfill cursor ({e}); restarting backfill");
                None
            }
            None => None,
        }
    } else {
        None
    };
    let pending = pending_chunks(chunk_ranges(min, max, step_hours.max(1)), cursor);
    let mut chunks = 0u64;
    let mut rows = 0u64;
    let mut last_log = Instant::now();
    for (a, b) in pending {
        let mut attempt = 0u32;
        let mut backoff = retry.initial;
        loop {
            match try_chunk(conn, ctx, &a, &b).await {
                Ok((events, _rollup)) => {
                    chunks += 1;
                    rows += events.max(0) as u64;
                    break;
                }
                Err(e) if is_lock_unavailable(&e) => {
                    attempt += 1;
                    if attempt >= retry.attempts {
                        return Ok(BackfillOutcome::Paused { chunks, rows, chunk: a });
                    }
                    tokio::time::sleep(backoff).await;
                    backoff = backoff_step(backoff, retry.max);
                }
                Err(e) => return Err(e),
            }
        }
        if chunks % 500 == 0 || last_log.elapsed() >= Duration::from_secs(15) {
            debug!("ranking rollup: backfill progress {chunks} chunks, {rows} rows");
            last_log = Instant::now();
        }
    }
    Ok(BackfillOutcome::Completed { chunks, rows })
}

async fn try_chunk(
    conn: &mut PgConnection,
    ctx: &Ctx,
    a: &str,
    b: &str,
) -> Result<(i64, i64), sqlx::Error> {
    let mut tx = conn.begin().await?;
    let outcome: Result<(i64, i64), sqlx::Error> = async {
        // One round-trip for the session settings; NOWAIT lock fails fast with
        // SQLSTATE 55P03 when a gateway write is in flight, and the caller backs
        // off instead of aborting the whole backfill.
        sqlx::query(
            "SELECT set_config('jit', 'off', true), set_config('enable_seqscan', 'off', true), \
             set_config('statement_timeout', '60000', true)",
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query(sqlx::AssertSqlSafe(ctx.render(ddl::SQL_LOCK_CHUNK))).execute(&mut *tx).await?;
        // Both table names are quoted identifiers from `ctx.q`; bounds are bound.
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "DELETE FROM {} WHERE bucket >= $1::timestamp AND bucket < $2::timestamp",
            ctx.q("ranking_rollup")
        )))
        .bind(a)
        .bind(b)
        .execute(&mut *tx)
        .await?;
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "DELETE FROM {} WHERE start_time >= $1::timestamp AND start_time < $2::timestamp",
            ctx.q("ranking_events")
        )))
        .bind(a)
        .bind(b)
        .execute(&mut *tx)
        .await?;
        let (events, rollup, cursor): (i64, i64, i64) = sqlx::query_as(sqlx::AssertSqlSafe(ctx.render(ddl::SQL_BACKFILL_CHUNK)))
            .bind(a)
            .bind(b)
            .fetch_one(&mut *tx)
            .await?;
        if cursor != 1 {
            return Err(sqlx::Error::Protocol("backfill cursor was not persisted".into()));
        }
        Ok((events, rollup))
    }
    .await;
    match outcome {
        Ok(v) => {
            tx.commit().await?;
            Ok(v)
        }
        Err(e) => {
            let _ = tx.rollback().await;
            Err(e)
        }
    }
}

/// Create or refresh the rollup objects in the resolved schema. Only called
/// when objects/triggers are missing or the schema-version key changes: a
/// periodic consistency check never takes these table-level locks.
async fn ensure_objects(
    conn: &mut PgConnection,
    ctx: &Ctx,
    tokens: &TokenTables,
) -> Result<(), sqlx::Error> {
    #[cfg(test)]
    DDL_CALLS.fetch_add(1, Ordering::SeqCst);
    let mut view = format!(
        "CREATE OR REPLACE VIEW {} AS SELECT token FROM {}",
        ctx.q("ranking_known_tokens"),
        tokens.verification
    );
    if let Some(t) = &tokens.deleted {
        view.push_str(&format!(" UNION SELECT token FROM {t}"));
    }
    if let Some(t) = &tokens.deprecated {
        view.push_str(&format!(" UNION SELECT token FROM {t}"));
    }
    let mut tx = conn.begin().await?;
    sqlx::query("SET LOCAL client_min_messages = warning").execute(&mut *tx).await?;
    // `view` is built from quoted identifiers and fixed SQL text only.
    sqlx::query(sqlx::AssertSqlSafe(view)).execute(&mut *tx).await?;
    for template in [
        ddl::DDL_ROLLUP,
        ddl::DDL_EVENTS,
        ddl::DDL_META,
        ddl::DDL_INDEX,
        ddl::DDL_TOKEN_FN,
        ddl::DDL_ROLLUP_ADD,
        ddl::DDL_SYNC_FN,
        ddl::DDL_TRUNCATE_FN,
    ] {
        sqlx::query(sqlx::AssertSqlSafe(ctx.render(template))).execute(&mut *tx).await?;
    }
    let logs_q = ctx.logs();
    let triggers: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_trigger WHERE tgrelid = to_regclass($1) \
         AND NOT tgisinternal AND tgname IN ($2, $3)",
    )
    .bind(&logs_q)
    .bind(TRIGGER_SYNC)
    .bind(TRIGGER_TRUNCATE)
    .fetch_one(&mut *tx)
    .await?;
    if triggers != 2 {
        for template in [
            "DROP TRIGGER IF EXISTS ranking_spendlogs_sync ON @S@\"LiteLLM_SpendLogs\"",
            "DROP TRIGGER IF EXISTS ranking_spendlogs_truncate ON @S@\"LiteLLM_SpendLogs\"",
            ddl::DDL_TRIGGER_SYNC,
            ddl::DDL_TRIGGER_TRUNCATE,
        ] {
            sqlx::query(sqlx::AssertSqlSafe(ctx.render(template))).execute(&mut *tx).await?;
        }
    }
    tx.commit().await
}

/// Drop only the objects this module owns, in the resolved schema.
async fn drop_objects(conn: &mut PgConnection, ctx: &Ctx) -> Result<(), sqlx::Error> {
    let mut tx = conn.begin().await?;
    sqlx::query("SET LOCAL client_min_messages = warning").execute(&mut *tx).await?;
    for template in ddl::DROP_STMTS {
        sqlx::query(sqlx::AssertSqlSafe(ctx.render(template))).execute(&mut *tx).await?;
    }
    tx.commit().await
}

enum Verify {
    Ok,
    MissingTriggers(i64),
    Mismatch(String),
}

async fn verify(conn: &mut PgConnection, ctx: &Ctx) -> Result<Verify, sqlx::Error> {
    #[cfg(test)]
    VERIFY_CALLS.fetch_add(1, Ordering::SeqCst);
    let triggers = trigger_count(&mut *conn, &ctx.logs()).await?;
    if triggers != 2 {
        return Ok(Verify::MissingTriggers(triggers));
    }
    let row: (i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64) =
        sqlx::query_as(sqlx::AssertSqlSafe(ctx.render(ddl::SQL_VERIFY))).fetch_one(&mut *conn).await?;
    let (rp, rc, rr, re, en, ep, ec, er, sp, sc, sr) = row;
    if rp == ep && ep == sp && rc == ec && ec == sc && rr == er && er == sr && re == en {
        Ok(Verify::Ok)
    } else {
        Ok(Verify::Mismatch(format!(
            "rollup=({rp},{rc},{rr},{re}) events=({ep},{ec},{er},{en}) spendlogs=({sp},{sc},{sr})"
        )))
    }
}

/// Cheap readiness probe used when a fast-path query just failed: checks that
/// tables, view, functions, triggers and `ready` exist and that both tables are
/// readable with the columns the fetch SQL needs. It deliberately does not run
/// the SUM/COUNT consistency scan or any DDL.
async fn probe_ready(pool: &PgPool) -> Result<bool, sqlx::Error> {
    let mut conn = pool.acquire().await?;
    let schema = match sql::spendlogs_schema(&mut *conn).await? {
        Some(s) => s,
        None => return Ok(false),
    };
    let ctx = Ctx::new(schema);
    if !tables_exist(&mut *conn, &ctx).await? || !objects_present(&mut *conn, &ctx).await? {
        return Ok(false);
    }
    if trigger_count(&mut *conn, &ctx.logs()).await? != 2 {
        return Ok(false);
    }
    if meta_get(&mut *conn, &ctx, "ready").await?.as_deref() != Some("1") {
        return Ok(false);
    }
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT bucket, owner_key, model_group, model, prompt, completion, cache_read, cache_creation, regular, requests \
         FROM {} ORDER BY bucket LIMIT 1",
        ctx.q("ranking_rollup")
    )))
    .fetch_optional(&mut *conn)
    .await?;
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT start_time, owner_key, model_group, model, prompt, completion, cache_read, cache_creation, regular, requests \
         FROM {} ORDER BY start_time LIMIT 1",
        ctx.q("ranking_events")
    )))
    .fetch_optional(&mut *conn)
    .await?;
    Ok(true)
}

/// Read the three leaderboard shapes from the rollup tables. The caller has
/// checked that the rollup is ready and that the display zone is whole-hour
/// across the window, so every UTC hour maps wholly into one local month/day/hour.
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
    let sp = sql::schema_prefix(&w.schema);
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
           FROM {sp}ranking_rollup, f WHERE bucket >= f.full_start AND entries > 0{filter} \
           UNION ALL \
           SELECT {b_events} AS b, \
                  CASE WHEN owner_key = '{NULL_API_KEY}' THEN NULL ELSE owner_key END AS api_key, \
                  model_group, model, prompt, completion, cache_read, cache_creation, regular, requests \
           FROM {sp}ranking_events, f WHERE start_time >= f.cur AND start_time < f.full_start{filter} \
         ) u GROUP BY b, api_key, model_group, model ORDER BY b, api_key, model_group, model",
        b_rollup = bucket_expr("bucket", period),
        b_events = bucket_expr("start_time", period),
    );
    // Only compile-time SQL fragments and the quoted catalog schema are
    // interpolated; every value is bound.
    let mut q = sqlx::query_as::<_, RankingRow>(sqlx::AssertSqlSafe(sql)).bind(tz).bind(&w.cur_utc);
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
    let sp = sql::schema_prefix(&w.schema);
    let sql = format!(
        "WITH b AS (SELECT $1::timestamp AS prev, $2::timestamp AS cur, \
           CASE WHEN $1::timestamp = date_trunc('hour', $1::timestamp) THEN $1::timestamp \
                ELSE date_trunc('hour', $1::timestamp) + interval '1 hour' END AS prev_ceil, \
           date_trunc('hour', $2::timestamp) AS cur_floor) \
         SELECT api_key, SUM(p)::bigint, SUM(c)::bigint, SUM(n)::bigint \
         FROM ( \
           SELECT CASE WHEN owner_key = '{NULL_API_KEY}' THEN NULL ELSE owner_key END AS api_key, \
                  prompt AS p, completion AS c, requests AS n \
           FROM {sp}ranking_rollup, b WHERE bucket >= b.prev_ceil AND bucket < b.cur_floor AND entries > 0{filter} \
           UNION ALL \
           SELECT CASE WHEN owner_key = '{NULL_API_KEY}' THEN NULL ELSE owner_key END AS api_key, \
                  prompt, completion, requests \
           FROM {sp}ranking_events, b WHERE start_time >= b.prev AND start_time < LEAST(b.prev_ceil, b.cur){filter} \
           UNION ALL \
           SELECT CASE WHEN owner_key = '{NULL_API_KEY}' THEN NULL ELSE owner_key END AS api_key, \
                  prompt, completion, requests \
           FROM {sp}ranking_events, b WHERE start_time >= GREATEST(b.cur_floor, b.prev_ceil) AND start_time < b.cur{filter} \
         ) u GROUP BY api_key ORDER BY api_key",
    );
    let mut q = sqlx::query_as::<_, PrevRow>(sqlx::AssertSqlSafe(sql)).bind(&w.prev_utc).bind(&w.cur_utc);
    if let Some(m) = model {
        q = q.bind(m);
    }
    q.fetch_all(&mut **tx).await
}

async fn fetch_models(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    w: &Window,
) -> Result<Vec<ModelRow>, sqlx::Error> {
    let sp = sql::schema_prefix(&w.schema);
    let sql = format!(
        "WITH f AS (SELECT $1::timestamp AS cur, \
           CASE WHEN $1::timestamp = date_trunc('hour', $1::timestamp) THEN $1::timestamp \
                ELSE date_trunc('hour', $1::timestamp) + interval '1 hour' END AS full_start) \
         SELECT model_group, SUM(n)::bigint, SUM(t)::bigint FROM ( \
           SELECT model_group, requests AS n, (prompt + completion) AS t \
           FROM {sp}ranking_rollup, f WHERE bucket >= f.full_start AND entries > 0 AND model_group <> '' \
           UNION ALL \
           SELECT model_group, requests, (prompt + completion) \
           FROM {sp}ranking_events, f WHERE start_time >= f.cur AND start_time < f.full_start AND model_group <> '' \
         ) u GROUP BY model_group ORDER BY model_group",
    );
    sqlx::query_as::<_, ModelRow>(sqlx::AssertSqlSafe(sql)).bind(&w.cur_utc).fetch_all(&mut **tx).await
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
