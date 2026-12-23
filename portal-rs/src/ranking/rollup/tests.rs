use std::sync::atomic::Ordering;
use std::time::Duration;

use chrono::Timelike;
use serde_json::{json, Value};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::Connection;
use std::str::FromStr;

use super::*;
use crate::db::Database;
use crate::ranking::sql;
use crate::ranking::{prices, ranking_inner};

fn dt(s: &str) -> NaiveDateTime {
    parse_bound(s).unwrap()
}

#[test]
fn parse_bound_accepts_plain_and_fractional_timestamps() {
    assert_eq!(parse_bound("2026-07-01 17:00:00").unwrap(), dt("2026-07-01 17:00:00"));
    assert_eq!(parse_bound("2026-07-01 17:00:00.000").unwrap(), dt("2026-07-01 17:00:00"));
    assert_eq!(parse_bound("2026-07-01 17:00:00.123456").unwrap(), dt("2026-07-01 17:00:00.123456"));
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
    for w in chunks.windows(2) {
        assert_eq!(w[0].1, w[1].0);
    }
    assert_eq!(chunks.last().unwrap().1, "2026-07-01 07:00:00");
}

#[test]
fn chunk_ranges_default_is_hourly_and_clips_the_last_chunk() {
    let one = chunk_ranges(dt("2026-12-08 22:00:00"), dt("2026-12-08 22:00:00"), 1);
    assert_eq!(one, vec![("2026-12-08 22:00:00".to_string(), "2026-12-08 23:00:00".to_string())]);
    let four = chunk_ranges(dt("2026-12-08 00:00:00"), dt("2026-12-08 03:00:00"), 2);
    assert_eq!(four.len(), 2);
    assert_eq!(four[0].1, "2026-12-08 02:00:00");
    assert_eq!(four[1], ("2026-12-08 02:00:00".to_string(), "2026-12-08 04:00:00".to_string()));
}

#[test]
fn pending_chunks_skips_only_the_completed_prefix() {
    let ranges = chunk_ranges(dt("2026-07-01 00:00:00"), dt("2026-07-01 05:00:00"), 1);
    assert_eq!(ranges.len(), 6);
    assert_eq!(pending_chunks(ranges.clone(), None).len(), 6);
    let cursor = Some(dt("2026-07-01 02:00:00"));
    let pending = pending_chunks(ranges.clone(), cursor);
    assert_eq!(pending.len(), 4);
    assert_eq!(pending[0].0, "2026-07-01 02:00:00");
    assert_eq!(pending[3].1, "2026-07-01 06:00:00");
    // A cursor at the end (crash after the last chunk, before ready=1) skips all.
    assert!(pending_chunks(ranges.clone(), Some(dt("2026-07-01 06:00:00"))).is_empty());
    // A cursor beyond the range also skips all (nothing left to rebuild).
    assert!(pending_chunks(ranges, Some(dt("2026-07-02 00:00:00"))).is_empty());
}

#[test]
fn lock_backoff_doubles_and_caps() {
    let initial = Duration::from_millis(50);
    let max = Duration::from_secs(2);
    let mut b = initial;
    let saw = [b, { b = backoff_step(b, max); b }, { b = backoff_step(b, max); b }];
    assert_eq!(saw, [Duration::from_millis(50), Duration::from_millis(100), Duration::from_millis(200)]);
    for _ in 0..20 {
        b = backoff_step(b, max);
    }
    assert_eq!(b, max);
}

#[test]
fn plan_only_runs_ddl_when_shape_or_version_changes_and_verifies_when_steady() {
    // Version mismatch: drop/recreate and rebuild fresh.
    let p = plan(Some("1"), Some("1"), true, true, 2, false);
    assert_eq!(p, Plan { needs_ddl: true, needs_backfill: true, resume: false, verify: false });
    // Fresh database.
    let p = plan(None, None, false, false, 0, false);
    assert_eq!(p, Plan { needs_ddl: true, needs_backfill: true, resume: false, verify: false });
    // Missing view/functions or triggers: repair and rebuild; no resume.
    let p = plan(Some(SCHEMA_VERSION), Some("1"), true, false, 2, false);
    assert_eq!(p, Plan { needs_ddl: true, needs_backfill: true, resume: false, verify: false });
    let p = plan(Some(SCHEMA_VERSION), Some("1"), true, true, 1, false);
    assert_eq!(p, Plan { needs_ddl: true, needs_backfill: true, resume: false, verify: false });
    // Forced rebuild: no DDL, fresh chunks.
    let p = plan(Some(SCHEMA_VERSION), Some("1"), true, true, 2, true);
    assert_eq!(p, Plan { needs_ddl: false, needs_backfill: true, resume: false, verify: false });
    // Interrupted backfill: resume from the cursor; no DDL, no verify.
    let p = plan(Some(SCHEMA_VERSION), Some("0"), true, true, 2, false);
    assert_eq!(p, Plan { needs_ddl: false, needs_backfill: true, resume: true, verify: false });
    // Steady state: only the periodic consistency check. No DDL, no writes.
    let p = plan(Some(SCHEMA_VERSION), Some("1"), true, true, 2, false);
    assert_eq!(p, Plan { needs_ddl: false, needs_backfill: false, resume: false, verify: true });
}

#[test]
fn ctx_render_qualifies_every_template_and_pins_the_schema() {
    let ctx = Ctx::new("litellm".into());
    assert_eq!(ctx.q("ranking_rollup"), "\"litellm\".\"ranking_rollup\"");
    assert_eq!(ctx.render(ddl::DDL_SYNC_FN).matches("SET search_path = \"litellm\", pg_temp").count(), 1);
    assert!(ctx.render(ddl::DDL_ROLLUP_ADD).contains("SET search_path = \"litellm\", pg_temp"));
    assert!(ctx.render(ddl::SQL_BACKFILL_CHUNK).contains("\"litellm\".ranking_rollup_meta"));
    let all = [
        ddl::DDL_ROLLUP,
        ddl::DDL_EVENTS,
        ddl::DDL_META,
        ddl::DDL_INDEX,
        ddl::DDL_TOKEN_FN,
        ddl::DDL_ROLLUP_ADD,
        ddl::DDL_SYNC_FN,
        ddl::DDL_TRUNCATE_FN,
        ddl::DDL_TRIGGER_SYNC,
        ddl::DDL_TRIGGER_TRUNCATE,
        ddl::SQL_LOCK_CHUNK,
        ddl::SQL_BOUNDS_SOURCE,
        ddl::SQL_BOUNDS,
        ddl::SQL_CLEAR_CURSOR,
        ddl::SQL_READ_CURSOR,
        ddl::SQL_VERIFY,
        ddl::SQL_BACKFILL_CHUNK,
    ];
    for template in all {
        let rendered = ctx.render(template);
        assert!(!rendered.contains("@S@") && !rendered.contains("@Q@"), "unrendered placeholder in: {rendered}");
        assert!(rendered.contains("\"litellm\"."), "schema not qualified in: {rendered}");
    }
    let odd = Ctx::new("odd\"schema".into());
    let rendered = odd.render(ddl::DDL_ROLLUP);
    assert!(rendered.contains("\"odd\"\"schema\".ranking_rollup"));
    assert!(rendered.contains("CREATE TABLE IF NOT EXISTS \"odd\"\"schema\".ranking_rollup"));
}

#[test]
fn bucket_expr_matches_the_direct_query_shapes() {
    assert!(bucket_expr("bucket", "day").contains("EXTRACT(HOUR FROM"));
    assert!(bucket_expr("bucket", "week").ends_with("::date"));
    assert!(bucket_expr("bucket", "month").ends_with("::date"));
    assert!(bucket_expr("start_time", "year").contains("date_trunc('month'"));
    assert!(bucket_expr("start_time", "all").contains("date_trunc('month'"));
}

// ---------------------------------------------------------------------------
// Gated tests: require RANKING_PARITY_DSN pointing at a *clone* of LiteLLM's
// database; skipped when unset. Run serially:
//   RANKING_PARITY_DSN=postgresql://.../clone RANKING_PARITY_PORTAL_DB=/path/portal.db \
//   cargo test --locked --lib ranking::rollup::tests -- --test-threads=1 --nocapture
// ---------------------------------------------------------------------------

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

/// Compare fast and direct paths; retry once because a rolling week/month
/// boundary can move between two sequential calls.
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

async fn insert_spend_conn(
    conn: &mut PgConnection,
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
    .execute(&mut *conn)
    .await
    .expect("insert synthetic SpendLogs row");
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
    let mut conn = pool.acquire().await.unwrap();
    insert_spend_conn(&mut conn, request_id, api_key, prompt, completion, cached, model_group, status, start).await;
}

async fn cleanup(pool: &PgPool) {
    let _ = sqlx::query("DELETE FROM \"LiteLLM_SpendLogs\" WHERE request_id LIKE 'rank-parity-%'").execute(pool).await;
    let _ = sqlx::query("DELETE FROM \"LiteLLM_VerificationToken\" WHERE token LIKE 'rank-parity-%'").execute(pool).await;
    crate::spend::reset_key_cache();
}

fn probe_schema(suffix: &str) -> String {
    format!("ranking_probe_{}_{}", std::process::id(), suffix)
}

/// Create a throwaway schema carrying the four LiteLLM tables the portal needs,
/// and a pool whose search_path sees that schema first (with `public`, and its
/// real tables, as the fallback). This is what a deployment with a `litellm`
/// schema looks like to the connection.
async fn create_probe(dsn: &str, schema: &str) -> (PgPool, PgPool) {
    let admin = PgPool::connect(dsn).await.expect("connect Postgres admin");
    // Test-only schema name from this process and a suffix, quoted as an identifier.
    let q = sql::quote_ident(schema);
    sqlx::query(sqlx::AssertSqlSafe(format!("DROP SCHEMA IF EXISTS {q} CASCADE"))).execute(&admin).await.unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE SCHEMA {q}"))).execute(&admin).await.unwrap();
    let ddl = [
        format!(
            r#"CREATE TABLE {q}."LiteLLM_SpendLogs" (
                request_id text PRIMARY KEY,
                call_type text,
                api_key text NOT NULL DEFAULT '',
                spend double precision NOT NULL DEFAULT 0,
                total_tokens integer NOT NULL DEFAULT 0,
                prompt_tokens integer NOT NULL DEFAULT 0,
                completion_tokens integer NOT NULL DEFAULT 0,
                "startTime" timestamp(3) NOT NULL,
                "endTime" timestamp(3) NOT NULL,
                model text NOT NULL DEFAULT '',
                model_group text,
                metadata jsonb,
                status text
            )"#
        ),
        format!(
            r#"CREATE TABLE {q}."LiteLLM_VerificationToken" (token text PRIMARY KEY, metadata jsonb NOT NULL DEFAULT '{{}}'::jsonb)"#
        ),
        format!(
            r#"CREATE TABLE {q}."LiteLLM_DeletedVerificationToken" (token text PRIMARY KEY, metadata jsonb NOT NULL DEFAULT '{{}}'::jsonb)"#
        ),
        format!(
            r#"CREATE TABLE {q}."LiteLLM_DeprecatedVerificationToken" (token text PRIMARY KEY, metadata jsonb)"#
        ),
    ];
    for stmt in ddl {
        sqlx::query(sqlx::AssertSqlSafe(stmt)).execute(&admin).await.unwrap();
    }
    let opts = PgConnectOptions::from_str(dsn)
        .unwrap()
        .options([("search_path", format!("{schema},public"))]);
    let pool = PgPoolOptions::new().max_connections(8).connect_with(opts).await.expect("connect probe schema");
    (admin, pool)
}

async fn drop_probe(admin: &PgPool, pool: PgPool, schema: &str) {
    pool.close().await;
    // Same quoted test-only identifier as `create_probe`.
    let q = sql::quote_ident(schema);
    sqlx::query(sqlx::AssertSqlSafe(format!("DROP SCHEMA IF EXISTS {q} CASCADE"))).execute(admin).await.unwrap();
}

async fn insert_token(pool: &PgPool, token: &str, user: &str) {
    sqlx::query("INSERT INTO \"LiteLLM_VerificationToken\" (token, metadata) VALUES ($1, $2::jsonb)")
        .bind(token)
        .bind(json!({"user": user}).to_string())
        .execute(pool)
        .await
        .unwrap();
    crate::spend::reset_key_cache();
}

async fn ensure_probe_objects(pool: &PgPool, ready: bool) -> Ctx {
    let mut conn = pool.acquire().await.unwrap();
    let schema = sql::spendlogs_schema(&mut conn).await.unwrap().unwrap();
    let ctx = Ctx::new(schema);
    let tokens = token_tables(&mut conn).await.unwrap().unwrap();
    ensure_objects(&mut conn, &ctx, &tokens).await.unwrap();
    set_meta(&mut conn, &ctx, "schema_version", SCHEMA_VERSION).await.unwrap();
    set_meta(&mut conn, &ctx, "ready", if ready { "1" } else { "0" }).await.unwrap();
    ctx
}

async fn count_rows(pool: &PgPool, table: &str) -> i64 {
    let sql = match table {
        "ranking_events" => "SELECT count(*) FROM ranking_events",
        "ranking_rollup" => "SELECT count(*) FROM ranking_rollup",
        _ => panic!("unexpected rollup table {table}"),
    };
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

fn ts(base: NaiveDateTime, hours: i64, minutes: i64) -> String {
    (base + chrono::Duration::hours(hours) + chrono::Duration::minutes(minutes))
        .format("%Y-%m-%d %H:%M:%S%.3f")
        .to_string()
}

#[tokio::test]
async fn parity_against_direct_path_on_snapshot() {
    let Some((dsn, portal)) = parity_env() else {
        eprintln!("skipping parity test (RANKING_PARITY_DSN / RANKING_PARITY_PORTAL_DB unset)");
        return;
    };
    let pool = ready_pool(&dsn).await;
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

    // 5. UPDATE to zero tokens: the subtraction empties the rollup row and the
    //    new irrelevant proxy row is not stored, so the tombstone must vanish.
    sqlx::query("UPDATE \"LiteLLM_SpendLogs\" SET prompt_tokens = 0, completion_tokens = 0, status = 'failure' WHERE request_id = 'rank-parity-skip'")
        .execute(&pool)
        .await
        .unwrap();
    check(&db, &pool, &price, "day", "total", None, "account").await;
    let proxy_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ranking_rollup WHERE owner_key = 'litellm_proxy_master_key' AND model_group = 'rank-test-model'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(proxy_rows, 0, "zeroed rollup row should be deleted");

    // 6. DELETE keeps both tables in sync; a tied pair must keep a deterministic
    //    order on both paths.
    sqlx::query("DELETE FROM \"LiteLLM_SpendLogs\" WHERE request_id = 'rank-parity-skip'").execute(&pool).await.unwrap();
    check(&db, &pool, &price, "day", "total", None, "account").await;

    // 7. No zero tombstone survives at all.
    let zero_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ranking_rollup WHERE prompt = 0 AND completion = 0 AND cache_read = 0 \
         AND cache_creation = 0 AND regular = 0 AND requests = 0 AND entries = 0",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(zero_rows, 0, "all-zero rollup rows must be deleted");

    cleanup(&pool).await;
    let mut conn = pool.acquire().await.unwrap();
    let schema = sql::spendlogs_schema(&mut conn).await.unwrap().unwrap();
    assert!(matches!(verify(&mut conn, &Ctx::new(schema)).await.unwrap(), Verify::Ok), "rollup drifted after cleanup");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn probe_schema_objects_triggers_zero_rows_and_ddl_guard() {
    let Some((dsn, _portal)) = parity_env() else {
        eprintln!("skipping schema/probe test (RANKING_PARITY_DSN unset)");
        return;
    };
    let schema = probe_schema("schema");
    let (admin, pool) = create_probe(&dsn, &schema).await;
    crate::spend::reset_key_cache();

    // Before setup, the readiness probe reports false.
    assert!(!probe_ready(&pool).await.unwrap());

    let out = setup_once(&pool, false).await.unwrap();
    assert!(matches!(out, SetupOutcome::Ready), "setup on probe schema should succeed");
    assert!(probe_ready(&pool).await.unwrap());

    // Objects and trigger live in the probe schema, not in public.
    let resolved: String = sqlx::query_scalar(
        "SELECT n.nspname FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE c.oid = to_regclass('\"ranking_rollup\"')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(resolved, schema);
    let trig_schema: String = sqlx::query_scalar(
        "SELECT n.nspname FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid \
         JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE NOT t.tgisinternal AND t.tgname = $1 AND c.relname = 'LiteLLM_SpendLogs' AND n.nspname = $2",
    )
    .bind(TRIGGER_SYNC)
    .bind(&schema)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(trig_schema, schema);

    // Trigger functions pin search_path to the resolved schema and qualify
    // every relation they touch.
    let (proconfig, def): (Option<Vec<String>>, String) = sqlx::query_as(
        "SELECT p.proconfig, pg_get_functiondef(p.oid) FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
         WHERE n.nspname = $1 AND p.proname = 'ranking_spendlogs_sync'",
    )
    .bind(&schema)
    .fetch_one(&pool)
    .await
    .unwrap();
    let conf = proconfig.expect("sync trigger function must pin search_path").join(" ");
    assert!(conf.contains(&schema), "search_path should point at {schema}: {conf}");
    assert!(conf.contains("pg_temp"), "search_path should include pg_temp: {conf}");
    assert!(def.contains(&format!("\"{schema}\".ranking_events")), "trigger body must qualify ranking_events: {def}");
    assert!(def.contains(&format!("\"{schema}\".ranking_rollup_add")), "trigger body must qualify ranking_rollup_add: {def}");
    let add_def: String = sqlx::query_scalar(
        "SELECT pg_get_functiondef(p.oid) FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
         WHERE n.nspname = $1 AND p.proname = 'ranking_rollup_add'",
    )
    .bind(&schema)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(add_def.contains("DELETE FROM"), "rollup_add must delete zeroed rows");
    assert!(add_def.contains(&format!("\"{schema}\".ranking_rollup")));

    // Seed a mapped account and a key, then verify the trigger writes the
    // probe schema's tables (and parity holds through the schema-qualified
    // window/fetch paths).
    insert_token(&pool, "rank-probe-alice", "alice").await;
    let dir = std::env::temp_dir().join(format!("portal-ranking-probe-{}", std::process::id()));
    let db = temp_db(&dir).await;
    seed_accounts(&db).await;
    let price = prices(&db).await;
    let now = chrono::Utc::now().naive_utc();
    let start = now.format("%Y-%m-%d %H:%M:%S%.3f").to_string();
    insert_spend(&pool, "rank-probe-known", "rank-probe-alice", 120, 10, 0, "rank-probe-model", "success", &start).await;
    let counts: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM ranking_events WHERE request_id = 'rank-probe-known'), \
                (SELECT count(*) FROM ranking_rollup WHERE owner_key = 'rank-probe-alice' AND model_group = 'rank-probe-model')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(counts, (1, 1), "trigger must write into the probe schema's rollup tables");
    check(&db, &pool, &price, "day", "total", None, "account").await;
    check(&db, &pool, &price, "all", "total", None, "account").await;

    // Zero-token known row: stored (entries=1, counters 0), removed when deleted.
    insert_spend(&pool, "rank-probe-zero-known", "rank-probe-alice", 0, 0, 0, "zero-model", "failure", &start).await;
    let (p, r, e): (i64, i64, i64) = sqlx::query_as(
        "SELECT prompt, requests, entries FROM ranking_rollup \
         WHERE owner_key = 'rank-probe-alice' AND model_group = 'zero-model'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((p, r, e), (0, 0, 1));
    sqlx::query("DELETE FROM \"LiteLLM_SpendLogs\" WHERE request_id = 'rank-probe-zero-known'")
        .execute(&pool)
        .await
        .unwrap();
    let gone: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ranking_rollup WHERE owner_key = 'rank-probe-alice' AND model_group = 'zero-model'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(gone, 0, "deleting the only row of a bucket must delete the zeroed rollup row");

    // Proxy key update-to-zero: the old rollup row empties and must be deleted,
    // and the new irrelevant row is not stored.
    let master_known: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ranking_known_tokens WHERE token = 'litellm_proxy_master_key'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(master_known, 0, "test assumes the proxy master key is not a stored token");
    insert_spend(&pool, "rank-probe-proxy", "litellm_proxy_master_key", 30, 5, 0, "proxy-model", "success", &start).await;
    let proxy_rows: i64 = sqlx::query_scalar("SELECT count(*) FROM ranking_rollup WHERE owner_key = 'litellm_proxy_master_key'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(proxy_rows, 1);
    sqlx::query("UPDATE \"LiteLLM_SpendLogs\" SET prompt_tokens = 0, completion_tokens = 0, status = 'failure' WHERE request_id = 'rank-probe-proxy'")
        .execute(&pool)
        .await
        .unwrap();
    let proxy_rows: i64 = sqlx::query_scalar("SELECT count(*) FROM ranking_rollup WHERE owner_key = 'litellm_proxy_master_key'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(proxy_rows, 0, "all-zero rollup row must be deleted on subtraction");
    let zero_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ranking_rollup WHERE prompt = 0 AND completion = 0 AND cache_read = 0 \
         AND cache_creation = 0 AND regular = 0 AND requests = 0 AND entries = 0",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(zero_rows, 0);
    sqlx::query("DELETE FROM \"LiteLLM_SpendLogs\" WHERE request_id = 'rank-probe-proxy'").execute(&pool).await.unwrap();

    // Readiness probe must not run the full verify (finding 2).
    let verify_before = VERIFY_CALLS.load(Ordering::SeqCst);
    let ddl_before = DDL_CALLS.load(Ordering::SeqCst);
    for _ in 0..3 {
        assert!(probe_ready(&pool).await.unwrap());
    }
    assert_eq!(VERIFY_CALLS.load(Ordering::SeqCst), verify_before, "probe must not run full verify");
    assert_eq!(DDL_CALLS.load(Ordering::SeqCst), ddl_before, "probe must not run DDL");

    // Periodic consistency check: verify only, no object recreation (finding 4).
    let out = setup_once(&pool, false).await.unwrap();
    assert!(matches!(out, SetupOutcome::Ready));
    assert_eq!(VERIFY_CALLS.load(Ordering::SeqCst), verify_before + 1);
    assert_eq!(DDL_CALLS.load(Ordering::SeqCst), ddl_before, "steady-state verify must not recreate objects");

    // Interrupted backfill (ready=0, objects/triggers intact): resume, no DDL.
    let mut conn = pool.acquire().await.unwrap();
    let ctx = Ctx::new(schema.clone());
    set_meta(&mut conn, &ctx, "ready", "0").await.unwrap();
    drop(conn);
    let out = setup_once(&pool, false).await.unwrap();
    assert!(matches!(out, SetupOutcome::Ready));
    assert_eq!(DDL_CALLS.load(Ordering::SeqCst), ddl_before, "resuming a backfill must not recreate objects");
    assert!(probe_ready(&pool).await.unwrap());

    // A missing trigger is a structural problem: probe reports false and setup
    // reinstalls it (the only DDL run in this test after the initial setup).
    sqlx::query("DROP TRIGGER ranking_spendlogs_sync ON \"LiteLLM_SpendLogs\"").execute(&pool).await.unwrap();
    assert!(!probe_ready(&pool).await.unwrap());
    let out = setup_once(&pool, false).await.unwrap();
    assert!(matches!(out, SetupOutcome::Ready));
    assert_eq!(DDL_CALLS.load(Ordering::SeqCst), ddl_before + 1, "missing trigger must trigger DDL");
    assert!(probe_ready(&pool).await.unwrap());

    drop_probe(&admin, pool, &schema).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn probe_backfill_pause_resume_and_concurrent_inserts() {
    let Some((dsn, _portal)) = parity_env() else {
        eprintln!("skipping backfill test (RANKING_PARITY_DSN unset)");
        return;
    };
    let schema = probe_schema("backfill");
    let (admin, pool) = create_probe(&dsn, &schema).await;
    crate::spend::reset_key_cache();
    insert_token(&pool, "rank-bf-key-alice", "alice").await;
    let now = chrono::Utc::now().naive_utc();
    let base = now.date().and_hms_opt(now.hour(), 0, 0).unwrap() - chrono::Duration::hours(6);

    // Seed rows BEFORE the trigger exists, so the backfill itself builds the
    // rollup from an empty state. Include mapped tokens, unknown keys and a
    // known-key empty failure row.
    for i in 0..6 {
        insert_spend(&pool, &format!("rank-bf-base-{i}-a"), "rank-bf-key-alice", 100 + 10 * i as i32, 20 + i as i32, 5, &format!("rank-bf-model-{}", i % 2), "success", &ts(base, i, 10)).await;
        insert_spend(&pool, &format!("rank-bf-base-{i}-u"), "rank-bf-key-unknown", 50 + i as i32, 10, 0, &format!("rank-bf-model-{}", i % 2), "success", &ts(base, i, 11)).await;
        insert_spend(&pool, &format!("rank-bf-base-{i}-e"), "rank-bf-key-alice", 0, 0, 0, "rank-bf-empty", "failure", &ts(base, i, 12)).await;
    }
    let ctx = ensure_probe_objects(&pool, false).await;
    assert_eq!(count_rows(&pool, "ranking_events").await, 0, "no trigger existed when base rows were seeded");
    assert_eq!(count_rows(&pool, "ranking_rollup").await, 0);

    // 1. A held gateway write makes the first chunk's NOWAIT lock fail. With a
    //    one-attempt budget the backfill pauses cleanly, progress intact.
    let mut holder = pool.acquire().await.unwrap();
    let mut tx = holder.begin().await.unwrap();
    insert_spend_conn(&mut *tx, "rank-bf-held", "rank-bf-key-alice", 77, 11, 0, "rank-bf-model-0", "success", &ts(base, 0, 20)).await;
    let mut conn = pool.acquire().await.unwrap();
    let paused = backfill(
        &mut conn,
        &ctx,
        false,
        1,
        LockRetry { attempts: 1, initial: Duration::from_millis(1), max: Duration::from_millis(2) },
    )
    .await
    .unwrap();
    match paused {
        BackfillOutcome::Paused { chunks, rows, .. } => {
            assert_eq!((chunks, rows), (0, 0), "no chunk should commit while the lock is held");
        }
        BackfillOutcome::Completed { .. } => panic!("backfill should have paused on the held row lock"),
    }
    assert_eq!(meta_get(&mut conn, &ctx, "backfill_cursor").await.unwrap(), None);
    assert_eq!(count_rows(&pool, "ranking_rollup").await, 0);
    tx.commit().await.unwrap();
    drop(holder);

    // 2. The paused run is resumed by the next setup; the row committed at the
    //    lock boundary is included exactly once (rebuild deletes and reinserts
    //    the chunk), and fast/slow parity holds.
    let out = setup_once(&pool, false).await.unwrap();
    assert!(matches!(out, SetupOutcome::Ready), "resumed setup should complete");
    assert_eq!(count_rows(&pool, "ranking_events").await, 19, "18 base rows + held row");
    let held: i64 = sqlx::query_scalar("SELECT count(*) FROM ranking_events WHERE request_id = 'rank-bf-held'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(held, 1);
    assert!(matches!(verify(&mut conn, &ctx).await.unwrap(), Verify::Ok));
    let dir = std::env::temp_dir().join(format!("portal-ranking-bf-{}", std::process::id()));
    let db = temp_db(&dir).await;
    seed_accounts(&db).await;
    let price = prices(&db).await;
    crate::spend::reset_key_cache();
    check(&db, &pool, &price, "day", "total", None, "account").await;
    check(&db, &pool, &price, "all", "total", None, "account").await;

    // 3. Resume skips chunks already covered by the persisted cursor: complete
    //    the first two hours manually, then resume and count the chunks left.
    let mut conn = pool.acquire().await.unwrap();
    let clear = format!("TRUNCATE {}, {}", ctx.q("ranking_events"), ctx.q("ranking_rollup"));
    sqlx::query(sqlx::AssertSqlSafe(clear.clone())).execute(&mut *conn).await.unwrap();
    set_meta(&mut conn, &ctx, "ready", "0").await.unwrap();
    sqlx::query(sqlx::AssertSqlSafe(ctx.render(ddl::SQL_CLEAR_CURSOR))).execute(&mut *conn).await.unwrap();
    let (min_s, max_s): (String, String) = sqlx::query_as(
        "SELECT date_trunc('hour', MIN(\"startTime\"))::text, date_trunc('hour', MAX(\"startTime\"))::text FROM \"LiteLLM_SpendLogs\"",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let ranges = chunk_ranges(parse_bound(&min_s).unwrap(), parse_bound(&max_s).unwrap(), 1);
    assert_eq!(ranges.len(), 6);
    for (a, b) in &ranges[..2] {
        try_chunk(&mut conn, &ctx, a, b).await.unwrap();
    }
    assert_eq!(meta_get(&mut conn, &ctx, "backfill_cursor").await.unwrap().as_deref(), Some(ranges[1].1.as_str()));
    let resumed = backfill(&mut conn, &ctx, true, 1, LockRetry::default()).await.unwrap();
    match resumed {
        BackfillOutcome::Completed { chunks, .. } => assert_eq!(chunks, 4, "resume must skip the 2 completed hours"),
        BackfillOutcome::Paused { .. } => panic!("resume should complete without writers"),
    }
    let out = setup_once(&pool, false).await.unwrap();
    assert!(matches!(out, SetupOutcome::Ready));
    assert!(matches!(verify(&mut conn, &ctx).await.unwrap(), Verify::Ok));
    check(&db, &pool, &price, "day", "total", None, "account").await;

    // 4. Concurrent inserts and an in-flight write while a fresh backfill runs:
    //    trigger writes and chunk rebuilds must compose without gaps or double
    //    counts.
    sqlx::query(sqlx::AssertSqlSafe(clear)).execute(&mut *conn).await.unwrap();
    set_meta(&mut conn, &ctx, "ready", "0").await.unwrap();
    sqlx::query(sqlx::AssertSqlSafe(ctx.render(ddl::SQL_CLEAR_CURSOR))).execute(&mut *conn).await.unwrap();
    drop(conn);
    let producer = {
        let pool = pool.clone();
        async move {
            for k in 0..12i64 {
                let at = ts(base, k % 6, 15 + k);
                insert_spend(&pool, &format!("rank-bf-conc-{k}"), "rank-bf-key-alice", 30 + k as i32, 5, 0, &format!("rank-bf-conc-{}", k % 2), "success", &at).await;
                tokio::time::sleep(Duration::from_millis(12)).await;
            }
        }
    };
    let holder_write = async {
        let mut c = pool.acquire().await.unwrap();
        let mut tx = c.begin().await.unwrap();
        insert_spend_conn(&mut *tx, "rank-bf-inflight", "rank-bf-key-alice", 44, 9, 0, "rank-bf-conc-0", "success", &ts(base, 0, 30)).await;
        tokio::time::sleep(Duration::from_millis(80)).await;
        tx.commit().await.unwrap();
    };
    let ((), (), out) = tokio::join!(producer, holder_write, setup_once(&pool, false));
    assert!(matches!(out.unwrap(), SetupOutcome::Ready), "backfill should finish despite concurrent writes");
    let mut conn = pool.acquire().await.unwrap();
    assert!(matches!(verify(&mut conn, &ctx).await.unwrap(), Verify::Ok), "rollup must equal SpendLogs after concurrent writes");
    // 18 base + 1 held + 12 concurrent + 1 in-flight = 32 kept rows.
    assert_eq!(count_rows(&pool, "ranking_events").await, 32);
    for k in 0..12i64 {
        let present: i64 = sqlx::query_scalar("SELECT count(*) FROM ranking_events WHERE request_id = $1")
            .bind(format!("rank-bf-conc-{k}"))
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(present, 1, "concurrent row rank-bf-conc-{k} must be present exactly once");
    }
    crate::spend::reset_key_cache();
    check(&db, &pool, &price, "day", "total", None, "account").await;
    check(&db, &pool, &price, "all", "total", None, "account").await;

    drop_probe(&admin, pool, &schema).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn timezone_check_is_window_scoped_and_handles_offset_changes() {
    let Some((dsn, _portal)) = parity_env() else {
        eprintln!("skipping timezone test (RANKING_PARITY_DSN unset)");
        return;
    };
    let pool = PgPool::connect(&dsn).await.expect("connect Postgres snapshot");
    let mut conn = pool.acquire().await.unwrap();
    let range = |a: &str, b: &str| (parse_bound(a).unwrap(), parse_bound(b).unwrap());

    // Whole-hour zones, including one with DST transitions on hour boundaries.
    for tz in ["Europe/Paris", "America/New_York", "UTC"] {
        sql::reset_tz_cache();
        let (a, b) = range("2026-01-01 00:00:00", "2027-01-01 00:00:00");
        assert!(sql::tz_whole_hours(&mut conn, tz, a, b).await.unwrap(), "{tz} should be whole-hour");
    }

    // Lord Howe: +10:30 in winter (fractional, rejected), +11:00 in summer
    // (whole-hour, accepted), and a window spanning the transition is rejected
    // because part of it is fractional.
    sql::reset_tz_cache();
    let (a, b) = range("2026-06-01 00:00:00", "2026-07-01 00:00:00");
    assert!(!sql::tz_whole_hours(&mut conn, "Australia/Lord_Howe", a, b).await.unwrap());
    sql::reset_tz_cache();
    let (a, b) = range("2026-12-01 00:00:00", "2027-01-01 00:00:00");
    assert!(sql::tz_whole_hours(&mut conn, "Australia/Lord_Howe", a, b).await.unwrap());
    sql::reset_tz_cache();
    let (a, b) = range("2026-09-01 00:00:00", "2026-12-01 00:00:00");
    assert!(!sql::tz_whole_hours(&mut conn, "Australia/Lord_Howe", a, b).await.unwrap());

    // Historical Pyongyang: +9:00 → +8:30 in 2015. A 2026-only window is
    // accepted; extending it back over 2015 is rejected, and the zone stays
    // conservatively on the direct path afterwards.
    sql::reset_tz_cache();
    let (a, b) = range("2026-01-01 00:00:00", "2027-01-01 00:00:00");
    assert!(sql::tz_whole_hours(&mut conn, "Asia/Pyongyang", a, b).await.unwrap());
    let (a, b) = range("2015-01-01 00:00:00", "2027-01-01 00:00:00");
    assert!(!sql::tz_whole_hours(&mut conn, "Asia/Pyongyang", a, b).await.unwrap());
    let (a, b) = range("2026-01-01 00:00:00", "2027-01-01 00:00:00");
    assert!(!sql::tz_whole_hours(&mut conn, "Asia/Pyongyang", a, b).await.unwrap(), "a bad historic edge keeps the zone conservative");

    // The actual window carries the answer: the query path falls back for a
    // zone with a fractional offset on the queried day (Kolkata, +05:30) and
    // uses the rollup for a whole-hour one.
    sql::reset_tz_cache();
    let paris = sql::window(&pool, "day", "Europe/Paris").await.unwrap();
    assert!(paris.tz_whole_hour);
    assert_eq!(paris.schema, sql::spendlogs_schema(&mut conn).await.unwrap().unwrap());
    sql::reset_tz_cache();
    let kolkata = sql::window(&pool, "day", "Asia/Kolkata").await.unwrap();
    assert!(!kolkata.tz_whole_hour);
    // Previous-period window is included too: a day whose current and previous
    // local days are whole-hour passes; a zone with a fractional offset on the
    // previous day but a whole-hour one today would still be rejected.
    sql::reset_tz_cache();
    let (a, b) = range("2026-06-01 00:00:00", "2026-06-02 00:00:00");
    assert!(!sql::tz_whole_hours(&mut conn, "Australia/Lord_Howe", a, b).await.unwrap());
    sql::reset_tz_cache();
}
