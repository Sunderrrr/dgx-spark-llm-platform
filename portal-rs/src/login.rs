//! Signing an account in (app.py `login`, local_users.py): a local account by its
//! werkzeug hash, a directory account by LDAP bind (ldap.rs). The lockout counters
//! are shared with the Flask copy while it ran; the session is opened in the shared
//! store. The passkey second factor is checked in webauthn.rs.
use hmac::Hmac;
use sha2::Sha256;
use crate::clock::now_s;

/// werkzeug `check_password_hash` for the `scrypt:` and `pbkdf2:` methods.
pub fn check_password_hash(stored: &str, password: &str) -> bool {
    let mut parts = stored.splitn(3, '$');
    let (Some(method), Some(salt), Some(hash)) = (parts.next(), parts.next(), parts.next()) else { return false };
    let m: Vec<&str> = method.split(':').collect();
    let derived: Option<Vec<u8>> = match m.as_slice() {
        ["scrypt", n, r, p] => (|| {
            let n: u64 = n.parse().ok()?;
            if !n.is_power_of_two() {
                return None;
            }
            let params = scrypt::Params::new(n.trailing_zeros() as u8, r.parse().ok()?, p.parse().ok()?, 64).ok()?;
            let mut out = vec![0u8; 64];
            scrypt::scrypt(password.as_bytes(), salt.as_bytes(), &params, &mut out).ok()?;
            Some(out)
        })(),
        ["pbkdf2", "sha256", iterations] => (|| {
            let it: u32 = iterations.parse().ok()?;
            let mut out = vec![0u8; 32];
            pbkdf2::pbkdf2::<Hmac<Sha256>>(password.as_bytes(), salt.as_bytes(), it, &mut out).ok()?;
            Some(out)
        })(),
        _ => None,
    };
    derived.is_some_and(|d| crate::auth::constant_time_eq(hex::encode(d).as_bytes(), hash.as_bytes()))
}

/// The throwaway hash checked for an unknown account: the same KDF cost, no
/// enumeration oracle in the response time.
pub const DUMMY_HASH: &str = "scrypt:32768:8:1$bTh6vRk0aQ2c9LxW$2c1f8d2a3b4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f";

/// `USERNAME_RE`.
pub fn valid_username(u: &str) -> bool {
    (1..=64).contains(&u.len()) && u.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// `_safe_next`: only a local relative path, else the home page. Control
/// characters (tab, newline, NUL, …) and backslashes are refused: the target
/// goes into a `Location` header and a redirect link.
pub fn safe_next(target: Option<&str>) -> String {
    let Some(t) = target.filter(|t| !t.is_empty()) else { return "/".into() };
    if t.chars().any(char::is_control) || t.contains('\\') || !t.starts_with('/') || t.starts_with("//") || t.contains("://") {
        return "/".into();
    }
    let (scheme, host, _) = crate::skillstore::url_parts(t);
    if !scheme.is_empty() || !host.is_empty() {
        return "/".into();
    }
    t.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hashes made by werkzeug's generate_password_hash for « correct horse ».
    #[test]
    fn a_managed_name_never_falls_through_to_the_directory() {
        // Audit 2026-11-23, finding 2: the directory used to get a second chance at
        // a local username after a failed local hash.
        assert_eq!(credential_source(true, true, true), CredentialSource::Local);
        assert_eq!(credential_source(true, true, false), CredentialSource::Refused);
        assert_eq!(credential_source(true, false, true), CredentialSource::Refused);
        assert_eq!(credential_source(true, false, false), CredentialSource::Refused);
        assert_eq!(credential_source(false, true, true), CredentialSource::Directory);
        assert_eq!(credential_source(false, false, false), CredentialSource::Directory);
    }

    #[test]
    fn werkzeug_hashes() {
        let fx: serde_json::Value = serde_json::from_str(include_str!("../tests/fixtures/werkzeug_hashes.json")).unwrap();
        for h in fx["hashes"].as_array().unwrap() {
            let h = h.as_str().unwrap();
            assert!(check_password_hash(h, "correct horse"), "{h}");
            assert!(!check_password_hash(h, "correct horsE"), "{h}");
        }
        assert!(!check_password_hash("plain", "plain"));
        assert!(!check_password_hash(DUMMY_HASH, "mot-de-passe-factice"));
    }

    #[test]
    fn redirect_targets() {
        assert_eq!(safe_next(Some("/playground?x=1")), "/playground?x=1");
        assert_eq!(safe_next(Some("/image/file/a b/é")), "/image/file/a b/é", "a local accented path is kept for the encoder");
        for bad in ["//evil.com", "/\\evil.com", "https://evil.com", "evil", "/a\tb", "/a\rb", "/a\0b", "/a\u{7f}b"] {
            assert_eq!(safe_next(Some(bad)), "/", "{bad}");
        }
        assert_eq!(safe_next(None), "/");
    }
}

use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value};
use sqlx::{Sqlite, SqlitePool, Transaction};

use crate::AppState;

/// `_login_locked`: seconds of lock left on a key.
pub async fn locked(pool: &sqlx::SqlitePool, key: &str) -> i64 {
    let until: Option<Option<f64>> = sqlx::query_scalar("SELECT locked_until FROM login_attempts WHERE key=?").bind(key).fetch_optional(pool).await.ok().flatten();
    match until.flatten() {
        Some(u) if u != 0.0 => ((u - now_s()) as i64).max(0),
        _ => 0,
    }
}

/// `_record_user_source`: the cumulative sign-in sources of an account.
pub(crate) async fn record_source(pool: &sqlx::SqlitePool, username: &str, source: &str, fullname: &str, is_admin: bool) {
    let Ok(mut tx) = pool.begin().await else { return };
    if record_source_tx(&mut tx, username, source, fullname, is_admin).await.is_ok() {
        let _ = tx.commit().await;
    }
}

/// `_record_user_source` inside a caller's transaction: a sign-in records its
/// source together with its session row, one commit instead of two.
async fn record_source_tx(tx: &mut Transaction<'_, Sqlite>, username: &str, source: &str, fullname: &str, is_admin: bool) -> Result<(), sqlx::Error> {
    let row: Option<Option<String>> = sqlx::query_scalar("SELECT sources FROM user_sources WHERE username=?").bind(username).fetch_optional(&mut **tx).await.ok().flatten();
    let mut srcs: std::collections::BTreeSet<String> = row.flatten().unwrap_or_default().split(',').filter(|s| !s.is_empty()).map(str::to_string).collect();
    srcs.insert(source.to_string());
    sqlx::query(
        "INSERT INTO user_sources (username, sources, fullname, last_source, last_seen, last_is_admin) VALUES (?,?,?,?,?,?) \
         ON CONFLICT(username) DO UPDATE SET sources=excluded.sources, fullname=COALESCE(excluded.fullname, user_sources.fullname), \
         last_source=excluded.last_source, last_seen=excluded.last_seen, last_is_admin=excluded.last_is_admin",
    )
    // `last_is_admin` is the directory fallback for accounts WITHOUT a
    // local_users row. A local sign-in must not write an admin bit there: it
    // would outlive a demotion (run-6). Local authority is the local row.
    .bind(username).bind(srcs.into_iter().collect::<Vec<_>>().join(",")).bind(fullname).bind(source)
    .bind(crate::keys::iso(&chrono::Local::now().naive_local())).bind(i64::from(is_admin && source != "local"))
    .execute(&mut **tx).await?;
    Ok(())
}

/// Run the throwaway KDF of a name with no local row CONCURRENTLY with the
/// directory round-trip.
///
/// The directory decides that path, but the same KDF work still runs on every
/// attempt (so a local account with a wrong password and an unknown name cost
/// the same KDF), on the blocking pool: `spawn_blocking` is what makes the
/// overlap real — awaiting an inline KDF would run it serially and save nothing.
/// The response costs max(KDF, bind), never their sum.
async fn kdf_and_directory<K, T, F>(kdf_work: K, directory: F) -> (bool, T)
where
    K: FnOnce() -> bool + Send + 'static,
    F: std::future::Future<Output = T>,
{
    let kdf = tokio::task::spawn_blocking(kdf_work);
    let (kdf_res, other) = tokio::join!(kdf, directory);
    (kdf_res.unwrap_or(false), other)
}

fn internal_error() -> Response {
    crate::auth::html_status(StatusCode::INTERNAL_SERVER_ERROR)
}

/// POST /login - a local or LDAP account's sign-in; a blocked account and
/// the passkey second factor are checked here too (webauthn.rs for the latter).
/// Which credential source may serve a username. A row in `local_users` makes the
/// name platform-managed: the directory never gets a second chance at it.
#[derive(Debug, PartialEq, Eq)]
pub enum CredentialSource {
    Local,
    Directory,
    Refused,
}

/// The rule, alone so a test can pin it: `local_row` is "a row exists for this
/// username" (enabled or not), `enabled` its flag, `password_ok` the hash check.
pub fn credential_source(local_row: bool, enabled: bool, password_ok: bool) -> CredentialSource {
    match (local_row, enabled, password_ok) {
        (false, _, _) => CredentialSource::Directory,
        (true, true, true) => CredentialSource::Local,
        // Managed, disabled, or wrong password: a failed login, never the directory.
        (true, _, _) => CredentialSource::Refused,
    }
}

pub async fn login(state: AppState, headers: HeaderMap, connect: Option<std::net::SocketAddr>, uri: axum::http::Uri, body: axum::body::Bytes) -> Response {
    let form = crate::handlers::form_of(&headers, &body);
    let pool = state.db.pool();

    // ONE web_sessions read serves the CSRF check and the "already signed in"
    // redirect: both used to load (and hash) the same row twice.
    let existing_token = crate::auth::get_session_token(&headers);
    let current: Option<Value> = match &existing_token {
        Some(t) => match state.db.get_session(t).await {
            Ok(d) => d,
            Err(_) => return crate::auth::AuthError::Unavailable.into_response(),
        },
        None => None,
    };
    if !crate::auth::csrf_matches(current.as_ref(), form.get("csrf_token").map(String::as_str), &headers) {
        return crate::auth::csrf_refused();
    }
    if let (Some(t), Some(data)) = (existing_token.as_deref(), current) {
        if crate::auth::require_session_loaded(&state.db, t, data).await.is_ok() {
            return (StatusCode::FOUND, [(axum::http::header::LOCATION, "/")], crate::auth::werkzeug_redirect_body("/")).into_response();
        }
    }

    let username = crate::memory::py_strip(form.get("username").map_or("", String::as_str)).to_lowercase();
    let password = form.get("password").cloned().unwrap_or_default();
    if !valid_username(&username) {
        return (StatusCode::UNAUTHORIZED, [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")], "").into_response();
    }
    let ip = crate::auth::client_ip(&headers, connect.map(|c| c.ip()));
    let (key, ukey) = (format!("{ip}|{username}"), format!("user:{username}"));

    // Lock state (both keys) and the local row in ONE statement: three PK
    // lookups that used to be three round-trips.
    let pre: (Option<f64>, Option<f64>, Option<String>, Option<String>, Option<i64>) = sqlx::query_as(
        "SELECT l.locked_until, u.locked_until, lu.password_hash, lu.fullname, lu.enabled \
         FROM (SELECT ? AS username) q \
         LEFT JOIN login_attempts l ON l.key = ? \
         LEFT JOIN login_attempts u ON u.key = ? \
         LEFT JOIN local_users lu ON lu.username = q.username",
    )
    .bind(&username)
    .bind(&key)
    .bind(&ukey)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .unwrap_or((None, None, None, None, None));
    let lock_left = |until: Option<f64>| match until {
        Some(u) if u != 0.0 => ((u - now_s()) as i64).max(0),
        _ => 0,
    };
    if lock_left(pre.0) > 0 || lock_left(pre.1) > 0 {
        return (StatusCode::UNAUTHORIZED, [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")], "").into_response();
    }
    // Reserve an attempt atomically BEFORE the expensive KDF/LDAP check. The
    // old read-modify-write let N concurrent guesses all pass the lock gate and
    // overwrite the same failure count (audit run-6). The first six attempts in
    // the window pass; any concurrent request that gets a value above six is
    // refused before verification.
    if !reserve_attempts(pool, &[&key, &ukey]).await {
        return (StatusCode::TOO_MANY_REQUESTS, [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")], "").into_response();
    }
    let row: Option<(String, Option<String>, i64)> = match (pre.2, pre.4) {
        (Some(hash), Some(enabled)) => Some((hash, pre.3, enabled)),
        _ => None,
    };

    // A local row is AUTHORITATIVE for its username. Until 2026-11-23 a failed
    // local hash fell through to the directory bind with the same name, so a
    // same-named directory entry opened this account and inherited its local
    // role (audit finding 2). The directory is a fallback for names the platform
    // does not manage, never a second way into a managed one.
    let (source, fullname, ldap_admin, ldap_groups) = match row {
        Some((hash, fullname, enabled)) => {
            // A disabled local row keeps the same KDF cost (DUMMY_HASH) so it
            // cannot be told from an enabled one before the refusal.
            let hash = if enabled != 0 { hash } else { DUMMY_HASH.to_string() };
            let pw = password.clone();
            let ok = tokio::task::spawn_blocking(move || check_password_hash(&hash, &pw)).await.unwrap_or(false);
            if credential_source(true, enabled != 0, ok) == CredentialSource::Local {
                ("local", fullname, false, None)
            } else {
                // The attempt was counted and locked (if needed) in reserve_attempts.
                return (StatusCode::UNAUTHORIZED, [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")], "").into_response();
            }
        }
        None => {
            // No local row: the directory decides. The dummy KDF still runs for
            // every such attempt (same hash, same cost as a managed account's
            // check), on the blocking pool and CONCURRENTLY with the directory
            // round-trip: the answer costs max(KDF, bind), not their sum.
            let dummy_pw = password.clone();
            let (_, ldap_res) = kdf_and_directory(
                move || check_password_hash(DUMMY_HASH, &dummy_pw),
                crate::ldap::authenticate(pool, &username, &password),
            )
            .await;
            match ldap_res {
                Some((admin, name, groups)) => {
                    // The directory is the authority for this login: the groups an
                    // SSO claim left behind are stale by construction and must not
                    // keep granting a right the directory no longer gives (red-team,
                    // 2026-11-23).
                    crate::handlers::admin_groups::clear_source(pool, &username, "sso").await;
                    ("ldap", Some(name), admin, Some(groups))
                }
                None => {
                    // Counted by reserve_attempts before verification.
                    return (StatusCode::UNAUTHORIZED, [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")], "").into_response();
                }
            }
        }
    };

    let facts = match state.db.get_account_facts(&username).await {
        Ok(f) => f,
        Err(_) => return internal_error(),
    };
    if facts.blocked {
        // `_refuse_if_blocked`: after the credentials, so a blocked account is
        // told the truth; the JSON body lets the page show the message as is.
        crate::sessions::log_audit(pool, &username, "login.refuse", "compte bloqué par un administrateur").await;
        return (
            StatusCode::FORBIDDEN,
            axum::Json(serde_json::json!({"ok": false, "error": "Accès révoqué pour ce compte. Contacte un administrateur.", "blocked": true})),
        )
            .into_response();
    }
    let passkey: Option<Option<i64>> = sqlx::query_scalar("SELECT enabled FROM user_security WHERE username=?").bind(&username).fetch_optional(pool).await.ok().flatten();
    let second_factor = passkey.flatten().unwrap_or(0) != 0;
    let fullname = fullname.filter(|f| !f.is_empty()).unwrap_or_else(|| username.clone());

    // `_import_directory_groups`: the directory's groups come down with the
    // login, and an admin group of the portal makes its members admins.
    let is_admin = match ldap_groups {
        None => facts.local.is_some_and(|l| l.is_admin),
        Some(groups) => {
            crate::handlers::import_groups(pool, &username, "ldap", &groups).await;
            ldap_admin || crate::handlers::rights_from_groups(&state, &username).await.0
        }
    };

    let keys = [key.as_str(), ukey.as_str()];
    if second_factor {
        // A valid password is not a session yet: the passkey's challenge is the
        // next step. The failure counters and source bookkeeping are settled
        // first, as before: the finish opens the session without re-checking them.
        reset_keys(pool, &keys).await;
        record_source(pool, &username, source, &fullname, is_admin).await;
        if source == "ldap" {
            crate::handlers::apply_group_quota(&state, &username).await;
        }
        return match crate::handlers::passkey_start_login(&state, &username, &fullname, is_admin, source).await {
            Some(v) => axum::Json(serde_json::json!({"webauthn_required": true, "publicKey": v["publicKey"], "nonce": v["nonce"]})).into_response(),
            None => crate::auth::html_status(StatusCode::INTERNAL_SERVER_ERROR),
        };
    }

    // The redirect target is decided and made header-safe BEFORE the session
    // commit: a non-ASCII/odd path used to fail `HeaderValue` after the commit
    // and return a 500 with no cookie (an orphan session).
    let next = safe_next(uri.query().and_then(|q| serde_urlencoded::from_str::<Vec<(String, String)>>(q).ok()).and_then(|v| v.into_iter().find(|(k, _)| k == "next").map(|(_, v)| v)).as_deref());
    let location = crate::auth::redirect_target(&next);

    let token = match open_session(
        &state,
        &headers,
        &ip,
        SignIn {
            username: &username,
            fullname: &fullname,
            is_admin,
            via_sso: false,
            source: Some(source),
            reset_attempts: &keys,
        },
    )
    .await
    {
        Ok(t) => t,
        Err(r) => return r,
    };
    if source == "ldap" {
        // The group quota pass reads the `user_sources` row written by the
        // session transaction; the session is already committed, so the
        // (possibly slow, never fatal) quota work holds no write lock.
        crate::handlers::apply_group_quota(&state, &username).await;
    }
    (
        StatusCode::FOUND,
        [
            (axum::http::header::LOCATION, location.clone()),
            (axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8".into()),
            (axum::http::header::SET_COOKIE, crate::session_store::set_cookie(&token)),
        ],
        crate::auth::werkzeug_redirect_body(&location),
    )
        .into_response()
}

/// What a successful credential check hands to [`open_session`].
pub struct SignIn<'a> {
    pub username: &'a str,
    pub fullname: &'a str,
    pub is_admin: bool,
    pub via_sso: bool,
    /// When set, the login source is recorded in the same transaction.
    pub source: Option<&'a str>,
    /// Login-attempt counters reset in the same transaction.
    pub reset_attempts: &'a [&'a str],
}

/// `_apply_session(username, fullname, is_admin, via_sso)`: a NEW session
/// (token and registry row), the client's CSRF token kept. Returns the token
/// for the cookie.
pub async fn apply_session(state: &AppState, headers: &HeaderMap, ip: &str, username: &str, fullname: &str, is_admin: bool, via_sso: bool) -> Result<String, Response> {
    let pool = state.db.pool();
    let mut tx = pool.begin().await.map_err(|_| internal_error())?;
    let token = apply_session_tx(&mut tx, headers, ip, username, fullname, is_admin, via_sso).await?;
    tx.commit().await.map_err(|_| internal_error())?;
    Ok(token)
}

/// A sign-in's writes in ONE transaction: attempt counters reset, optional
/// source bookkeeping, then the session itself (old row consumed, registry row,
/// session row). Each commit is an fsync here, so this is where a sign-in wins
/// most of its milliseconds.
pub async fn open_session(state: &AppState, headers: &HeaderMap, ip: &str, sign: SignIn<'_>) -> Result<String, Response> {
    let pool = state.db.pool();
    let mut tx = pool.begin().await.map_err(|_| internal_error())?;
    reset_attempts_tx(&mut tx, sign.reset_attempts).await.map_err(|_| internal_error())?;
    if let Some(source) = sign.source {
        record_source_tx(&mut tx, sign.username, source, sign.fullname, sign.is_admin).await.map_err(|_| internal_error())?;
    }
    let token = apply_session_tx(&mut tx, headers, ip, sign.username, sign.fullname, sign.is_admin, sign.via_sso).await?;
    tx.commit().await.map_err(|_| internal_error())?;
    Ok(token)
}

/// `_apply_session` writes inside the caller's transaction. The old session row
/// is consumed with `DELETE ... RETURNING`: its CSRF token is read and the row is
/// gone in one statement instead of two.
async fn apply_session_tx(
    tx: &mut Transaction<'_, Sqlite>,
    headers: &HeaderMap,
    ip: &str,
    username: &str,
    fullname: &str,
    is_admin: bool,
    via_sso: bool,
) -> Result<String, Response> {
    // `_apply_session`: a NEW session token, the client's CSRF token kept.
    let old = crate::auth::get_session_token(headers).filter(|t| !t.contains('.'));
    let old_row: Option<(String, f64)> = match &old {
        Some(t) => sqlx::query_as("DELETE FROM web_sessions WHERE token_hash=? RETURNING data, expires_at")
            .bind(crate::session_store::token_hash(t))
            .fetch_optional(&mut **tx)
            .await
            .map_err(|_| internal_error())?,
        None => None,
    };
    let csrf = old_row
        .filter(|(_, expires_at)| *expires_at > now_s())
        .and_then(|(data, _)| serde_json::from_str::<Value>(&data).ok())
        .and_then(|d| d.get("csrf").and_then(Value::as_str).map(str::to_string));
    let (Some(token), Some(sid)) = (crate::session_store::new_token(), crate::session_store::new_token()) else {
        return Err(internal_error());
    };
    let csrf = match csrf.or_else(crate::session_store::new_token) {
        Some(c) => c,
        None => return Err(internal_error()),
    };
    let auth_at = now_s() as i64;
    let max_age: i64 = std::env::var("SESSION_MAX_AGE").ok().and_then(|v| v.parse().ok()).unwrap_or(12 * 3600);
    let ua: String = headers.get(axum::http::header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or("").chars().take(400).collect();
    sqlx::query("INSERT INTO user_sessions (sid, username, auth_at, expires_at, revoked, created_at, ip, user_agent) VALUES (?, ?, ?, ?, 0, ?, ?, ?)")
        .bind(&sid).bind(username).bind(auth_at).bind(auth_at + max_age).bind(now_s()).bind(ip).bind(&ua)
        .execute(&mut **tx).await.map_err(|_| internal_error())?;
    let mut data = Map::new();
    data.insert("csrf".into(), serde_json::json!(csrf));
    data.insert("username".into(), serde_json::json!(username));
    data.insert("fullname".into(), serde_json::json!(fullname));
    data.insert("is_admin".into(), serde_json::json!(is_admin));
    data.insert("sso".into(), serde_json::json!(via_sso));
    data.insert("auth_at".into(), serde_json::json!(auth_at));
    data.insert("sid".into(), serde_json::json!(sid));
    crate::session_store::save_tx(tx, &token, &data).await.map_err(|_| internal_error())?;
    Ok(token)
}

/// `LOGIN_MAX_FAILS` / `LOGIN_WINDOW` / `LOGIN_LOCK`.
const LOGIN_MAX_FAILS: i64 = 6;
const LOGIN_WINDOW: f64 = 900.0;
const LOGIN_LOCK: f64 = 900.0;

/// Reset attempt counters inside a caller's transaction (the success path).
async fn reset_attempts_tx(tx: &mut Transaction<'_, Sqlite>, keys: &[&str]) -> Result<(), sqlx::Error> {
    if keys.is_empty() {
        return Ok(());
    }
    let mut q = sqlx::QueryBuilder::<Sqlite>::new("DELETE FROM login_attempts WHERE key IN (");
    {
        let mut sep = q.separated(", ");
        for key in keys {
            sep.push_bind(*key);
        }
        sep.push_unseparated(")");
    }
    q.build().execute(&mut **tx).await.map(|_| ())
}

/// Atomically count one attempt for `key` and return the new failure count.
///
/// One `INSERT ... ON CONFLICT DO UPDATE ... RETURNING` statement: SQLite
/// serialises it, so concurrent requests can no longer read the same count and
/// overwrite each other's increment (audit run-6). The window resets the
/// counter; reaching LOGIN_MAX_FAILS sets the 15-minute lock.
async fn bump_attempt(pool: &SqlitePool, key: &str, t: f64) -> Option<(i64, f64)> {
    let row: Option<(i64, f64)> = sqlx::query_as(
        "INSERT INTO login_attempts (key, fails, first_at, locked_until) VALUES (?1, 1, ?2, 0) \
         ON CONFLICT(key) DO UPDATE SET \
           fails = CASE WHEN ?2 - first_at <= ?3 THEN fails + 1 ELSE 1 END, \
           first_at = CASE WHEN ?2 - first_at <= ?3 THEN first_at ELSE ?2 END, \
           locked_until = CASE WHEN (CASE WHEN ?2 - first_at <= ?3 THEN fails + 1 ELSE 1 END) >= ?4 THEN ?2 + ?5 ELSE 0 END \
         RETURNING fails, CAST(locked_until AS REAL)",
    )
    .bind(key)
    .bind(t)
    .bind(LOGIN_WINDOW)
    .bind(LOGIN_MAX_FAILS)
    .bind(LOGIN_LOCK)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();
    if let Some((fails, locked)) = row {
        if locked > 0.0 {
            let who = key.rsplit('|').next().unwrap_or(key);
            crate::sessions::log_audit(pool, who, "login.verrouillage", &format!("{key} — {fails} échecs, verrouillé {} min", (LOGIN_LOCK / 60.0) as i64)).await;
        }
    }
    row
}

/// `_login_fail(keys)`: count one failure on each key (kept for the password
/// re-check and tests). Concurrent callers are safe now: the increment is atomic.
pub async fn fail_keys(pool: &SqlitePool, keys: &[&str]) {
    let t = now_s();
    for key in keys {
        let _ = bump_attempt(pool, key, t).await;
    }
}

/// Reserve an attempt before verification. Returns false when the atomic
/// counter shows more than LOGIN_MAX_FAILS attempts in the window: the caller
/// must refuse before running the KDF or binding the directory.
pub async fn reserve_attempts(pool: &SqlitePool, keys: &[&str]) -> bool {
    if keys.is_empty() {
        return true;
    }
    let t = now_s();
    let mut allowed = true;
    for key in keys {
        match bump_attempt(pool, key, t).await {
            Some((fails, _)) if fails <= LOGIN_MAX_FAILS => {}
            _ => allowed = false,
        }
    }
    allowed
}

/// `_login_fail(key)` for one counter.
pub async fn fail(pool: &SqlitePool, key: &str) {
    fail_keys(pool, &[key]).await;
}

/// Reset several failure counters in one statement (a successful sign-in).
pub async fn reset_keys(pool: &SqlitePool, keys: &[&str]) {
    if keys.is_empty() {
        return;
    }
    let mut q = sqlx::QueryBuilder::<Sqlite>::new("DELETE FROM login_attempts WHERE key IN (");
    {
        let mut sep = q.separated(", ");
        for key in keys {
            sep.push_bind(*key);
        }
        sep.push_unseparated(")");
    }
    let _ = q.build().execute(pool).await;
}

/// `_login_reset(key)`.
pub async fn reset(pool: &SqlitePool, key: &str) {
    reset_keys(pool, &[key]).await;
}

#[cfg(test)]
mod login_flow_tests {
    use super::*;
    use crate::AppState;
    use axum::http::HeaderValue;
    use sqlx::sqlite::SqlitePoolOptions;
    use std::sync::Arc;

    async fn memory_pool() -> SqlitePool {
        let pool = SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        pool
    }

    async fn temp_state(name: &str) -> (AppState, std::path::PathBuf) {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("portal-login-test-{}-{stamp}-{name}.db", std::process::id()));
        let db = crate::Database::new(&format!("sqlite:{}", path.display())).await.unwrap();
        (AppState { db: Arc::new(db), spend: None }, path)
    }

    fn cookie(token: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(axum::http::header::COOKIE, HeaderValue::from_str(&format!("session={token}")).unwrap());
        h
    }

    /// The dummy KDF of a no-local-row sign-in must overlap the directory wait,
    /// not run before it. The simulated KDF cannot finish until the simulated
    /// directory future has been polled: a serial join would time out here.
    #[tokio::test]
    async fn the_dummy_kdf_runs_concurrently_with_the_directory_wait() {
        let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
        let directory = async move {
            let _ = started_tx.send(());
            "ok"
        };
        let (kdf_ok, value) = kdf_and_directory(move || started_rx.recv_timeout(std::time::Duration::from_secs(2)).is_ok(), directory).await;
        assert!(kdf_ok, "the KDF closure blocked the directory future: the two ran serially");
        assert_eq!(value, "ok");
    }

    /// Timing evidence for the same property: run with
    /// `cargo test --release -- --ignored dummy_kdf_and_directory_cost`.
    #[tokio::test]
    #[ignore = "timing benchmark; run with --release -- --ignored"]
    async fn dummy_kdf_and_directory_cost_the_max_not_the_sum() {
        let kdf = {
            let t0 = std::time::Instant::now();
            tokio::task::spawn_blocking(|| check_password_hash(DUMMY_HASH, "benchmark-password")).await.unwrap();
            t0.elapsed()
        };
        let delay = std::time::Duration::from_millis(400);
        let t0 = std::time::Instant::now();
        let _ = kdf_and_directory(move || check_password_hash(DUMMY_HASH, "benchmark-password"), tokio::time::sleep(delay)).await;
        let combined = t0.elapsed();
        eprintln!("dummy KDF alone: {kdf:?}; directory wait alone: {delay:?}; combined: {combined:?}");
        assert!(combined < kdf + delay, "the KDF must overlap the directory wait, not add to it");
    }

    /// The concurrent burst that used to bypass the 6-attempt lockout: 12
    /// simultaneous reservations, at most 6 allowed, and the counters end locked.
    #[tokio::test]
    async fn reservation_caps_a_concurrent_burst_at_six() {
        let pool = memory_pool().await;
        let k = "203.0.113.10|alice";
        let u = "user:alice";
        let mut tasks = Vec::new();
        for _ in 0..12 {
            let (p, k, u) = (pool.clone(), k.to_string(), u.to_string());
            tasks.push(tokio::spawn(async move {
                let keys: [&str; 2] = [k.as_str(), u.as_str()];
                reserve_attempts(&p, &keys).await
            }));
        }
        let mut allowed = 0;
        for t in tasks {
            if t.await.unwrap() {
                allowed += 1;
            }
        }
        assert_eq!(allowed, 6, "exactly six attempts may pass before the atomic lock");
        assert!(locked(&pool, k).await > 0);
        assert!(locked(&pool, u).await > 0);
        assert!(!reserve_attempts(&pool, &[k, u]).await, "a 13th attempt is refused");
    }

    #[tokio::test]
    async fn a_failed_login_locks_both_counters_together() {
        let pool = memory_pool().await;
        let k = "203.0.113.9|alice";
        let u = "user:alice";
        for _ in 0..5 {
            fail_keys(&pool, &[k, u]).await;
        }
        assert_eq!(locked(&pool, k).await, 0);
        assert_eq!(locked(&pool, u).await, 0);
        let audits: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM audit_log WHERE action='login.verrouillage'").fetch_one(&pool).await.unwrap();
        assert_eq!(audits, 0);
        fail_keys(&pool, &[k, u]).await;
        assert!(locked(&pool, k).await > 0);
        assert!(locked(&pool, u).await > 0, "the per-account counter must lock with the per-IP one");
        let audits: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM audit_log WHERE action='login.verrouillage'").fetch_one(&pool).await.unwrap();
        assert_eq!(audits, 2, "one audit line per locked counter");
        reset_keys(&pool, &[k, u]).await;
        assert_eq!(locked(&pool, k).await, 0);
        assert_eq!(locked(&pool, u).await, 0);
    }

    /// One sign-in writes attempt reset, source and session in one commit; it
    /// keeps the client's CSRF token, revokes/consumes the old row, and the new
    /// session still obeys role refresh, revocation and blocking.
    #[tokio::test]
    async fn a_sign_in_batches_its_writes_and_keeps_the_csrf_token() {
        let (state, path) = temp_state("signin").await;
        let pool = state.db.pool();
        sqlx::query("INSERT INTO local_users (username, password_hash, fullname, is_admin, enabled, created_at) VALUES ('alice', ?, 'Alice', 0, 1, '2026-01-01')")
            .bind(DUMMY_HASH)
            .execute(pool)
            .await
            .unwrap();
        let mut anon = Map::new();
        anon.insert("csrf".into(), serde_json::json!("csrf-keep"));
        let old_token = "anonymous-session-token";
        crate::session_store::save(pool, old_token, &anon).await.unwrap();
        for k in ["203.0.113.9|alice", "user:alice"] {
            sqlx::query("INSERT INTO login_attempts (key, fails, first_at, locked_until) VALUES (?, 2, 1.0, 0.0)").bind(k).execute(pool).await.unwrap();
        }
        let keys = ["203.0.113.9|alice".to_string(), "user:alice".to_string()];
        let key_refs: Vec<&str> = keys.iter().map(String::as_str).collect();
        let token = open_session(
            &state,
            &cookie(old_token),
            "203.0.113.9",
            SignIn { username: "alice", fullname: "Alice", is_admin: false, via_sso: false, source: Some("local"), reset_attempts: &key_refs },
        )
        .await
        .expect("session opened");
        assert_ne!(token, old_token);
        // The old row is consumed, the new one carries the SAME CSRF token.
        assert!(state.db.get_session(old_token).await.unwrap().is_none());
        let data = state.db.get_session(&token).await.unwrap().expect("new session");
        assert_eq!(data["csrf"], "csrf-keep");
        assert_eq!(data["username"], "alice");
        let sid = data["sid"].as_str().expect("sid").to_string();
        let reg: (i64, f64) = sqlx::query_as("SELECT revoked, expires_at FROM user_sessions WHERE sid=?").bind(&sid).fetch_one(pool).await.unwrap();
        assert_eq!(reg.0, 0);
        // Attempt reset and source bookkeeping went with the same transaction.
        let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM login_attempts WHERE key IN ('203.0.113.9|alice','user:alice')").fetch_one(pool).await.unwrap();
        assert_eq!(left, 0);
        let (sources, last): (String, Option<i64>) = sqlx::query_as("SELECT sources, last_is_admin FROM user_sources WHERE username='alice'").fetch_one(pool).await.unwrap();
        assert_eq!(sources, "local");
        assert_eq!(last, Some(0));
        // The new cookie names a valid session.
        let s = crate::auth::require_session(&cookie(&token), &state.db).await.expect("valid session");
        assert_eq!(s.username, "alice");
        assert!(!s.is_admin);
        // Role is re-read on the next request: promoted in DB -> session follows.
        sqlx::query("UPDATE local_users SET is_admin=1 WHERE username='alice'").execute(pool).await.unwrap();
        let s = crate::auth::require_session(&cookie(&token), &state.db).await.expect("still valid");
        assert!(s.is_admin);
        let stored = state.db.get_session(&token).await.unwrap().unwrap();
        assert_eq!(stored["is_admin"], true);
        let audits: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM audit_log WHERE username='alice' AND action='session.role_rafraichi'").fetch_one(pool).await.unwrap();
        assert_eq!(audits, 1);
        // Revoking the registry row closes the session and deletes the row.
        sqlx::query("UPDATE user_sessions SET revoked=1 WHERE sid=?").bind(&sid).execute(pool).await.unwrap();
        assert!(crate::auth::require_session(&cookie(&token), &state.db).await.is_err());
        assert!(state.db.get_session(&token).await.unwrap().is_none());
        // Blocking an account refuses its next request, audits it and drops the session.
        let token2 = open_session(
            &state,
            &HeaderMap::new(),
            "203.0.113.9",
            SignIn { username: "alice", fullname: "Alice", is_admin: true, via_sso: false, source: None, reset_attempts: &[] },
        )
        .await
        .expect("second session");
        sqlx::query("INSERT INTO blocked_users (username, blocked_at) VALUES ('alice', '2026-01-02')").execute(pool).await.unwrap();
        assert!(crate::auth::require_session(&cookie(&token2), &state.db).await.is_err());
        assert!(state.db.get_session(&token2).await.unwrap().is_none());
        let refuses: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM audit_log WHERE username='alice' AND action='session.invalidee'").fetch_one(pool).await.unwrap();
        assert_eq!(refuses, 1);
        let _ = std::fs::remove_file(&path);
    }

    /// An expired/unknown old session never lends its CSRF token to the new one.
    #[tokio::test]
    async fn an_unknown_old_session_gets_a_fresh_csrf_token() {
        let (state, path) = temp_state("fresh-csrf").await;
        let pool = state.db.pool();
        sqlx::query("INSERT INTO local_users (username, password_hash, fullname, is_admin, enabled, created_at) VALUES ('bob', ?, NULL, 0, 1, '2026-01-01')")
            .bind(DUMMY_HASH)
            .execute(pool)
            .await
            .unwrap();
        let token = open_session(
            &state,
            &cookie("a-cookie-that-names-nothing"),
            "203.0.113.9",
            SignIn { username: "bob", fullname: "bob", is_admin: false, via_sso: false, source: Some("local"), reset_attempts: &[] },
        )
        .await
        .expect("session opened");
        let data = state.db.get_session(&token).await.unwrap().unwrap();
        let csrf = data["csrf"].as_str().unwrap().to_string();
        assert_eq!(csrf.len(), 43, "a fresh token_urlsafe(32) replaces the absent one");
        assert_eq!(data["fullname"], "bob");
        let _ = std::fs::remove_file(&path);
    }

    const TEST_PASSWORD: &str = "test-password";

    /// A werkzeug pbkdf2 hash with a known password (cheap in tests).
    fn known_hash(password: &str, salt: &str) -> String {
        let mut out = vec![0u8; 32];
        pbkdf2::pbkdf2::<Hmac<Sha256>>(password.as_bytes(), salt.as_bytes(), 2, &mut out).unwrap();
        format!("pbkdf2:sha256:2${salt}${}", hex::encode(out))
    }

    /// Call the real POST /login handler with an anonymous CSRF session and a
    /// percent-encoded `next` query value. Returns the response, the old
    /// anonymous token.
    async fn post_login(state: &AppState, next_query: Option<&str>) -> (Response, String) {
        let pool = state.db.pool();
        let anon_token = format!("anon-{}", crate::session_store::new_token().unwrap());
        let csrf = "csrf-test-token";
        let mut anon = Map::new();
        anon.insert("csrf".into(), serde_json::json!(csrf));
        crate::session_store::save(pool, &anon_token, &anon).await.unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(axum::http::header::COOKIE, HeaderValue::from_str(&format!("session={anon_token}")).unwrap());
        headers.insert(axum::http::header::CONTENT_TYPE, HeaderValue::from_static("application/x-www-form-urlencoded"));
        let body = serde_urlencoded::to_string([("username", "alice"), ("password", TEST_PASSWORD), ("csrf_token", csrf)]).unwrap();
        let mut target = "/login".to_string();
        if let Some(q) = next_query {
            target.push_str("?next=");
            target.push_str(q);
        }
        let resp = login(state.clone(), headers, None, target.parse::<axum::http::Uri>().unwrap(), axum::body::Bytes::from(body)).await;
        (resp, anon_token)
    }

    /// Kody finding 1: a non-ASCII `next` target made `POST /login` return 500
    /// *after* `open_session` committed (browser got no cookie, orphan session).
    /// The target must be percent-encoded before the response, control
    /// characters and open redirects must fall back to `/`, and the response
    /// must be a valid 302 whose cookie names the one session it created.
    #[tokio::test]
    async fn post_login_encodes_next_and_never_500s_after_opening_a_session() {
        let (state, path) = temp_state("next-encoding").await;
        let pool = state.db.pool();
        sqlx::query("INSERT INTO local_users (username, password_hash, fullname, is_admin, enabled, created_at) VALUES ('alice', ?, 'Alice', 0, 1, '2026-01-01')")
            .bind(known_hash(TEST_PASSWORD, "salt-next"))
            .execute(pool)
            .await
            .unwrap();
        let cases = [
            ("%2Fimage%2Ffile%2Fa%20b%2F%C3%A9", "/image/file/a%20b/%C3%A9"),
            ("%2Fimage%2Ffile%2F%C3%A9%3Fq%3D1%26x%3D2", "/image/file/%C3%A9?q=1&x=2"),
            ("%2Fplayground", "/playground"),
            ("%2F%2Fevil.example%2Fx", "/"),
            ("https%3A%2F%2Fevil.example%2Fx", "/"),
            ("%2F%5Cevil.example", "/"),
            ("%2Fimage%2F%0Afile", "/"),
            ("%2Fimage%2F%00file", "/"),
            ("%2Fimage%2F%0Dfile", "/"),
            ("%2Fimage%2F%7Ffile", "/"),
        ];
        for (i, (query, expected)) in cases.iter().enumerate() {
            let (resp, anon_token) = post_login(&state, Some(query)).await;
            assert_eq!(resp.status(), axum::http::StatusCode::FOUND, "case {i} ({query}) must not 500");
            let location = resp
                .headers()
                .get(axum::http::header::LOCATION)
                .expect("Location")
                .to_str()
                .expect("Location must be visible ASCII");
            assert_eq!(location, *expected, "case {i} ({query})");
            let set_cookie = resp.headers().get(axum::http::header::SET_COOKIE).expect("Set-Cookie").to_str().unwrap();
            let token = set_cookie.strip_prefix("session=").and_then(|s| s.split(';').next()).expect("session token").to_string();
            assert!(state.db.get_session(&anon_token).await.unwrap().is_none(), "old anonymous row consumed (case {i})");
            assert!(state.db.get_session(&token).await.unwrap().is_some(), "the cookie names the committed session (case {i})");
            // The failure mode this pins: a 500 after the commit left an orphan
            // session row. Here exactly one live session exists, named by the
            // cookie, with its one registry row; no leak.
            assert_eq!(sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM web_sessions").fetch_one(pool).await.unwrap(), 1, "one live session, no leak (case {i})");
            assert_eq!(sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM user_sessions WHERE username='alice'").fetch_one(pool).await.unwrap(), 1, "one registry row (case {i})");
            crate::session_store::delete(pool, &token).await.unwrap();
            sqlx::query("DELETE FROM user_sessions WHERE username='alice'").execute(pool).await.unwrap();
        }
        assert_eq!(sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM web_sessions").fetch_one(pool).await.unwrap(), 0, "no session rows left behind");
        let _ = std::fs::remove_file(&path);
    }
}
