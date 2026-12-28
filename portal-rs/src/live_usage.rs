//! Admin-only live supervision: who is using the DGX right now, how many
//! sessions each account occupies, and how many tokens each generated today.
//!
//! Sources, all read-only and best-effort (a missing source is `null`, never
//! « nobody is working »):
//! - `health::vllm_health`: engine counters, `/slots` (llama.cpp busy/total/
//!   oldest/prompt progress), throughput and TTFT, cached 1 s;
//! - LiteLLM `GET /health/backlog` (documented in docs/proxy/health): gateway
//!   in-flight, admitted, queued and rejected counts, cached 1 s;
//! - the `dgx_inflight` LiteLLM callback SQLite (alias, user_id, model,
//!   started_at): the only OBSERVED attribution of an in-flight request;
//! - portal `inflight_requests`: live token estimate and decode clock;
//! - `LiteLLM_SpendLogs`: per-account prompt/completion/cache tokens and
//!   request count for the current local day (the same table the ranking and
//!   budgets read, with `key_user_map` resolving a key to its account).
//!
//! LiteLLM's own `/spend/logs` and `/user/daily/activity` expose the same
//! aggregates, but reading `LiteLLM_SpendLogs` directly avoids a second HTTP
//! fan-out and keeps the local-timezone day boundary consistent with the
//! quotas. `/health/backlog` is used because it is the only documented live
//! counter the proxy exposes (per-request identity comes from our callback).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use sqlx::postgres::PgPool;
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{ConnectOptions, Connection};

use crate::db::Database;

/// Portal in-flight rows older than 15 min are stale (same rule as the home
/// panel and the Flask sweeper).
const PORTAL_STALE_S: f64 = 900.0;
/// The LiteLLM callback sweeps rows older than 2 h; ignore anything older here.
const CALLBACK_STALE_S: f64 = 7200.0;
const BACKLOG_OK_TTL: Duration = Duration::from_secs(1);
const BACKLOG_FAIL_TTL: Duration = Duration::from_secs(5);
const SPEND_TTL: Duration = Duration::from_secs(5);
const CALLBACK_OK_TTL: Duration = Duration::from_secs(1);
const CALLBACK_FAIL_TTL: Duration = Duration::from_secs(5);

type LocalRow = (String, Option<String>, Option<i64>, Option<i64>, Option<i64>);
/// Callback row: (account, model, started_at, estimated decoded tokens, decode clock).
type CallbackAgg = (String, String, f64, i64, Option<f64>);
type CallbackLiveRow = (Option<String>, Option<String>, Option<String>, Option<f64>, i64, Option<f64>);
type CallbackBasicRow = (Option<String>, Option<String>, Option<String>, Option<f64>);
/// SpendLogs row: (api_key, requests, prompt, completion, cache, wall seconds, user, alias, age).
type SpendRow = (Option<String>, i64, i64, i64, i64, f64, Option<String>, Option<String>, Option<f64>);

#[derive(Default, Clone)]
struct SpendTotals {
    requests: i64,
    prompt: i64,
    generated: i64,
    cache: i64,
    wall_s: f64,
    last_s: Option<f64>,
}
type SpendMap = HashMap<String, SpendTotals>;

fn now_s() -> f64 {
    crate::clock::now_s()
}

/// Account metadata needed to introduce a row: display name, avatar, admin role.
#[derive(Default, Clone)]
struct AccountMeta {
    fullname: String,
    avatar_id: Option<String>,
    is_admin: bool,
    blocked: bool,
}

/// Everything observed for one account during this snapshot.
#[derive(Default)]
struct UserAgg {
    portal_sessions: i64,
    portal_tokens: i64,
    portal_started_min: Option<f64>,
    portal_decode_min: Option<f64>,
    portal_models: BTreeSet<String>,
    callback_sessions: i64,
    callback_tokens: i64,
    callback_started_min: Option<f64>,
    callback_decode_min: Option<f64>,
    callback_models: BTreeSet<String>,
    generated_today: i64,
    prompt_today: i64,
    cache_today: i64,
    wall_seconds_today: f64,
    requests_today: i64,
    last_completed_s: Option<f64>,
}

fn push_min(slot: &mut Option<f64>, v: f64) {
    *slot = Some(slot.map_or(v, |old| old.min(v)));
}

/// A key alias is `{username}-{timestamp}` by default (key_routes.rs), or a
/// custom `key_alias`; an exact account name wins, otherwise the longest known
/// account name that is a contiguous run of separator-delimited tokens. The
/// longest rule is what keeps `jean-luc-1700` attributed to `jean-luc` instead
/// of splitting it into two unknown fragments. Pure.
fn account_from_alias_in(known: &HashSet<String>, alias: &str) -> String {
    let alias = alias.trim();
    if alias.is_empty() {
        return String::new();
    }
    if known.contains(alias) {
        return alias.to_string();
    }
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut start = 0usize;
    for (i, ch) in alias.char_indices() {
        if ch == '-' || ch == '_' {
            if start < i {
                spans.push((start, i));
            }
            start = i + ch.len_utf8();
        }
    }
    if start < alias.len() {
        spans.push((start, alias.len()));
    }
    let mut best: Option<&str> = None;
    for i in 0..spans.len() {
        for j in i..spans.len() {
            let candidate = &alias[spans[i].0..spans[j].1];
            if known.contains(candidate) && best.is_none_or(|b| candidate.len() > b.len()) {
                best = Some(candidate);
            }
        }
    }
    best.unwrap_or("").to_string()
}

/// The callback and the portal both see the same portal-originated request; the
/// larger count is the best estimate of occupied sessions, never their sum. Pure.
fn occupied_sessions(callback_sessions: i64, portal_sessions: i64) -> i64 {
    callback_sessions.max(portal_sessions)
}

/// Estimated live decode speed from the portal rows: total estimated tokens
/// over the time since the oldest decode clock. Requires at least one second,
/// otherwise a first fragment would read as an absurd rate. Pure.
fn live_tps(tokens: i64, decode_min: Option<f64>, now: f64) -> Option<f64> {
    let since = decode_min?;
    let elapsed = now - since;
    if tokens <= 0 || elapsed < 1.0 {
        return None;
    }
    Some(((tokens as f64 / elapsed) * 10.0).round() / 10.0)
}

/// Pick the live decoded-token source: the streaming callback sees external
/// API clients, the portal gauge is the fallback when the callback has not
/// observed a token yet. Never sum them (a portal request appears in both). Pure.
fn decoded_progress(
    callback_tokens: i64,
    callback_decode: Option<f64>,
    portal_tokens: i64,
    portal_decode: Option<f64>,
    now: f64,
) -> (i64, Option<f64>) {
    if callback_tokens > 0 {
        (callback_tokens, live_tps(callback_tokens, callback_decode, now))
    } else {
        (portal_tokens, live_tps(portal_tokens, portal_decode, now))
    }
}

/// Average completed generation rate today: generated tokens over the wall
/// time of the finished requests. It includes prefill and queueing, so it is an
/// approximate supervision figure (`≈`), not the engine's decode speed. Pure.
fn avg_tps(generated: i64, wall_s: f64) -> Option<f64> {
    (generated > 0 && wall_s > 0.5).then(|| ((generated as f64 / wall_s) * 10.0).round() / 10.0)
}

/// Age of the oldest observed active session. Pure.
fn since_s(started_min: Option<f64>, now: f64) -> Option<f64> {
    started_min.map(|s| (now - s).max(0.0))
}

/// Resolve a SpendLogs row to an account: key metadata first, then the row's
/// `user` column, then the alias, then a short opaque key label. Pure.
fn resolve_spend_actor(
    known: &HashSet<String>,
    umap: &HashMap<String, String>,
    api_key: &str,
    user_col: &str,
    alias: &str,
) -> Option<String> {
    if !api_key.is_empty() && crate::spend::NON_USER_KEYS.contains(&api_key) {
        return None;
    }
    if let Some(u) = umap.get(api_key).filter(|u| !u.is_empty()) {
        return Some(u.clone());
    }
    let user_col = user_col.trim();
    if !user_col.is_empty() {
        return Some(user_col.to_string());
    }
    let from_alias = account_from_alias_in(known, alias);
    if !from_alias.is_empty() {
        return Some(from_alias);
    }
    if api_key.is_empty() {
        None
    } else {
        Some(format!("key {}…", api_key.chars().take(8).collect::<String>()))
    }
}

/// Names, avatars and effective admin flags, in three small reads.
async fn account_meta(db: &Database) -> (HashMap<String, AccountMeta>, HashSet<String>) {
    let owner = db.get_setting_set("owner_username").await.unwrap_or_default();
    let mut meta: HashMap<String, AccountMeta> = HashMap::new();

    let locals: Vec<LocalRow> = sqlx::query_as(
        "SELECT u.username, u.fullname, u.is_admin, g.is_admin, u.enabled FROM local_users u \
         LEFT JOIN user_groups g ON g.name = u.group_name",
    )
    .fetch_all(db.pool())
    .await
    .unwrap_or_default();
    for (u, fullname, is_admin, group_admin, enabled) in locals {
        // A local row is authoritative for the role (audit run-6): a stale
        // user_sources.last_is_admin must not light the Admin badge, and a
        // disabled account is not an active admin.
        meta.insert(
            u,
            AccountMeta {
                fullname: fullname.unwrap_or_default(),
                avatar_id: None,
                is_admin: enabled.unwrap_or(1) != 0
                    && (is_admin.unwrap_or(0) != 0 || group_admin.unwrap_or(0) != 0),
                blocked: false,
            },
        );
    }

    let sources: Vec<(String, Option<String>, Option<i64>)> =
        sqlx::query_as("SELECT username, fullname, last_is_admin FROM user_sources")
            .fetch_all(db.pool())
            .await
            .unwrap_or_default();
    for (u, fullname, last_admin) in sources {
        let fullname = fullname.unwrap_or_default();
        let is_admin = last_admin.unwrap_or(0) != 0 || u == owner;
        match meta.get_mut(&u) {
            Some(m) => {
                // Local rows were inserted just above and stay authoritative;
                // only a directory-only account takes last_is_admin.
                if m.fullname.trim().is_empty() {
                    m.fullname = fullname;
                }
            }
            None => {
                meta.insert(u, AccountMeta { fullname, avatar_id: None, is_admin, blocked: false });
            }
        }
    }

    let prefs: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT username, avatar_id FROM user_prefs")
            .fetch_all(db.pool())
            .await
            .unwrap_or_default();
    for (u, avatar) in prefs {
        match meta.get_mut(&u) {
            Some(m) => m.avatar_id = avatar,
            None => {
                meta.insert(u, AccountMeta { fullname: String::new(), avatar_id: avatar, is_admin: false, blocked: false });
            }
        }
    }

    // The owner is always admin, even when no local/directory row exists yet.
    if !owner.is_empty() {
        match meta.get_mut(&owner) {
            Some(m) => m.is_admin = true,
            None => {
                meta.insert(owner.clone(), AccountMeta { fullname: String::new(), avatar_id: None, is_admin: true, blocked: false });
            }
        }
    }

    // Blocked accounts are refused at login whatever their local/directory
    // role, so they must never wear the Admin badge (auth::account_state checks
    // blocked_users first). Carry the state to the UI as a « Bloqué » badge.
    let blocked: HashSet<String> = sqlx::query_scalar("SELECT username FROM blocked_users")
        .fetch_all(db.pool())
        .await
        .unwrap_or_default()
        .into_iter()
        .collect();
    for u in &blocked {
        match meta.get_mut(u) {
            Some(m) => {
                m.blocked = true;
                m.is_admin = false;
            }
            None => {
                meta.insert(u.clone(), AccountMeta { fullname: String::new(), avatar_id: None, is_admin: false, blocked: true });
            }
        }
    }

    let known = meta.keys().cloned().collect();
    (meta, known)
}

static CALLBACK: Mutex<Option<(Instant, Option<Vec<CallbackAgg>>)>> = Mutex::new(None);
static CALLBACK_FETCH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn cached_callback() -> Option<Option<Vec<CallbackAgg>>> {
    let guard = CALLBACK.lock().unwrap_or_else(|e| e.into_inner());
    let (at, value) = guard.as_ref()?;
    let ttl = if value.is_some() { CALLBACK_OK_TTL } else { CALLBACK_FAIL_TTL };
    (at.elapsed() < ttl).then(|| value.clone())
}

/// Read the `dgx_inflight` callback SQLite read-only. `None` means the database
/// could not be opened (missing permission, missing file); `Some(empty)` means
/// it was read and nobody is in flight. Cached 1 s (failures 5 s) and coalesced:
/// opening a fresh SQLite connection on every 2 s poll was both wasteful and
/// exposed to the writer's lock.
async fn callback_rows(known: &HashSet<String>) -> Option<Vec<CallbackAgg>> {
    if let Some(v) = cached_callback() {
        return v;
    }
    let _guard = CALLBACK_FETCH.lock().await;
    if let Some(v) = cached_callback() {
        return v;
    }
    let path = std::env::var("DGX_INFLIGHT_DB").unwrap_or_else(|_| "/run/dgx/litellm/inflight.db".to_string());
    let fetched = callback_rows_at(&path, known).await;
    *CALLBACK.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), fetched.clone()));
    fetched
}

/// Same read, explicit path, so tests can point at a throwaway SQLite file.
/// The live-progress columns are optional: a database written by a callback
/// that has not been restarted yet still yields sessions (tokens 0).
async fn callback_rows_at(path: &str, known: &HashSet<String>) -> Option<Vec<CallbackAgg>> {
    let mut conn = SqliteConnectOptions::new()
        .filename(&path)
        .read_only(true)
        .busy_timeout(Duration::from_millis(500))
        .connect()
        .await
        .ok()?;
    let live: Result<Vec<CallbackLiveRow>, _> = sqlx::query_as(
        "SELECT alias, CAST(user_id AS TEXT), model, CAST(started_at AS REAL), \
         COALESCE(tokens, 0), CAST(decode_since AS REAL) FROM inflight",
    )
    .fetch_all(&mut conn)
    .await;
    let rows: Vec<CallbackLiveRow> = match live {
        Ok(rows) => rows,
        Err(_) => {
            let basic: Option<Vec<CallbackBasicRow>> = sqlx::query_as(
                "SELECT alias, CAST(user_id AS TEXT), model, CAST(started_at AS REAL) FROM inflight",
            )
            .fetch_all(&mut conn)
            .await
            .ok();
            match basic {
                Some(rows) => rows.into_iter().map(|(a, u, m, s)| (a, u, m, s, 0, None)).collect(),
                None => {
                    let _ = conn.close().await;
                    return None;
                }
            }
        }
    };
    let _ = conn.close().await;
    let now = now_s();
    let mut out = Vec::new();
    for (alias, user_id, model, started_at, tokens, decode_since) in rows {
        let Some(started) = started_at else { continue };
        if now - started > CALLBACK_STALE_S {
            continue;
        }
        let alias = alias.unwrap_or_default();
        let user_id = user_id.unwrap_or_default();
        let mut account = account_from_alias_in(known, &alias);
        if account.is_empty() && known.contains(user_id.trim()) {
            account = user_id.trim().to_string();
        }
        if account.is_empty() {
            // An external client whose key alias does not name an account still
            // deserves to be seen (under its key alias) rather than vanish.
            account = alias.trim().to_string();
        }
        if account.is_empty() {
            account = user_id.trim().to_string();
        }
        if account.is_empty() {
            continue;
        }
        out.push((account, model.unwrap_or_default(), started, tokens.max(0), decode_since));
    }
    Some(out)
}

/// Portal in-flight rows: username, model, started_at, estimated tokens, decode clock.
async fn portal_rows(db: &Database, now: f64) -> Vec<(String, String, f64, i64, Option<f64>)> {
    sqlx::query_as(
        "SELECT username, COALESCE(model, ''), started_at, COALESCE(tokens, 0), decode_since \
         FROM inflight_requests WHERE started_at >= ?",
    )
    .bind(now - PORTAL_STALE_S)
    .fetch_all(db.pool())
    .await
    .unwrap_or_default()
}

static SPEND: Mutex<Option<(Instant, Option<SpendMap>)>> = Mutex::new(None);
static SPEND_FETCH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn cached_spend() -> Option<Option<SpendMap>> {
    let guard = SPEND.lock().unwrap_or_else(|e| e.into_inner());
    let (at, value) = guard.as_ref()?;
    (at.elapsed() < SPEND_TTL).then(|| value.clone())
}

/// Tokens/requests for the current local day, grouped by api_key then resolved
/// to an account. `None` = no spend database or query failure (unknown, not zero).
/// Cached 5 s (and failures too): completed totals only move at request end,
/// while live token progress comes from the portal rows on every poll.
async fn spend_today(pool: Option<&PgPool>, known: &HashSet<String>) -> Option<SpendMap> {
    if let Some(v) = cached_spend() {
        return v;
    }
    let _guard = SPEND_FETCH.lock().await;
    if let Some(v) = cached_spend() {
        return v;
    }
    let fetched = spend_today_uncached(pool, known).await;
    *SPEND.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), fetched.clone()));
    fetched
}

async fn spend_today_uncached(pool: Option<&PgPool>, known: &HashSet<String>) -> Option<SpendMap> {
    let pool = pool?;
    let umap = crate::spend::key_user_map(pool).await;
    let tz = crate::spend::local_tz();
    // The cache read follows ranking/sql.rs's safe JSON cast: usage_object values
    // are strings and a malformed or decimal value must not abort the snapshot.
    let cache_expr = "GREATEST(\
        CASE WHEN (metadata->'usage_object'->'prompt_tokens_details'->>'cached_tokens') ~ '^[0-9]{1,18}(\\.[0-9]+)?$' \
             THEN (metadata->'usage_object'->'prompt_tokens_details'->>'cached_tokens')::numeric::bigint ELSE 0 END, \
        CASE WHEN (metadata->'usage_object'->>'cache_read_input_tokens') ~ '^[0-9]{1,18}(\\.[0-9]+)?$' \
             THEN (metadata->'usage_object'->>'cache_read_input_tokens')::numeric::bigint ELSE 0 END)";
    let sql = format!(
        "SELECT api_key, COUNT(*)::bigint, \
                COALESCE(SUM(COALESCE(prompt_tokens,0)),0)::bigint, \
                COALESCE(SUM(COALESCE(completion_tokens,0)),0)::bigint, \
                COALESCE(SUM({cache_expr}),0)::bigint, \
                COALESCE(SUM(GREATEST(EXTRACT(EPOCH FROM (COALESCE(\"endTime\", \"startTime\") - \"startTime\")), 0)),0)::float8, \
                COALESCE(MAX(\"user\"), ''), COALESCE(MAX(metadata->>'user_api_key_alias'), ''), \
                EXTRACT(EPOCH FROM ((now() AT TIME ZONE 'UTC') - MAX(COALESCE(\"endTime\", \"startTime\"))))::float8 \
         FROM \"LiteLLM_SpendLogs\" \
         WHERE \"startTime\" >= (now() AT TIME ZONE 'UTC') - interval '26 hours' \
           AND ((\"startTime\" AT TIME ZONE 'UTC') AT TIME ZONE $1)::date = (now() AT TIME ZONE $1)::date \
         GROUP BY api_key"
    );
    let rows: Vec<SpendRow> =
        sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(tz).fetch_all(pool).await.ok()?;
    let mut out: SpendMap = HashMap::new();
    for (api_key, requests, prompt, completion, cache, wall_s, user_col, alias, age) in rows {
        let key = api_key.unwrap_or_default();
        let Some(account) = resolve_spend_actor(
            known,
            &umap,
            &key,
            user_col.as_deref().unwrap_or_default(),
            alias.as_deref().unwrap_or_default(),
        ) else {
            continue;
        };
        let totals = out.entry(account).or_default();
        totals.requests += requests;
        totals.prompt += prompt;
        totals.generated += completion;
        totals.cache += cache;
        totals.wall_s += wall_s.max(0.0);
        if let Some(age) = age {
            push_min(&mut totals.last_s, age.max(0.0));
        }
    }
    Some(out)
}

static BACKLOG: Mutex<Option<(Instant, Option<Value>)>> = Mutex::new(None);
static BACKLOG_FETCH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn cached_backlog() -> Option<Option<Value>> {
    let guard = BACKLOG.lock().unwrap_or_else(|e| e.into_inner());
    let (at, value) = guard.as_ref()?;
    let ttl = if value.is_some() { BACKLOG_OK_TTL } else { BACKLOG_FAIL_TTL };
    (at.elapsed() < ttl).then(|| value.clone())
}

/// LiteLLM `/health/backlog` (docs/proxy/health): in-flight requests on the
/// worker, plus admitted/queued/rejected counters. Successes are cached 1 s,
/// failures 5 s, and concurrent callers coalesce on one attempt, so an
/// unreachable gateway cannot make every 2 s poll wait on a fresh 2 s timeout.
async fn gateway_backlog() -> Option<Value> {
    if let Some(v) = cached_backlog() {
        return v;
    }
    let _guard = BACKLOG_FETCH.lock().await;
    if let Some(v) = cached_backlog() {
        return v;
    }
    let key = std::env::var("LITELLM_MASTER_KEY").unwrap_or_default();
    let fetched = if key.is_empty() {
        None
    } else {
        let base = crate::probes::litellm_url();
        match crate::sidecars::http()
            .get(format!("{base}/health/backlog"))
            .timeout(Duration::from_secs(2))
            .bearer_auth(key)
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => r.json::<Value>().await.ok().map(|d| {
                json!({
                    "in_flight": d.get("in_flight_requests").and_then(Value::as_i64),
                    "admitted": d.get("admitted_requests").and_then(Value::as_i64),
                    "queued": d.get("queued_requests").and_then(Value::as_i64),
                    "rejected": d.get("rejected_requests").and_then(Value::as_i64),
                })
            }),
            _ => None,
        }
    };
    *BACKLOG.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), fetched.clone()));
    fetched
}

/// Build the admin live-supervision payload. Admin-only at the route layer.
pub async fn admin_live(db: &Database, pool: Option<&PgPool>) -> Value {
    let now = now_s();
    let (meta, known) = account_meta(db).await;
    let health_fut = crate::health::vllm_health(db, pool);
    let backlog_fut = gateway_backlog();
    let portal_fut = portal_rows(db, now);
    let callback_fut = callback_rows(&known);
    let spend_fut = spend_today(pool, &known);
    let (health, backlog, portal, callback, spend) =
        tokio::join!(health_fut, backlog_fut, portal_fut, callback_fut, spend_fut);

    let mut agg: HashMap<String, UserAgg> = HashMap::new();

    for (u, model, started, tokens, decode_since) in portal {
        let a = agg.entry(u.clone()).or_default();
        a.portal_sessions += 1;
        a.portal_tokens += tokens.max(0);
        push_min(&mut a.portal_started_min, started);
        if let Some(d) = decode_since {
            push_min(&mut a.portal_decode_min, d);
        }
        if !model.trim().is_empty() {
            a.portal_models.insert(model);
        }
    }
    let callback_available = callback.is_some();
    for (u, model, started, tokens, decode_since) in callback.unwrap_or_default() {
        let a = agg.entry(u).or_default();
        a.callback_sessions += 1;
        a.callback_tokens += tokens;
        push_min(&mut a.callback_started_min, started);
        if let Some(d) = decode_since {
            push_min(&mut a.callback_decode_min, d);
        }
        if !model.trim().is_empty() {
            a.callback_models.insert(model);
        }
    }
    let spend_available = spend.is_some();
    for (u, s) in spend.unwrap_or_default() {
        let a = agg.entry(u).or_default();
        a.requests_today += s.requests;
        a.prompt_today += s.prompt;
        a.generated_today += s.generated;
        a.cache_today += s.cache;
        a.wall_seconds_today += s.wall_s;
        if let Some(last) = s.last_s {
            push_min(&mut a.last_completed_s, last);
        }
    }

    let mut users: Vec<Value> = agg
        .into_iter()
        .filter_map(|(username, a)| {
            let sessions = occupied_sessions(a.callback_sessions, a.portal_sessions);
            let active = sessions > 0;
            if !active && a.requests_today == 0 {
                return None;
            }
            let m = meta.get(&username).cloned().unwrap_or_default();
            let fullname = if m.fullname.trim().is_empty() { username.clone() } else { m.fullname };
            let oldest = match (a.callback_started_min, a.portal_started_min) {
                (Some(c), Some(p)) => Some(c.min(p)),
                (Some(c), None) => Some(c),
                (None, Some(p)) => Some(p),
                (None, None) => None,
            };
            let since = since_s(oldest, now);
            let mut models: Vec<String> = a.callback_models.union(&a.portal_models).cloned().collect();
            models.sort();
            let last_s = if active { Some(0.0) } else { a.last_completed_s.map(|s| s.max(0.0)) };
            // Live decode estimate: the streaming callback sees external API
            // clients too; the portal gauge is the fallback when the callback
            // has not observed a token yet.
            let (live_tokens, live_tps_value) = decoded_progress(
                a.callback_tokens,
                a.callback_decode_min,
                a.portal_tokens,
                a.portal_decode_min,
                now,
            );
            Some(json!({
                "username": username,
                "fullname": fullname,
                "avatar_id": m.avatar_id,
                "is_admin": m.is_admin,
                "blocked": m.blocked,
                "live": active,
                "sessions": sessions,
                "portal_sessions": a.portal_sessions,
                "gateway_sessions": a.callback_sessions,
                "since_s": since,
                "models": models,
                "live_tokens": live_tokens,
                "live_tps": live_tps_value,
                "generated_today": a.generated_today,
                "prompt_today": a.prompt_today,
                "cache_read_today": a.cache_today,
                "total_today": a.prompt_today + a.generated_today,
                "avg_tps_today": avg_tps(a.generated_today, a.wall_seconds_today),
                "requests_today": a.requests_today,
                "last_s": last_s,
            }))
        })
        .collect();

    // Active accounts first (most sessions, then oldest session), then the
    // day's contributors by generated tokens; stable name tiebreak.
    let key = |u: &Value| {
        (
            u["live"].as_bool().unwrap_or(false),
            u["sessions"].as_i64().unwrap_or(0),
            u["since_s"].as_f64().unwrap_or(0.0),
            u["generated_today"].as_i64().unwrap_or(0),
        )
    };
    users.sort_by(|a, b| {
        let (al, as_, asince, ag) = key(a);
        let (bl, bs, bsince, bg) = key(b);
        bl.cmp(&al)
            .then_with(|| bs.cmp(&as_))
            .then_with(|| bsince.partial_cmp(&asince).unwrap_or(std::cmp::Ordering::Equal))
            .then_with(|| bg.cmp(&ag))
            .then_with(|| a["username"].as_str().unwrap_or("").cmp(b["username"].as_str().unwrap_or("")))
    });

    let live_users = users.iter().filter(|u| u["live"].as_bool().unwrap_or(false)).count() as i64;
    let active_sessions: i64 = users.iter().map(|u| u["sessions"].as_i64().unwrap_or(0)).sum();
    let generated_today: i64 = users.iter().map(|u| u["generated_today"].as_i64().unwrap_or(0)).sum();
    let prompt_today: i64 = users.iter().map(|u| u["prompt_today"].as_i64().unwrap_or(0)).sum();
    let cache_today: i64 = users.iter().map(|u| u["cache_read_today"].as_i64().unwrap_or(0)).sum();
    let requests_today: i64 = users.iter().map(|u| u["requests_today"].as_i64().unwrap_or(0)).sum();
    let live_tokens: i64 = users.iter().map(|u| u["live_tokens"].as_i64().unwrap_or(0)).sum();
    let users_today = users.len() as i64;
    let slots = health.get("slots").cloned().unwrap_or(Value::Null);

    json!({
        "modelhealth": health,
        "gateway": backlog,
        // Virtual chat aliases (`auto-model`, `custom/auto-model`, ...) are the
        // same served model; the UI must not present them as requested models.
        "chat_aliases": crate::litellm_models::chat_aliases(),
        "summary": {
            "active_users": live_users,
            "active_sessions": active_sessions,
            "users_today": users_today,
            "generated_today": generated_today,
            "prompt_today": prompt_today,
            "cache_today": cache_today,
            "total_today": prompt_today + generated_today,
            "requests_today": requests_today,
            "live_tokens": live_tokens,
            "engine_busy": slots.get("busy").and_then(Value::as_i64),
            "engine_total": slots.get("total").and_then(Value::as_i64),
        },
        "users": users,
        "sources": {
            "callback": callback_available,
            "spend": spend_available,
            "gateway": backlog.is_some(),
        },
        "generated_at": now,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    fn known() -> HashSet<String> {
        ["alice", "bob", "carol"].into_iter().map(str::to_string).collect()
    }

    #[test]
    fn aliases_resolve_to_a_known_account() {
        let k = known();
        assert_eq!(account_from_alias_in(&k, "alice"), "alice");
        assert_eq!(account_from_alias_in(&k, "laptop-bob"), "bob");
        assert_eq!(account_from_alias_in(&k, "device_carol-2"), "carol");
        assert_eq!(account_from_alias_in(&k, "shared-key"), "");
        assert_eq!(account_from_alias_in(&k, "  "), "");
    }

    #[test]
    fn aliases_with_separators_match_the_longest_known_account() {
        let k: HashSet<String> = ["jean-luc", "j_doe", "alice", "alice-bob"].into_iter().map(str::to_string).collect();
        assert_eq!(account_from_alias_in(&k, "jean-luc-1700000000"), "jean-luc");
        assert_eq!(account_from_alias_in(&k, "laptop-j_doe-1700"), "j_doe");
        assert_eq!(account_from_alias_in(&k, "alice-bob-12"), "alice-bob", "longest wins over alice");
        let device: HashSet<String> = ["laptop", "jean-luc"].into_iter().map(str::to_string).collect();
        assert_eq!(account_from_alias_in(&device, "laptop-jean-luc-1700"), "jean-luc", "longest wins over the first fragment");
        assert_eq!(account_from_alias_in(&k, "laptop-alice"), "alice");
        assert_eq!(account_from_alias_in(&k, "jean-luc"), "jean-luc");
        assert_eq!(account_from_alias_in(&k, "laptop-unknown"), "");
    }

    #[test]
    fn sessions_are_not_double_counted() {
        assert_eq!(occupied_sessions(2, 1), 2);
        assert_eq!(occupied_sessions(0, 3), 3);
        assert_eq!(occupied_sessions(0, 0), 0);
    }

    #[test]
    fn live_tps_waits_for_a_real_decode_window() {
        let now = 1_000.0;
        assert_eq!(live_tps(100, Some(990.0), now), Some(10.0));
        assert_eq!(live_tps(100, Some(999.5), now), None);
        assert_eq!(live_tps(0, Some(900.0), now), None);
        assert_eq!(live_tps(100, None, now), None);
        assert_eq!(since_s(Some(970.0), now), Some(30.0));
        assert_eq!(since_s(None, now), None);
    }

    #[tokio::test]
    async fn callback_rows_tolerate_an_old_schema_without_progress_columns() {
        let path = std::env::temp_dir().join(format!("dgx-inflight-oldschema-{}-{}.db", std::process::id(), now_s() as i64));
        let options = SqliteConnectOptions::new().filename(&path).create_if_missing(true);
        let pool = sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect_with(options).await.unwrap();
        sqlx::query("CREATE TABLE inflight (request_key TEXT PRIMARY KEY, alias TEXT, user_id TEXT, model TEXT, started_at REAL NOT NULL)")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO inflight VALUES ('k1','laptop-bob','', 'qwen', ?)")
            .bind(now_s() - 4.0).execute(&pool).await.unwrap();
        pool.close().await;
        let rows = callback_rows_at(path.to_str().unwrap(), &known()).await.expect("old callback schema readable");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, "bob");
        assert_eq!(rows[0].3, 0, "missing progress columns read as unknown, not an error");
        assert!(rows[0].4.is_none());
        let _ = std::fs::remove_file(&path);
    }

    async fn test_db() -> Database {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        Database::from_pool(pool)
    }

    #[tokio::test]
    async fn account_meta_merges_local_directory_prefs_and_owner() {
        let db = test_db().await;
        sqlx::query("INSERT INTO user_groups (name, is_admin, created_at) VALUES ('admins', 1, '2026-01-01')")
            .execute(db.pool()).await.unwrap();
        sqlx::query("INSERT INTO local_users (username, password_hash, fullname, is_admin, group_name, enabled, created_at) VALUES ('alice','x','Alice A',0,'admins',1,'2026-01-01')")
            .execute(db.pool()).await.unwrap();
        sqlx::query("INSERT INTO user_sources (username, sources, fullname, last_is_admin) VALUES ('bob','ldap','Bob B',0)")
            .execute(db.pool()).await.unwrap();
        // Stale directory flag on a local account must NOT make it admin.
        sqlx::query("INSERT INTO user_sources (username, sources, fullname, last_is_admin) VALUES ('alice','ldap','Stale Alice',1)")
            .execute(db.pool()).await.unwrap();
        sqlx::query("INSERT INTO user_sources (username, sources, fullname, last_is_admin) VALUES ('carol','ldap','Carol C',0)")
            .execute(db.pool()).await.unwrap();
        sqlx::query("INSERT INTO user_prefs (username, avatar_id) VALUES ('alice','claude')")
            .execute(db.pool()).await.unwrap();
        sqlx::query("INSERT INTO settings (key, value) VALUES ('owner_username','carol')")
            .execute(db.pool()).await.unwrap();
        let (meta, known) = account_meta(&db).await;
        assert!(known.contains("alice") && known.contains("bob") && known.contains("carol"));
        assert_eq!(meta["alice"].fullname, "Alice A");
        assert_eq!(meta["alice"].avatar_id.as_deref(), Some("claude"));
        assert!(meta["alice"].is_admin, "group admin wins, not the stale directory flag");
        assert_eq!(meta["alice"].fullname, "Alice A", "local fullname is authoritative");
        assert_eq!(meta["bob"].fullname, "Bob B");
        assert!(!meta["bob"].is_admin);
        assert!(meta["carol"].is_admin, "owner is always admin");
        // A local row that is not admin keeps the badge off even with a stale flag.
        sqlx::query("INSERT INTO local_users (username, password_hash, fullname, is_admin, enabled, created_at) VALUES ('dave','x','Dave D',0,1,'2026-01-01')")
            .execute(db.pool()).await.unwrap();
        sqlx::query("INSERT INTO user_sources (username, sources, fullname, last_is_admin) VALUES ('dave','ldap','Dave D',1)")
            .execute(db.pool()).await.unwrap();
        let (meta, _) = account_meta(&db).await;
        assert!(!meta["dave"].is_admin, "stale directory admin ignored for a local account");
        // Disabled and blocked local admins lose the badge too.
        sqlx::query("INSERT INTO local_users (username, password_hash, fullname, is_admin, enabled, created_at) VALUES ('erin','x','Erin E',1,1,'2026-01-01')")
            .execute(db.pool()).await.unwrap();
        sqlx::query("INSERT INTO blocked_users (username, blocked_at) VALUES ('erin','2026-01-02')")
            .execute(db.pool()).await.unwrap();
        sqlx::query("INSERT INTO local_users (username, password_hash, fullname, is_admin, enabled, created_at) VALUES ('frank','x','Frank F',1,0,'2026-01-01')")
            .execute(db.pool()).await.unwrap();
        let (meta, _) = account_meta(&db).await;
        assert!(meta["erin"].blocked && !meta["erin"].is_admin, "blocked admin loses the badge");
        assert!(!meta["frank"].is_admin, "disabled local admin is not an active admin");
    }

    #[tokio::test]
    async fn portal_rows_carry_model_tokens_and_decode_clock() {
        let db = test_db().await;
        let now = now_s();
        sqlx::query("INSERT INTO inflight_requests (id, username, started_at, tokens, decode_since, model) VALUES ('r1','alice',?,120,?,'qwen')")
            .bind(now - 8.0).bind(now - 6.0).execute(db.pool()).await.unwrap();
        let rows = portal_rows(&db, now).await;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, "alice");
        assert_eq!(rows[0].1, "qwen");
        assert_eq!(rows[0].3, 120);
        assert!(rows[0].4.is_some());
    }

    #[tokio::test]
    async fn callback_rows_map_aliases_and_ignore_expired_rows() {
        let path = std::env::temp_dir().join(format!("dgx-inflight-test-{}-{}.db", std::process::id(), now_s() as i64));
        let options = SqliteConnectOptions::new().filename(&path).create_if_missing(true);
        let pool = sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect_with(options).await.unwrap();
        sqlx::query("CREATE TABLE inflight (request_key TEXT PRIMARY KEY, alias TEXT, user_id TEXT, model TEXT, started_at REAL NOT NULL, tokens INTEGER NOT NULL DEFAULT 0, decode_since REAL)")
            .execute(&pool).await.unwrap();
        let now = now_s();
        sqlx::query("INSERT INTO inflight VALUES ('k1','laptop-bob','', 'qwen', ?, 420, ?)")
            .bind(now - 12.0).bind(now - 10.0).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO inflight VALUES ('k2','', 'alice', 'auto-model', ?, 0, NULL)")
            .bind(now - 3.0).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO inflight VALUES ('k3','external-key','', 'qwen', ?, 0, NULL)")
            .bind(now - 2.0).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO inflight VALUES ('k4','laptop-bob','', 'qwen', ?, 0, NULL)")
            .bind(now - 10_000.0).execute(&pool).await.unwrap();
        pool.close().await;
        let rows = callback_rows_at(path.to_str().unwrap(), &known()).await.expect("callback readable");
        assert_eq!(rows.len(), 3, "expired row skipped");
        assert!(rows.iter().any(|(u, m, _, t, d)| u == "bob" && m == "qwen" && *t == 420 && d.is_some()));
        assert!(rows.iter().any(|(u, m, _, t, _)| u == "alice" && m == "auto-model" && *t == 0));
        assert!(rows.iter().any(|(u, _, _, _, _)| u == "external-key"), "unknown alias still visible");
        assert!(callback_rows_at("/nonexistent/path/none.db", &known()).await.is_none());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn decoded_progress_prefers_the_callback_and_falls_back_to_the_portal() {
        let now = 1_000.0;
        assert_eq!(decoded_progress(50, Some(995.0), 999, Some(900.0), now), (50, Some(10.0)));
        assert_eq!(decoded_progress(0, None, 40, Some(996.0), now), (40, Some(10.0)));
        assert_eq!(decoded_progress(0, None, 0, None, now), (0, None));
    }

    #[test]
    fn average_rate_uses_only_real_wall_time() {
        assert_eq!(avg_tps(100, 10.0), Some(10.0));
        assert_eq!(avg_tps(100, 0.2), None);
        assert_eq!(avg_tps(0, 10.0), None);
    }

    #[test]
    fn spend_rows_resolve_through_the_key_then_user_then_alias() {
        let k = known();
        let mut map = HashMap::new();
        map.insert("hashed-key".to_string(), "alice".to_string());
        assert_eq!(resolve_spend_actor(&k, &map, "hashed-key", "", ""), Some("alice".into()));
        assert_eq!(resolve_spend_actor(&k, &map, "unknown-key", "bob", ""), Some("bob".into()));
        assert_eq!(resolve_spend_actor(&k, &map, "unknown-key", "", "laptop-carol"), Some("carol".into()));
        assert_eq!(resolve_spend_actor(&k, &map, "abcdef1234567890", "", ""), Some("key abcdef12…".into()));
        assert_eq!(resolve_spend_actor(&k, &map, "litellm_proxy_master_key", "", ""), None);
        assert_eq!(resolve_spend_actor(&k, &map, "", "", ""), None);
    }
}
