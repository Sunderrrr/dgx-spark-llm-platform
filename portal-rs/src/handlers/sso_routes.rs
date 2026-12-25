//! `/login/sso` and `/api/oauth2-redirect` (app.py): the SSO sign-in. The
//! state, nonce and return path live in the server session between the two;
//! every failure goes back to the login page.
use super::*;

fn to(location: &str) -> Response {
    // A non-ASCII target (e.g. an accented `next` path) would make the
    // `Location` header invalid; encode it once, for every SSO redirect.
    let location = auth::redirect_target(location);
    (
        StatusCode::FOUND,
        [(axum::http::header::LOCATION, location.clone()), (axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8".to_string())],
        auth::werkzeug_redirect_body(&location),
    )
        .into_response()
}

/// `url_for('oauth_callback', _external=True)` behind ProxyFix.
///
/// The PUBLIC base (`DGX_WEB`) wins over the request's headers. Building it from
/// `X-Forwarded-Host`/`Host` let any caller choose the redirect_uri sent to the
/// provider: if that URI is registered there, the authorization code lands on the
/// attacker's host (audit 2026-11-23, run 2). The header is only a fallback for an
/// install that has not configured its public address yet.
fn callback_url(headers: &HeaderMap) -> String {
    callback_url_for(std::env::var("DGX_WEB").ok().as_deref(), headers)
}

/// The rule, alone so a test can pin it: a configured public base always wins.
fn callback_url_for(public_base: Option<&str>, headers: &HeaderMap) -> String {
    if let Some(base) = public_base.filter(|v| !v.trim().is_empty()) {
        return format!("{}/api/oauth2-redirect", base.trim().trim_end_matches('/'));
    }
    let h = |n: &str| headers.get(n).and_then(|v| v.to_str().ok()).map(|v| v.split(',').next().unwrap_or("").trim().to_string()).filter(|v| !v.is_empty());
    let scheme = h("x-forwarded-proto").unwrap_or_else(|| "http".into());
    let host = h("x-forwarded-host").or_else(|| h("host")).unwrap_or_else(|| "localhost".into());
    format!("{scheme}://{host}/api/oauth2-redirect")
}

/// The visitor's session data and token (a new anonymous session when none).
async fn session_data(state: &AppState, headers: &HeaderMap) -> (Option<String>, serde_json::Map<String, Value>) {
    let token = auth::get_session_token(headers).filter(|t| !t.contains('.'));
    let data = match &token {
        Some(t) => state.db.get_session(t).await.ok().flatten().and_then(|v| v.as_object().cloned()).unwrap_or_default(),
        None => Default::default(),
    };
    (token.filter(|_| !data.is_empty()), data)
}

/// GET /login/sso - to the provider, with a fresh state and nonce.
pub async fn login_sso(State(state): State<AppState>, headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    let pool = state.db.pool();
    let Some(c) = crate::sso::config(pool).await else { return to("/login") };
    let md = crate::sso::metadata(&c.metadata_url).await;
    let redirect_uri = if c.redirect_uri.is_empty() { callback_url(&headers) } else { c.redirect_uri.clone() };
    let (Some(oauth_state), Some(nonce)) = (crate::sso::token(22), crate::sso::token(15)) else { return auth::html_status(StatusCode::INTERNAL_SERVER_ERROR) };
    let Some(url) = crate::sso::authorize_url(&md, &c, &redirect_uri, &oauth_state, &nonce) else {
        eprintln!("SSO: OIDC metadata unreachable ({})", c.metadata_url);
        return auth::html_status(StatusCode::INTERNAL_SERVER_ERROR);
    };
    let (token, mut data) = session_data(&state, &headers).await;
    data.insert("sso_next".into(), json!(crate::login::safe_next(q.get("next").map(String::as_str))));
    data.insert("sso_state".into(), json!(oauth_state));
    data.insert("sso_nonce".into(), json!(nonce));
    data.insert("sso_redirect_uri".into(), json!(redirect_uri));
    let new_token = token.is_none();
    let Some(token) = token.or_else(crate::session_store::new_token) else { return auth::html_status(StatusCode::INTERNAL_SERVER_ERROR) };
    if crate::session_store::save(pool, &token, &data).await.is_err() {
        return auth::html_status(StatusCode::INTERNAL_SERVER_ERROR);
    }
    let mut r = to(&url);
    if new_token {
        if let Ok(v) = axum::http::HeaderValue::from_str(&crate::session_store::set_cookie(&token)) {
            r.headers_mut().insert(axum::http::header::SET_COOKIE, v);
        }
    }
    r
}

/// GET /api/oauth2-redirect - the provider's answer: the identity is the
/// directory's (by `sub`, else by a verified e-mail), never the token's own.
pub async fn oauth_callback(State(state): State<AppState>, connect: Option<axum::extract::ConnectInfo<std::net::SocketAddr>>, headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    let pool = state.db.pool();
    let Some(c) = crate::sso::config(pool).await else { return to("/login") };
    let (token, mut data) = session_data(&state, &headers).await;
    // Single use: the state, nonce and return URI leave the session now.
    let expected = data.remove("sso_state");
    let nonce = data.remove("sso_nonce").and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
    let redirect_uri = data.remove("sso_redirect_uri").and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
    if let Some(t) = &token {
        let _ = crate::session_store::save(pool, t, &data).await;
    }
    let given = q.get("state").filter(|s| !s.is_empty());
    let code = q.get("code").filter(|s| !s.is_empty());
    let (Some(given), Some(code)) = (given, code) else { return to("/login") };
    if expected.as_ref().and_then(Value::as_str) != Some(given.as_str()) {
        return to("/login");
    }
    let md = crate::sso::metadata(&c.metadata_url).await;
    let Ok(userinfo) = crate::sso::exchange(&md, &c, code, &redirect_uri, &nonce).await else { return to("/login") };
    let text = |k: &str| userinfo.get(k).filter(|v| keys::truthy(v)).and_then(Value::as_str).map(|s| crate::memory::py_strip(s).to_string()).unwrap_or_default();
    let sub = text("sub");
    let mut email = text("email").to_lowercase();
    // Email fallback requires an EXPLICIT email_verified=true: an absent claim
    // is not a verified address (run-6). The `sub` match still works when the
    // address is rejected.
    let email_verified = userinfo.get("email_verified").and_then(Value::as_bool).unwrap_or(false);
    if !email_verified && !email.is_empty() {
        let short: String = sub.chars().take(64).collect();
        crate::sessions::log_audit(pool, "sso", "sso.email_non_verifie", &format!("repli sur l'adresse refusé pour sub={short} (email_verified absent ou faux)")).await;
        email.clear();
    }
    let Some((username, mut is_admin, fullname, ldap_groups)) = crate::ldap::resolve_sso_identity(pool, &sub, &email).await else { return to("/login") };
    let username = username.to_lowercase();
    if !crate::login::valid_username(&username) {
        return to("/login");
    }
    let fullname = if fullname.is_empty() { Some(text("name")).filter(|n| !n.is_empty()).unwrap_or_else(|| username.clone()) } else { fullname };
    let groups: Option<Vec<String>> = userinfo.get("groups").and_then(Value::as_array).map(|a| a.iter().map(|g| g.as_str().map(str::to_string).unwrap_or_else(|| g.to_string())).collect());
    if let Some(gs) = &groups {
        is_admin = is_admin || gs.iter().any(|g| *g == c.admin_group || crate::ldap::is_admin_group(g, &c.admin_group));
    }
    // The three gates below read three rows that used to be three round-trips.
    // One statement, same order of refusals, same audit lines.
    let (managed, passkey, blocked): (Option<i64>, Option<i64>, Option<i64>) = sqlx::query_as(
        "SELECT (SELECT 1 FROM local_users WHERE username=?), \
                (SELECT enabled FROM user_security WHERE username=?), \
                (SELECT 1 FROM blocked_users WHERE username=?)",
    )
    .bind(&username)
    .bind(&username)
    .bind(&username)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .unwrap_or((None, None, None));
    // A name the portal manages locally is NOT entered through the directory, by
    // either door: the password form already refuses it, and this callback used to
    // open the same account and inherit its local role (red-team of the 2026-11-23
    // fix). Same rule, same place: the local row is authoritative.
    if managed.is_some() {
        crate::sessions::log_audit(pool, &username, "login.refuse", "nom géré localement : connexion SSO refusée").await;
        return to("/login?refused=managed");
    }
    // The password door refuses to mint a session while a WebAuthn second factor
    // is enabled and answers `webauthn_required` instead (login.rs). This callback
    // used to walk past it: a directory account with a passkey got a full session
    // from the SSO door with the password alone, i.e. the factor the user enabled
    // was optional. Same gate, same place: refuse and let the password door ask
    // for the key. Directory accounts only — a locally managed name never reaches
    // this line.
    if passkey.unwrap_or(0) != 0 {
        crate::sessions::log_audit(pool, &username, "login.refuse", "second facteur exigé : connexion SSO refusée").await;
        return to("/login?refused=passkey");
    }
    if blocked.is_some() {
        crate::sessions::log_audit(pool, &username, "login.refuse", "compte bloqué par un administrateur").await;
        return to("/login?refused=blocked");
    }
    // `sso_next` is not removed from the stored session here: `apply_session`
    // consumes the row on success, and a new `/login/sso` overwrites the field.
    // A second save here cost a commit on every callback for a row about to go.
    let nxt = data.remove("sso_next").and_then(|v| v.as_str().map(str::to_string));
    // The return path is validated and made header-safe before the session
    // commit, as in the password login (`to` encodes idempotently).
    let next = auth::redirect_target(&crate::login::safe_next(nxt.as_deref()));
    // `_import_directory_groups`: the directory's memberOf and the token's own claim.
    super::admin_groups::import_groups(pool, &username, "ldap", &ldap_groups).await;
    if let Some(gs) = &groups {
        super::admin_groups::import_groups(pool, &username, "sso", gs).await;
    }
    is_admin = is_admin || super::admin_groups::rights_from_groups(&state, &username).await.0;
    let ip = auth::client_ip(&headers, connect.map(|c| c.0.ip()));
    let session_token = match crate::login::open_session(
        &state,
        &headers,
        &ip,
        crate::login::SignIn {
            username: &username,
            fullname: &fullname,
            is_admin,
            via_sso: true,
            source: Some("sso"),
            reset_attempts: &[],
        },
    )
    .await
    {
        Ok(t) => t,
        Err(r) => return r,
    };
    // The group quota pass reads the `user_sources` row written by the session
    // transaction; the session is committed first, so the (never fatal) quota
    // work holds no write lock.
    super::admin_groups::apply_group_quota(&state, &username).await;
    let mut r = to(&next);
    if let Ok(v) = axum::http::HeaderValue::from_str(&crate::session_store::set_cookie(&session_token)) {
        r.headers_mut().insert(axum::http::header::SET_COOKIE, v);
    }
    r
}

#[cfg(test)]
mod callback_url_tests {
    use super::{callback_url_for, to};
    use axum::http::{HeaderMap, HeaderValue};

    fn headers(host: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-host", HeaderValue::from_str(host).unwrap());
        h.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        h
    }

    #[test]
    fn a_configured_public_base_wins() {
        // Audit 2026-11-23, run 2: the caller must not choose the redirect_uri.
        let h = headers("attacker.example");
        assert_eq!(
            callback_url_for(Some("https://dgx.example"), &h),
            "https://dgx.example/api/oauth2-redirect"
        );
        assert_eq!(
            callback_url_for(Some("https://dgx.example/"), &h),
            "https://dgx.example/api/oauth2-redirect"
        );
    }

    #[test]
    fn without_a_base_the_headers_are_still_a_fallback() {
        let h = headers("localhost:5000");
        assert_eq!(
            callback_url_for(None, &h),
            "https://localhost:5000/api/oauth2-redirect"
        );
        assert_eq!(
            callback_url_for(Some("   "), &h),
            "https://localhost:5000/api/oauth2-redirect"
        );
    }

    /// A non-ASCII `next` target would make the `Location` header invalid;
    /// every SSO redirect goes through the same encoder.
    #[test]
    fn redirects_percent_encode_non_ascii_targets() {
        let r = to("/image/file/é?x=1&y=2");
        assert_eq!(r.headers()[axum::http::header::LOCATION], "/image/file/%C3%A9?x=1&y=2");
        assert_eq!(r.status().as_u16(), 302);
        assert_eq!(to("/login?refused=managed").headers()[axum::http::header::LOCATION], "/login?refused=managed");
    }
}
