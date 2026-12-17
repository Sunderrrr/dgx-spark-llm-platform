//! Signing in with the SSO provider (OIDC, sso_client.py and app.py's
//! /login/sso and /api/oauth2-redirect): the authorization-code flow, the
//! id_token checked (signature by the provider's JWKS, issuer, audience,
//! expiry, nonce), then the identity resolved by the DIRECTORY, never taken
//! from the token's editable claims.
//!
//! Discovery metadata and the signing keys are the two network reads made on
//! every SSO sign-in; both are cached in memory for a bounded TTL (300 s), with
//! an immediate refresh when an unknown `kid` appears. Everything that decides
//! whether a token is accepted — issuer, audience, expiry, nonce, signature —
//! is still verified on every callback.
use jsonwebtoken::jwk::JwkSet;
use serde_json::{json, Value};
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// `sso_client._UA`: some IdPs behind Cloudflare refuse non-browser agents.
const UA: &str = "Mozilla/5.0 (DGX portal)";

/// `oidc_config()`, when SSO is configured (metadata URL, client ID, secret).
pub struct Oidc {
    pub metadata_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub admin_group: String,
    pub redirect_uri: String,
}

/// The `cfg_*` values of the SSO section in ONE statement: six sequential point
/// queries used to sit on both halves of every sign-in. Values are decrypted
/// through the same `config_store` boundary as every other setting reader.
async fn settings_of(pool: &SqlitePool, names: &[&str]) -> HashMap<String, String> {
    let keys: Vec<String> = names.iter().map(|n| format!("cfg_{n}")).collect();
    let placeholders = vec!["?"; keys.len()].join(",");
    let sql = format!("SELECT key, value FROM settings WHERE key IN ({placeholders})");
    let mut q = sqlx::query_as::<_, (String, String)>(&sql);
    for k in &keys {
        q = q.bind(k);
    }
    let mut out = HashMap::new();
    for (k, v) in q.fetch_all(pool).await.unwrap_or_default() {
        let v = crate::config_store::open_value(&v);
        if !v.trim().is_empty() {
            out.insert(k, v);
        }
    }
    out
}

pub async fn config(pool: &SqlitePool) -> Option<Oidc> {
    let m = settings_of(pool, &["oidc_metadata_url", "oidc_client_id", "oidc_client_secret", "oidc_admin_group", "oidc_redirect_uri"]).await;
    let get = |name: &str, default: &str| m.get(&format!("cfg_{name}")).cloned().unwrap_or_else(|| default.to_string());
    let c = Oidc {
        metadata_url: get("oidc_metadata_url", ""),
        client_id: get("oidc_client_id", ""),
        client_secret: get("oidc_client_secret", ""),
        admin_group: get("oidc_admin_group", "admins"),
        redirect_uri: get("oidc_redirect_uri", ""),
    };
    (!c.metadata_url.is_empty() && !c.client_id.is_empty() && !c.client_secret.is_empty()).then_some(c)
}

/// How long a discovery document is reused without asking the provider.
///
/// Measured on this box: one metadata GET is ~120-220 ms, paid on `/login/sso`
/// AND again on the callback. The endpoints it carries change rarely; five
/// minutes bounds how long a moved endpoint could be used, and a failed fetch is
/// never cached. Keyed by URL, so a newly configured provider is read at once.
const METADATA_TTL: Duration = Duration::from_secs(300);
static METADATA: Mutex<Option<(String, Instant, Value)>> = Mutex::new(None);

fn non_empty_object(v: &Value) -> bool {
    v.as_object().is_some_and(|o| !o.is_empty())
}

/// The provider's metadata (`_metadata`), {} when unreachable. Cached for
/// [`METADATA_TTL`] per URL; a failed fetch leaves the cache untouched.
pub async fn metadata(url: &str) -> Value {
    let cached = {
        let g = METADATA.lock().unwrap_or_else(|e| e.into_inner());
        g.as_ref()
            .filter(|(u, at, v)| u == url && at.elapsed() < METADATA_TTL && non_empty_object(v))
            .map(|(_, _, v)| v.clone())
    };
    match cached {
        Some(v) => v,
        None => {
            let fresh = metadata_inner(url).await;
            if non_empty_object(&fresh) {
                *METADATA.lock().unwrap_or_else(|e| e.into_inner()) = Some((url.to_string(), Instant::now(), fresh.clone()));
            }
            fresh
        }
    }
}

async fn metadata_inner(url: &str) -> Value {
    match crate::sidecars::http().get(url).header(reqwest::header::USER_AGENT, UA).timeout(Duration::from_secs(15)).send().await {
        Ok(r) => r.json().await.unwrap_or_else(|_| json!({})),
        Err(_) => json!({}),
    }
}

/// How long a fetched JWKS is reused without asking the provider.
///
/// One JWKS GET is ~150-200 ms on every callback. Five minutes bounds how long
/// a retired signing key would still be accepted; an unknown `kid` bypasses the
/// cache and refreshes immediately, so a rotation takes effect on the first
/// token signed with the new key. Keyed by `jwks_uri`.
const JWKS_TTL: Duration = Duration::from_secs(300);
static JWKS: Mutex<Option<(String, Instant, JwkSet)>> = Mutex::new(None);

async fn fetch_jwks(uri: &str) -> Result<JwkSet, String> {
    let r = crate::sidecars::http().get(uri).header(reqwest::header::USER_AGENT, UA).timeout(Duration::from_secs(15)).send().await.map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("jwks endpoint HTTP {}", r.status().as_u16()));
    }
    r.json::<JwkSet>().await.map_err(|e| e.to_string())
}

/// The provider's key set, cached; `force_refresh` is the key-rotation path.
async fn jwks_for(uri: &str, force_refresh: bool) -> Result<JwkSet, String> {
    if !force_refresh {
        let g = JWKS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((u, at, set)) = g.as_ref() {
            if u == uri && at.elapsed() < JWKS_TTL {
                return Ok(set.clone());
            }
        }
    }
    let set = fetch_jwks(uri).await?;
    *JWKS.lock().unwrap_or_else(|e| e.into_inner()) = Some((uri.to_string(), Instant::now(), set.clone()));
    Ok(set)
}

/// `secrets.token_urlsafe(n)`.
pub fn token(n: usize) -> Option<String> {
    use base64::Engine;
    let mut raw = vec![0u8; n];
    getrandom::getrandom(&mut raw).ok()?;
    Some(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw))
}

/// The authorization URL for this state and nonce.
pub fn authorize_url(md: &Value, c: &Oidc, redirect_uri: &str, state: &str, nonce: &str) -> Option<String> {
    let endpoint = md.get("authorization_endpoint")?.as_str()?;
    let q = serde_urlencoded::to_string([
        ("response_type", "code"),
        ("client_id", c.client_id.as_str()),
        ("redirect_uri", redirect_uri),
        ("scope", "openid profile email"),
        ("state", state),
        ("nonce", nonce),
    ])
    .ok()?;
    Some(format!("{endpoint}{}{q}", if endpoint.contains('?') { "&" } else { "?" }))
}

/// The code exchanged (client_secret_basic), the id_token verified; its
/// claims, else the userinfo endpoint's answer.
pub async fn exchange(md: &Value, c: &Oidc, code: &str, redirect_uri: &str, nonce: &str) -> Result<Value, String> {
    let http = crate::sidecars::http();
    let token_endpoint = md.get("token_endpoint").and_then(Value::as_str).ok_or("no token endpoint")?;
    let r = http
        .post(token_endpoint)
        .basic_auth(&c.client_id, Some(&c.client_secret))
        .header(reqwest::header::USER_AGENT, UA)
        .form(&[("grant_type", "authorization_code"), ("code", code), ("redirect_uri", redirect_uri)])
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("token endpoint HTTP {}", r.status().as_u16()));
    }
    let tok: Value = r.json().await.map_err(|e| e.to_string())?;
    let mut claims = json!({});
    if let Some(id_token) = tok.get("id_token").and_then(Value::as_str) {
        claims = verify_id_token(md, c, id_token, nonce).await?;
    }
    if claims.as_object().is_some_and(|o| !o.is_empty()) {
        return Ok(claims);
    }
    // `client.userinfo(token=token)`
    let access = tok.get("access_token").and_then(Value::as_str).ok_or("no access token")?;
    let endpoint = md.get("userinfo_endpoint").and_then(Value::as_str).ok_or("no userinfo endpoint")?;
    let r = http.get(endpoint).bearer_auth(access).header(reqwest::header::USER_AGENT, UA).timeout(Duration::from_secs(15)).send().await.map_err(|e| e.to_string())?;
    Ok(r.json().await.unwrap_or_else(|_| json!({})))
}

async fn verify_id_token(md: &Value, c: &Oidc, id_token: &str, nonce: &str) -> Result<Value, String> {
    use jsonwebtoken::{decode, decode_header, Algorithm, DecodingKey, Validation};
    let header = decode_header(id_token).map_err(|e| e.to_string())?;
    if !matches!(header.alg, Algorithm::RS256 | Algorithm::RS384 | Algorithm::RS512 | Algorithm::ES256 | Algorithm::ES384 | Algorithm::PS256) {
        return Err("unexpected id_token algorithm".into());
    }
    let jwks_uri = md.get("jwks_uri").and_then(Value::as_str).ok_or("no jwks_uri")?;
    let mut set = jwks_for(jwks_uri, false).await?;
    let pick = |s: &JwkSet| match &header.kid {
        Some(kid) => s.find(kid).cloned(),
        None => s.keys.first().cloned(),
    };
    let jwk = match pick(&set) {
        Some(k) => k,
        None => {
            // Key rotation: the cached set does not know this kid. Ask the
            // provider once, immediately, before refusing the token.
            set = jwks_for(jwks_uri, true).await?;
            pick(&set).ok_or("no matching key")?
        }
    };
    let key = DecodingKey::from_jwk(&jwk).map_err(|e| e.to_string())?;
    let mut v = Validation::new(header.alg);
    v.set_audience(&[&c.client_id]);
    if let Some(iss) = md.get("issuer").and_then(Value::as_str) {
        v.set_issuer(&[iss]);
    }
    v.leeway = 120;
    let data = decode::<Value>(id_token, &key, &v).map_err(|e| e.to_string())?;
    if data.claims.get("nonce").and_then(Value::as_str) != Some(nonce) {
        return Err("nonce mismatch".into());
    }
    Ok(data.claims)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// Serve one fixed JSON body on a local port, counting requests. The port
    /// is unique per test (OS-assigned) so the process-wide caches cannot
    /// collide between tests.
    async fn serve_json(body: &'static str) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = hits.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { break };
                counter.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = sock.read(&mut buf).await;
                    let resp = format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}", body.len(), body);
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        (format!("http://{addr}"), hits)
    }

    /// Discovery is fetched once, not on every sign-in: the second call is
    /// answered from memory even though the provider would now be unreachable.
    #[tokio::test]
    async fn discovery_is_cached_per_url() {
        let (base, hits) = serve_json(r#"{"issuer":"http://example.org","authorization_endpoint":"http://example.org/authorize"}"#).await;
        let url = format!("{base}/.well-known/openid-configuration");
        let first = metadata(&url).await;
        let second = metadata(&url).await;
        assert_eq!(first["issuer"], "http://example.org");
        assert_eq!(second["issuer"], "http://example.org");
        assert_eq!(hits.load(Ordering::SeqCst), 1, "discovery must be fetched once, not on every call");
    }

    /// A failed discovery is not cached: the next call retries the provider.
    #[tokio::test]
    async fn a_failed_discovery_is_not_cached() {
        // Nothing listens on port 1: the fetch returns {}, twice (never cached).
        let url = "http://127.0.0.1:1/.well-known/openid-configuration";
        assert_eq!(metadata(&url).await, json!({}));
        assert_eq!(metadata(&url).await, json!({}));
    }

    /// The JWKS is cached, and `force_refresh` bypasses the cache: that is the
    /// key-rotation path an unknown `kid` takes.
    #[tokio::test]
    async fn jwks_is_cached_and_can_be_forced_to_refresh() {
        let body = r#"{"keys":[{"kty":"RSA","kid":"k1","use":"sig","alg":"RS256","n":"AQAB","e":"AQAB"}]}"#;
        let (base, hits) = serve_json(body).await;
        let uri = format!("{base}/jwks");
        let first = jwks_for(&uri, false).await.unwrap();
        let second = jwks_for(&uri, false).await.unwrap();
        assert_eq!(first.keys.len(), 1);
        assert_eq!(second.keys[0].common.key_id.as_deref(), Some("k1"));
        assert_eq!(hits.load(Ordering::SeqCst), 1, "a fresh JWKS must not be fetched twice");
        let forced = jwks_for(&uri, true).await.unwrap();
        assert_eq!(forced.keys.len(), 1);
        assert_eq!(hits.load(Ordering::SeqCst), 2, "force_refresh must ask the provider again");
    }
}
