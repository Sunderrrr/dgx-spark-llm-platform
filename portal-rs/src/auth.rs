//! Session guard, parity with dgx-portal/auth.py `login_required`.
//!
//! A session holds only if, at THIS request:
//!   - it carries a username (no name = not signed in, never a default user);
//!   - it is younger than SESSION_MAX_AGE since `auth_at` (no `auth_at` =
//!     expired, not eternal);
//!   - its `sid`, when it has one, is in the registry, not revoked, not past
//!     its expiry (a session without sid predates the registry: age only);
//!   - the account is still valid: not blocked, not a disabled local account.
//! The role is re-read too: a local account's role is the portal's (own flag
//! or group); a directory account keeps the role recorded at its last login,
//! the owner is always an admin, and missing data never demotes anyone.
//!
//! A session that no longer holds is dropped (its row deleted), and an
//! account found blocked or disabled leaves a `session.invalidee` audit line,
//! as in Flask. Not ported: the Set-Cookie that deletes the cookie itself.
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use crate::db::{AccountFacts, Database};
use crate::clock::now_s;

/// A signed-in user, with the role re-read at this request.
#[derive(Debug, Clone)]
pub struct SessionData {
    pub username: String,
    pub fullname: Option<String>,
    pub is_admin: bool,
    pub csrf: Option<String>,
    /// The session's registry identifier (its own sessions list marks it as current).
    pub sid: Option<String>,
}

#[derive(Debug)]
pub enum AuthError {
    /// Not signed in, expired, revoked or invalid account: 401.
    Unauthorized,
    /// The portal database could not be read: 503, never a forced logout.
    Unavailable,
}

impl IntoResponse for AuthError {
    fn into_response(self) -> Response {
        match self {
            AuthError::Unauthorized => html_status(StatusCode::UNAUTHORIZED),
            AuthError::Unavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"ok": false, "error": "Base du portail illisible."})),
            )
                .into_response(),
        }
    }
}

/// A bare error status typed like Flask's `abort()` pages (text/html): the
/// clients read only the status, the type keeps both backends alike.
pub fn html_status(status: StatusCode) -> Response {
    (status, [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")], werkzeug_body(status)).into_response()
}

/// `abort(400, description='CSRF token manquant ou invalide.')` (auth.csrf_protect).
pub fn csrf_refused() -> Response {
    let body = "<!doctype html>\n<html lang=en>\n<title>400 Bad Request</title>\n<h1>Bad Request</h1>\n<p>CSRF token manquant ou invalide.</p>\n";
    (StatusCode::BAD_REQUEST, [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")], body).into_response()
}

/// Werkzeug's default error page for the statuses the portal aborts with.
pub fn werkzeug_body(status: StatusCode) -> String {
    let (title, text) = match status.as_u16() {
        400 => ("Bad Request", "The browser (or proxy) sent a request that this server could not understand."),
        401 => (
            "Unauthorized",
            "The server could not verify that you are authorized to access the URL requested. You either supplied the wrong credentials (e.g. a bad password), or your browser doesn&#39;t understand how to supply the credentials required.",
        ),
        403 => (
            "Forbidden",
            "You don&#39;t have the permission to access the requested resource. It is either read-protected or not readable by the server.",
        ),
        404 => (
            "Not Found",
            "The requested URL was not found on the server. If you entered the URL manually please check your spelling and try again.",
        ),
        405 => ("Method Not Allowed", "The method is not allowed for the requested URL."),
        500 => (
            "Internal Server Error",
            "The server encountered an internal error and was unable to complete your request. Either the server is overloaded or there is an error in the application.",
        ),
        _ => return String::new(),
    };
    format!("<!doctype html>\n<html lang=en>\n<title>{} {title}</title>\n<h1>{title}</h1>\n<p>{text}</p>\n", status.as_u16())
}

/// werkzeug's `redirect(location)` body.
pub fn werkzeug_redirect_body(location: &str) -> String {
    let escaped = location.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&#34;").replace('\'', "&#39;");
    format!("<!doctype html>\n<html lang=en>\n<title>Redirecting...</title>\n<h1>Redirecting...</h1>\n<p>You should be redirected automatically to the target URL: <a href=\"{escaped}\">{escaped}</a>. If not, click the link.\n")
}

/// `login_required` on a page path: signed out → 302 to the login page with
/// `next`, as werkzeug's `redirect(url_for('login', next=request.path))` writes it.
pub fn login_redirect(path: &str) -> Response {
    // request.path is the DECODED path; werkzeug re-encodes it, a space as '+'.
    let raw = path.as_bytes();
    let mut decoded = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if raw[i] == b'%' && i + 2 < raw.len() {
            if let (Some(h), Some(l)) = (hex(raw[i + 1]), hex(raw[i + 2])) {
                decoded.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        decoded.push(raw[i]);
        i += 1;
    }
    let mut next = String::new();
    for b in decoded {
        if b == b' ' {
            next.push('+');
        } else if b.is_ascii_alphanumeric() || b"-._~!$'()*,/:;?@".contains(&b) {
            next.push(b as char);
        } else {
            next.push_str(&format!("%{b:02X}"));
        }
    }
    let target = format!("/login?next={next}");
    let escaped = target.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&#34;").replace('\'', "&#39;");
    let body = format!(
        "<!doctype html>\n<html lang=en>\n<title>Redirecting...</title>\n<h1>Redirecting...</h1>\n<p>You should be redirected automatically to the target URL: <a href=\"{escaped}\">{escaped}</a>. If not, click the link.\n"
    );
    (StatusCode::FOUND, [(axum::http::header::LOCATION, target), (axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8".to_string())], body).into_response()
}

/// A redirect target made safe for a `Location` header and an HTML link:
/// visible ASCII only. Bytes outside the URL-safe set (non-ASCII UTF-8, spaces,
/// quotes, angle brackets, backslash…) are percent-encoded; well-formed `%XX`
/// escapes are kept as written. `safe_next` has already refused control
/// characters and non-local targets. `login_redirect` fills a `next=` query
/// value (space as `+`); here the target URL itself is built (space as `%20`).
pub fn redirect_target(target: &str) -> String {
    let bytes = target.as_bytes();
    let mut out = String::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        let hex = |c: u8| c.is_ascii_hexdigit();
        let allowed = b.is_ascii_alphanumeric()
            || b"-._~:/?#[]@!$&'()*+,;=".contains(&b)
            || (b == b'%' && i + 2 < bytes.len() && hex(bytes[i + 1]) && hex(bytes[i + 2]));
        if allowed {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
        i += 1;
    }
    out
}

/// Absolute session lifetime in seconds (SESSION_MAX_AGE, default 12 h).
fn max_age() -> f64 {
    std::env::var("SESSION_MAX_AGE")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(12.0 * 3600.0)
}

/// The `session` cookie's value.
pub fn get_session_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all("cookie")
        .iter()
        .filter_map(|h| h.to_str().ok())
        .flat_map(|c| c.split(';'))
        .find_map(|c| c.trim().strip_prefix("session=").map(str::to_string))
        .filter(|v| !v.is_empty())
}

/// Too old since `auth_at` (missing = expired)? Pure.
pub fn too_old(auth_at: Option<f64>, now: f64, max_age: f64) -> bool {
    now - auth_at.unwrap_or(0.0) > max_age
}

/// Registry verdict for a session with a sid. Pure.
pub fn registry_holds(row: Option<(bool, f64)>, now: f64) -> bool {
    matches!(row, Some((false, expires_at)) if expires_at >= now)
}

/// auth.account_state: Some(role) when the account holds (None role = no
/// opinion, keep the session's), None when the session must be dropped. Pure.
pub fn account_state(facts: &AccountFacts) -> Option<Option<bool>> {
    if facts.blocked {
        return None;
    }
    if let Some(local) = facts.local {
        return if local.enabled { Some(Some(local.is_admin)) } else { None };
    }
    if facts.is_owner {
        return Some(Some(true));
    }
    Some(facts.last_is_admin)
}

/// The CSRF check every POST/PUT/PATCH/DELETE passes BEFORE login_required
/// (app.before_request `_csrf_protect`): the token from the `csrf_token` form
/// field or the `X-CSRFToken` header must equal the session's, compared in
/// constant time. No session, no token: refused (400) as in Flask.
pub async fn csrf_ok(headers: &HeaderMap, form_token: Option<&str>, db: &Database) -> Result<bool, AuthError> {
    let Some(token) = get_session_token(headers) else { return Ok(false) };
    let data = db.get_session(&token).await.map_err(|_| AuthError::Unavailable)?;
    Ok(csrf_matches(data.as_ref(), form_token, headers))
}

/// The CSRF verdict for a session row already loaded by the caller: the token
/// from the `csrf_token` form field or the `X-CSRFToken` header must equal the
/// session's, in constant time. A session without a token never matches.
pub fn csrf_matches(data: Option<&Value>, form_token: Option<&str>, headers: &HeaderMap) -> bool {
    let sent = form_token
        .filter(|t| !t.is_empty())
        .or_else(|| headers.get("x-csrftoken").and_then(|v| v.to_str().ok()))
        .unwrap_or_default();
    let expected = data.and_then(|d| d.get("csrf")).and_then(Value::as_str).unwrap_or_default();
    !expected.is_empty() && constant_time_eq(expected.as_bytes(), sent.as_bytes())
}

/// hmac.compare_digest on bytes: no early exit on the first difference.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// `session.clear()` on a session that no longer holds: its row goes, so the
/// token is dead everywhere. (Flask also deletes the cookie; here the browser
/// keeps a token that names nothing, and the next `/api/csrf` starts afresh.)
async fn drop_session(db: &Database, token: &str) {
    let _ = crate::session_store::delete(db.pool(), token).await;
}

/// Require a valid session (login_required).
pub async fn require_session(headers: &HeaderMap, db: &Database) -> Result<SessionData, AuthError> {
    let token = get_session_token(headers).ok_or(AuthError::Unauthorized)?;
    let data: Value = db
        .get_session(&token)
        .await
        .map_err(|_| AuthError::Unavailable)?
        .ok_or(AuthError::Unauthorized)?;
    require_session_loaded(db, &token, data).await
}

/// The rest of `require_session` from a session row the caller already loaded
/// (the login POST reuses the row it verified the CSRF token against), so the
/// `web_sessions` read is not paid twice.
pub(crate) async fn require_session_loaded(db: &Database, token: &str, data: Value) -> Result<SessionData, AuthError> {
    let username = data
        .get("username")
        .and_then(Value::as_str)
        .filter(|u| !u.is_empty())
        .ok_or(AuthError::Unauthorized)?
        .to_string();
    let t = now_s();
    if too_old(data.get("auth_at").and_then(Value::as_f64), t, max_age()) {
        drop_session(db, &token).await;
        return Err(AuthError::Unauthorized);
    }
    let sid = data.get("sid").and_then(Value::as_str).filter(|s| !s.is_empty());
    // Registry row and account facts in ONE statement: every guarded request
    // pays this query, so the round-trips are what costs.
    let (registry, facts) = db.get_session_guard(sid.unwrap_or(""), &username).await.map_err(|_| AuthError::Unavailable)?;
    if sid.is_some() && !registry_holds(registry, t) {
        drop_session(db, &token).await;
        return Err(AuthError::Unauthorized);
    }
    let Some(role) = account_state(&facts) else {
        // One audit line per invalidated session, as `_revalidate_session` writes.
        let reason = if facts.blocked { "blocked" } else { "disabled" };
        crate::sessions::log_audit(db.pool(), &username, "session.invalidee", &format!("compte {reason} — session fermée")).await;
        drop_session(db, &token).await;
        return Err(AuthError::Unauthorized);
    };
    let session_admin = data.get("is_admin").is_some_and(crate::keys::truthy);
    // `_revalidate_session`: a role that changed is rewritten in the session
    // (the ONE authority on is_admin) and audited.
    if let Some(r) = role.filter(|r| *r != session_admin) {
        let py = |b: bool| if b { "True" } else { "False" };
        crate::sessions::log_audit(db.pool(), &username, "session.role_rafraichi", &format!("is_admin {} -> {}", py(session_admin), py(r))).await;
        if let Some(mut map) = data.as_object().cloned() {
            map.insert("is_admin".into(), Value::Bool(r));
            let _ = crate::session_store::save(db.pool(), &token, &map).await;
        }
    }

    Ok(SessionData {
        username,
        fullname: data.get("fullname").and_then(Value::as_str).map(str::to_string),
        is_admin: role.unwrap_or(session_admin),
        csrf: data.get("csrf").and_then(Value::as_str).map(str::to_string),
        sid: data.get("sid").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_redirect_reencodes_the_decoded_path() {
        let r = login_redirect("/image/file/a%20b/%C3%A9");
        assert_eq!(r.headers()[axum::http::header::LOCATION], "/login?next=/image/file/a+b/%C3%A9");
        assert_eq!(r.status(), StatusCode::FOUND);
    }

    #[test]
    fn redirect_targets_are_visible_ascii_and_keep_url_syntax() {
        assert_eq!(redirect_target("/image/file/a%20b/%C3%A9"), "/image/file/a%20b/%C3%A9");
        assert_eq!(redirect_target("/image/file/a b/é"), "/image/file/a%20b/%C3%A9");
        assert!(redirect_target("/image/file/é").is_ascii());
        assert_eq!(redirect_target("/playground?x=1&y=2#frag"), "/playground?x=1&y=2#frag");
        assert_eq!(redirect_target("/a\"b<c>d'e"), "/a%22b%3Cc%3Ed'e");
        assert_eq!(redirect_target("/100%/x"), "/100%25/x");
        assert_eq!(redirect_target("/a%2"), "/a%252");
    }
    use crate::db::LocalAccount;

    #[test]
    fn age_is_counted_from_auth_at_and_missing_means_expired() {
        assert!(!too_old(Some(1000.0), 1000.0 + 3600.0, 43200.0));
        assert!(too_old(Some(1000.0), 1000.0 + 43201.0, 43200.0));
        assert!(too_old(None, 1_800_000_000.0, 43200.0));
    }

    #[test]
    fn registry_refuses_missing_revoked_or_expired() {
        assert!(registry_holds(Some((false, 200.0)), 100.0));
        assert!(!registry_holds(None, 100.0));
        assert!(!registry_holds(Some((true, 200.0)), 100.0));
        assert!(!registry_holds(Some((false, 50.0)), 100.0));
    }

    #[test]
    fn blocked_wins_over_everything() {
        let f = AccountFacts { blocked: true, is_owner: true, ..Default::default() };
        assert_eq!(account_state(&f), None);
    }

    #[test]
    fn a_disabled_local_account_is_dropped_and_an_enabled_one_has_the_portal_role() {
        let off = AccountFacts { local: Some(LocalAccount { enabled: false, is_admin: true }), ..Default::default() };
        assert_eq!(account_state(&off), None);
        let on = AccountFacts { local: Some(LocalAccount { enabled: true, is_admin: false }), ..Default::default() };
        assert_eq!(account_state(&on), Some(Some(false)));
    }

    #[test]
    fn the_owner_is_always_admin() {
        let f = AccountFacts { is_owner: true, last_is_admin: Some(false), ..Default::default() };
        assert_eq!(account_state(&f), Some(Some(true)));
    }

    #[test]
    fn missing_data_never_demotes_a_directory_account() {
        assert_eq!(account_state(&AccountFacts::default()), Some(None));
        let f = AccountFacts { last_is_admin: Some(true), ..Default::default() };
        assert_eq!(account_state(&f), Some(Some(true)));
    }

    #[test]
    fn csrf_comparison_is_exact() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
        assert!(!constant_time_eq(b"", b"x"));
    }

    #[test]
    fn a_csrf_token_is_accepted_from_the_form_or_the_header_only_when_it_matches() {
        let data = json!({"csrf": "tok-1"});
        let mut h = HeaderMap::new();
        assert!(!csrf_matches(None, Some("tok-1"), &h), "no session, no match");
        assert!(!csrf_matches(Some(&data), Some("wrong"), &h));
        assert!(!csrf_matches(Some(&json!({})), Some("tok-1"), &h), "a session without a token never matches");
        assert!(csrf_matches(Some(&data), Some("tok-1"), &h));
        h.insert("x-csrftoken", axum::http::HeaderValue::from_static("tok-1"));
        assert!(csrf_matches(Some(&data), None, &h));
        assert!(csrf_matches(Some(&data), Some(""), &h), "an empty form field falls back to the header");
        h.insert("x-csrftoken", axum::http::HeaderValue::from_static("other"));
        assert!(!csrf_matches(Some(&data), None, &h));
    }

    #[test]
    fn client_ip_prefers_a_valid_cloudflare_header_then_the_last_forwarded_hop() {
        use axum::http::HeaderValue;
        let mut h = HeaderMap::new();
        h.insert("cf-connecting-ip", HeaderValue::from_static("203.0.113.9"));
        assert_eq!(client_ip(&h, None), "203.0.113.9");
        let mut h = HeaderMap::new();
        h.insert("cf-connecting-ip", HeaderValue::from_static("not-an-ip"));
        h.insert("x-forwarded-for", HeaderValue::from_static("fake, 198.51.100.7"));
        assert_eq!(client_ip(&h, None), "198.51.100.7");
        let h = HeaderMap::new();
        assert_eq!(client_ip(&h, None), "unknown");
    }
}

/// `_client_ip`: the visitor's real address. A Cloudflare header counts only
/// when it is a valid IP; of X-Forwarded-For only the LAST hop is trusted (the
/// first is client-controlled). Falls back on the connection's own address.
pub fn client_ip(headers: &HeaderMap, remote: Option<std::net::IpAddr>) -> String {
    let valid = |v: &str| v.parse::<std::net::IpAddr>().ok().map(|ip| ip.to_string());
    if let Some(ip) = headers.get("cf-connecting-ip").and_then(|v| v.to_str().ok()).map(str::trim).and_then(valid) {
        return ip;
    }
    let last_hop = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').last())
        .map(str::trim)
        .unwrap_or_default();
    if let Some(ip) = valid(last_hop) {
        return ip;
    }
    remote.map(|ip| ip.to_string()).unwrap_or_else(|| "unknown".to_string())
}
