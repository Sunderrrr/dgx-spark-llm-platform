//! Signing in with the SSO provider (OIDC, sso_client.py and app.py's
//! /login/sso and /api/oauth2-redirect): the authorization-code flow, the
//! id_token checked (signature by the provider's JWKS, issuer, audience,
//! expiry, nonce), then the identity resolved by the DIRECTORY, never taken
//! from the token's editable claims.
//!
//! Discovery metadata and the signing keys are the two network reads made on
//! every SSO sign-in; both are cached in memory for a bounded TTL (300 s). An
//! unknown `kid`, or a signature that fails against a cached key (rotation under
//! the same `kid`, kid-less token), forces a refresh once before refusing.
//! Everything that decides whether a token is accepted — issuer, audience,
//! expiry, nonce, signature — is still verified on every callback.
use jsonwebtoken::jwk::{Jwk, JwkSet};
use serde_json::{json, Value};
use sqlx::{QueryBuilder, Sqlite, SqlitePool};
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
    let mut q = QueryBuilder::<Sqlite>::new("SELECT key, value FROM settings WHERE key IN (");
    let mut sep = q.separated(", ");
    for k in &keys {
        sep.push_bind(k);
    }
    sep.push_unseparated(")");
    let mut out = HashMap::new();
    for (k, v) in q.build_query_as::<(String, String)>().fetch_all(pool).await.unwrap_or_default() {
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
/// minutes bounds how long a moved endpoint could be used, and a failed fetch
/// (non-2xx, invalid JSON, incomplete document) is never cached. Keyed by URL,
/// so a newly configured provider is read at once.
const METADATA_TTL: Duration = Duration::from_secs(300);
static METADATA: Mutex<Option<(String, Instant, Value)>> = Mutex::new(None);

/// Only a complete 2xx discovery document is worth caching: a maintenance page
/// or a 200 JSON error body must not poison the cache for [`METADATA_TTL`].
fn cacheable_metadata(v: &Value) -> bool {
    ["authorization_endpoint", "token_endpoint", "jwks_uri"]
        .iter()
        .all(|k| v.get(*k).and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty()))
}

/// The provider's metadata (`_metadata`), {} when unreachable or not a complete
/// discovery document. Cached for [`METADATA_TTL`] per URL; a failed fetch
/// leaves the cache untouched.
pub async fn metadata(url: &str) -> Value {
    let cached = {
        let g = METADATA.lock().unwrap_or_else(|e| e.into_inner());
        g.as_ref()
            .filter(|(u, at, v)| u == url && at.elapsed() < METADATA_TTL && cacheable_metadata(v))
            .map(|(_, _, v)| v.clone())
    };
    match cached {
        Some(v) => v,
        None => {
            let fresh = metadata_inner(url).await;
            if cacheable_metadata(&fresh) {
                *METADATA.lock().unwrap_or_else(|e| e.into_inner()) = Some((url.to_string(), Instant::now(), fresh.clone()));
                fresh
            } else {
                json!({})
            }
        }
    }
}

async fn metadata_inner(url: &str) -> Value {
    match crate::sidecars::http().get(url).header(reqwest::header::USER_AGENT, UA).timeout(Duration::from_secs(15)).send().await {
        // Like `fetch_jwks`: a 4xx/5xx error body is not metadata.
        Ok(r) if r.status().is_success() => r.json().await.unwrap_or_else(|_| json!({})),
        Ok(_) => json!({}),
        Err(_) => json!({}),
    }
}

/// How long a fetched JWKS is reused without asking the provider.
///
/// One JWKS GET is ~150-200 ms on every callback. Five minutes bounds how long
/// a retired signing key would still be accepted; an unknown `kid` or a
/// signature that fails against a cached key bypasses the cache and refreshes
/// immediately, so a rotation takes effect on the first token signed with the
/// new key. Keyed by `jwks_uri`.
const JWKS_TTL: Duration = Duration::from_secs(300);
static JWKS: Mutex<Option<(String, Instant, JwkSet)>> = Mutex::new(None);

async fn fetch_jwks(uri: &str) -> Result<JwkSet, String> {
    let r = crate::sidecars::http().get(uri).header(reqwest::header::USER_AGENT, UA).timeout(Duration::from_secs(15)).send().await.map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("jwks endpoint HTTP {}", r.status().as_u16()));
    }
    r.json::<JwkSet>().await.map_err(|e| e.to_string())
}

/// The provider's key set and whether it came from the cache (false when this
/// call fetched it); `force_refresh` is the key-rotation path.
async fn jwks_for(uri: &str, force_refresh: bool) -> Result<(JwkSet, bool), String> {
    if !force_refresh {
        let g = JWKS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((u, at, set)) = g.as_ref() {
            if u == uri && at.elapsed() < JWKS_TTL {
                return Ok((set.clone(), true));
            }
        }
    }
    let set = fetch_jwks(uri).await?;
    *JWKS.lock().unwrap_or_else(|e| e.into_inner()) = Some((uri.to_string(), Instant::now(), set.clone()));
    Ok((set, false))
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
    use jsonwebtoken::errors::ErrorKind;
    use jsonwebtoken::{decode, decode_header, Algorithm, DecodingKey, Validation};
    let header = decode_header(id_token).map_err(|e| e.to_string())?;
    if !matches!(header.alg, Algorithm::RS256 | Algorithm::RS384 | Algorithm::RS512 | Algorithm::ES256 | Algorithm::ES384 | Algorithm::PS256) {
        return Err("unexpected id_token algorithm".into());
    }
    let jwks_uri = md.get("jwks_uri").and_then(Value::as_str).ok_or("no jwks_uri")?;
    let pick = |s: &JwkSet| match &header.kid {
        Some(kid) => s.find(kid).cloned(),
        None => s.keys.first().cloned(),
    };
    let (cached_set, cached) = jwks_for(jwks_uri, false).await?;
    let mut from_cache = cached;
    let jwk = match pick(&cached_set) {
        Some(k) => k,
        None => {
            // Key rotation: the cached set does not know this kid. Ask the
            // provider once, immediately, before refusing the token.
            let (fresh, fresh_was_cached) = jwks_for(jwks_uri, true).await?;
            from_cache = fresh_was_cached;
            pick(&fresh).ok_or("no matching key")?
        }
    };
    let mut v = Validation::new(header.alg);
    v.set_audience(&[&c.client_id]);
    // An OIDC provider MUST publish an issuer; validating only "if present"
    // accepted a metadata document without one (run-6).
    let issuer = md.get("issuer").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).ok_or("metadata has no issuer")?;
    v.set_issuer(&[issuer]);
    v.leeway = 120;
    let decode_with = |jwk: &Jwk| -> Result<Value, jsonwebtoken::errors::Error> {
        let key = DecodingKey::from_jwk(jwk)?;
        decode::<Value>(id_token, &key, &v).map(|data| data.claims)
    };
    let claims = match decode_with(&jwk) {
        Ok(claims) => claims,
        Err(e) if matches!(e.kind(), ErrorKind::InvalidSignature) && from_cache => {
            // A cached signing key can be stale: the provider may rotate the
            // key under the same `kid`, or a kid-less token may now use another
            // key. Refresh once and retry; a second failure is returned
            // (fail-closed), never retried in a loop.
            let (fresh, _) = jwks_for(jwks_uri, true).await?;
            let retry_jwk = pick(&fresh).ok_or("no matching key")?;
            decode_with(&retry_jwk).map_err(|e| e.to_string())?
        }
        Err(e) => return Err(e.to_string()),
    };
    if claims.get("nonce").and_then(Value::as_str) != Some(nonce) {
        return Err("nonce mismatch".into());
    }
    Ok(claims)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// The metadata and JWKS caches are one-slot process-wide caches keyed by
    /// URL. Tests use unique URLs, but a single slot means two cache tests
    /// running at once would evict each other's entry; serialize them.
    static CACHE_TESTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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

    /// Mutable `(status, body)` JSON responder on a unique port, so a test can
    /// change the provider's answer between two calls.
    async fn serve_switching(status: u16, body: &str) -> (String, Arc<AtomicUsize>, Arc<std::sync::Mutex<(u16, String)>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let state = Arc::new(std::sync::Mutex::new((status, body.to_string())));
        let (counter, current) = (hits.clone(), state.clone());
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { break };
                counter.fetch_add(1, Ordering::SeqCst);
                let (code, payload) = {
                    let g = current.lock().unwrap_or_else(|e| e.into_inner());
                    (g.0, g.1.clone())
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = sock.read(&mut buf).await;
                    let resp = format!(
                        "HTTP/1.1 {code} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                        payload.len(),
                        payload
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        (format!("http://{addr}"), hits, state)
    }

    fn discovery_body(base: &str) -> String {
        json!({
            "issuer": "http://example.org",
            "authorization_endpoint": format!("{base}/authorize"),
            "token_endpoint": format!("{base}/token"),
            "jwks_uri": format!("{base}/jwks"),
        })
        .to_string()
    }

    /// Discovery is fetched once, not on every sign-in: the second call is
    /// answered from memory even though the provider would now be unreachable.
    #[tokio::test]
    async fn discovery_is_cached_per_url() {
        let _guard = CACHE_TESTS.lock().await;
        let (base, hits) = serve_json(r#"{"issuer":"http://example.org","authorization_endpoint":"http://example.org/authorize","token_endpoint":"http://example.org/token","jwks_uri":"http://example.org/jwks"}"#).await;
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
        let _guard = CACHE_TESTS.lock().await;
        // Nothing listens on port 1: the fetch returns {}, twice (never cached).
        let url = "http://127.0.0.1:1/.well-known/openid-configuration";
        assert_eq!(metadata(&url).await, json!({}));
        assert_eq!(metadata(&url).await, json!({}));
    }

    /// A 5xx discovery answer is not metadata and is not cached: the next call
    /// asks the provider again, and a 200 document is then fetched and cached.
    #[tokio::test]
    async fn a_non_2xx_discovery_is_not_cached() {
        let _guard = CACHE_TESTS.lock().await;
        let (base, hits, state) = serve_switching(500, r#"{"error":"maintenance"}"#).await;
        let url = format!("{base}/.well-known/openid-configuration");
        assert_eq!(metadata(&url).await, json!({}), "a 500 JSON error body must not be treated as metadata");
        *state.lock().unwrap() = (200, discovery_body(&base));
        let ok = metadata(&url).await;
        assert_eq!(ok["issuer"], "http://example.org");
        assert_eq!(hits.load(Ordering::SeqCst), 2, "the failed discovery must be fetched again");
        assert_eq!(metadata(&url).await["issuer"], "http://example.org");
        assert_eq!(hits.load(Ordering::SeqCst), 2, "the successful discovery is cached");
    }

    /// A 200 body that is not a complete discovery document (an error payload, a
    /// proxy page) is not cached either.
    #[tokio::test]
    async fn an_incomplete_200_discovery_is_not_cached() {
        let _guard = CACHE_TESTS.lock().await;
        let (base, hits, state) = serve_switching(200, r#"{"error":"temporarily unavailable"}"#).await;
        let url = format!("{base}/.well-known/openid-configuration");
        assert_eq!(metadata(&url).await, json!({}));
        assert_eq!(metadata(&url).await, json!({}));
        assert_eq!(hits.load(Ordering::SeqCst), 2, "an incomplete 200 document must not be cached");
        *state.lock().unwrap() = (200, discovery_body(&base));
        assert_eq!(metadata(&url).await["issuer"], "http://example.org");
        assert_eq!(hits.load(Ordering::SeqCst), 3);
    }

    /// The JWKS is cached, and `force_refresh` bypasses the cache: that is the
    /// key-rotation path an unknown `kid` takes.
    #[tokio::test]
    async fn jwks_is_cached_and_can_be_forced_to_refresh() {
        let _guard = CACHE_TESTS.lock().await;
        let body = r#"{"keys":[{"kty":"RSA","kid":"k1","use":"sig","alg":"RS256","n":"AQAB","e":"AQAB"}]}"#;
        let (base, hits) = serve_json(body).await;
        let uri = format!("{base}/jwks");
        let (first, first_cached) = jwks_for(&uri, false).await.unwrap();
        let (second, second_cached) = jwks_for(&uri, false).await.unwrap();
        assert!(!first_cached);
        assert!(second_cached);
        assert_eq!(first.keys.len(), 1);
        assert_eq!(second.keys[0].common.key_id.as_deref(), Some("k1"));
        assert_eq!(hits.load(Ordering::SeqCst), 1, "a fresh JWKS must not be fetched twice");
        let (forced, forced_cached) = jwks_for(&uri, true).await.unwrap();
        assert!(!forced_cached);
        assert_eq!(forced.keys.len(), 1);
        assert_eq!(hits.load(Ordering::SeqCst), 2, "force_refresh must ask the provider again");
    }

    /// A test ES256 signing key and its JWKS member. Keys are generated at
    /// runtime (nothing private is checked into the tree).
    struct TestKey {
        signing_der: Vec<u8>,
        jwk: Value,
        kid: Option<String>,
        alg: jsonwebtoken::Algorithm,
    }

    /// A runtime random source for test RSA keys: `rsa` 0.10 takes
    /// `rand_core` 0.10's `TryCryptoRng`, backed here by `getrandom`.
    struct SysRng;

    impl rsa::rand_core::TryRng for SysRng {
        type Error = getrandom::Error;

        fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
            let mut b = [0u8; 4];
            getrandom::getrandom(&mut b)?;
            Ok(u32::from_ne_bytes(b))
        }

        fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
            let mut b = [0u8; 8];
            getrandom::getrandom(&mut b)?;
            Ok(u64::from_ne_bytes(b))
        }

        fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Self::Error> {
            getrandom::getrandom(dst)
        }
    }

    impl rsa::rand_core::TryCryptoRng for SysRng {}

    /// A throwaway RSA key generated at runtime, with its public JWK member.
    fn new_rsa_key(kid: Option<&str>, alg: jsonwebtoken::Algorithm) -> TestKey {
        use base64::Engine;
        use rsa::traits::PublicKeyParts;
        let mut rng = SysRng;
        let key = rsa::PrivateKey::new(&mut rng, 2048).expect("generate test RSA key");
        let public = key.to_public_key();
        let b64 = |b: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b);
        let alg_name = match alg {
            jsonwebtoken::Algorithm::PS256 => "PS256",
            _ => "RS256",
        };
        let mut jwk = json!({
            "kty": "RSA", "use": "sig", "alg": alg_name,
            "n": b64(&public.n_bytes()), "e": b64(&public.e_bytes()),
        });
        if let Some(k) = kid {
            jwk["kid"] = json!(k);
        }
        let der = rsa::pkcs1::EncodeRsaPrivateKey::to_pkcs1_der(&key).expect("encode test RSA key");
        TestKey { signing_der: der.as_bytes().to_vec(), jwk, kid: kid.map(str::to_string), alg }
    }

    fn new_es256_key(kid: Option<&str>) -> TestKey {
        use base64::Engine;
        use p256::ecdsa::SigningKey;
        use p256::pkcs8::EncodePrivateKey;
        let mut seed = [0u8; 32];
        getrandom::getrandom(&mut seed).unwrap();
        let signing = SigningKey::from_slice(&seed).unwrap();
        let point = signing.verifying_key().to_encoded_point(false);
        let raw = point.as_bytes();
        assert_eq!(raw.len(), 65);
        let b64 = |b: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b);
        let der = signing.to_pkcs8_der().unwrap();
        let mut jwk = json!({
            "kty": "EC", "crv": "P-256", "use": "sig", "alg": "ES256",
            "x": b64(&raw[1..33]), "y": b64(&raw[33..65]),
        });
        if let Some(k) = kid {
            jwk["kid"] = json!(k);
        }
        TestKey { signing_der: der.as_bytes().to_vec(), jwk, kid: kid.map(str::to_string), alg: jsonwebtoken::Algorithm::ES256 }
    }

    fn jwks_body(keys: &[&TestKey]) -> String {
        json!({"keys": keys.iter().map(|k| k.jwk.clone()).collect::<Vec<_>>()}).to_string()
    }

    fn id_token_alg(key: &TestKey, alg: jsonwebtoken::Algorithm, nonce: &str, exp: i64) -> String {
        use jsonwebtoken::Algorithm;
        let now = crate::clock::now_s() as i64;
        let claims = json!({
            "iss": "http://example.org", "sub": "alice", "aud": "client",
            "exp": exp, "iat": now, "nonce": nonce,
        });
        let mut header = jsonwebtoken::Header::new(alg);
        header.kid = key.kid.clone();
        let signing = match alg {
            Algorithm::ES256 | Algorithm::ES384 => jsonwebtoken::EncodingKey::from_ec_der(&key.signing_der),
            Algorithm::RS256 | Algorithm::RS384 | Algorithm::RS512 | Algorithm::PS256 | Algorithm::PS384 | Algorithm::PS512 => {
                jsonwebtoken::EncodingKey::from_rsa_der(&key.signing_der)
            }
            _ => panic!("unsupported test algorithm {alg:?}"),
        };
        jsonwebtoken::encode(&header, &claims, &signing).unwrap()
    }

    fn id_token_with_exp(key: &TestKey, nonce: &str, exp: i64) -> String {
        id_token_alg(key, key.alg, nonce, exp)
    }

    fn id_token(key: &TestKey, nonce: &str) -> String {
        id_token_with_exp(key, nonce, (crate::clock::now_s() as i64) + 300)
    }

    fn test_oidc() -> Oidc {
        Oidc {
            metadata_url: "http://example.org/.well-known/openid-configuration".into(),
            client_id: "client".into(),
            client_secret: "secret".into(),
            admin_group: "admins".into(),
            redirect_uri: "http://example.org/api/oauth2-redirect".into(),
        }
    }

    /// A key rotated under the SAME `kid`: the cached set still finds the old
    /// key, so only the signature failure reveals it. The verifier must refresh
    /// the JWKS once and retry, then fail closed without looping.
    #[tokio::test]
    async fn a_cached_key_signature_failure_refreshes_the_jwks_once() {
        let _guard = CACHE_TESTS.lock().await;
        let old = new_es256_key(Some("k1"));
        let new = new_es256_key(Some("k1"));
        let (base, hits, state) = serve_switching(200, &jwks_body(&[&old])).await;
        let md = json!({"issuer": "http://example.org", "jwks_uri": format!("{base}/jwks")});
        let c = test_oidc();
        let first = verify_id_token(&md, &c, &id_token(&old, "n1"), "n1").await.expect("old key verifies");
        assert_eq!(first["sub"], "alice");
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        *state.lock().unwrap() = (200, jwks_body(&[&new]));
        let second = verify_id_token(&md, &c, &id_token(&new, "n2"), "n2").await.expect("rotated key under the same kid verifies");
        assert_eq!(second["nonce"], "n2");
        assert_eq!(hits.load(Ordering::SeqCst), 2, "exactly one forced refresh after the signature failure");

        verify_id_token(&md, &c, &id_token(&new, "n3"), "n3").await.unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 2, "the refreshed set is cached for the next token");

        let rogue = new_es256_key(Some("k1"));
        assert!(verify_id_token(&md, &c, &id_token(&rogue, "n4"), "n4").await.is_err());
        assert_eq!(hits.load(Ordering::SeqCst), 3, "one refresh attempt, then refusal: no refresh loop");
    }

    /// A kid-less token selects `keys.first()`; after a rotation the cached
    /// first key fails the signature and the same one-shot refresh applies.
    #[tokio::test]
    async fn a_kidless_token_refreshes_a_rotated_first_key() {
        let _guard = CACHE_TESTS.lock().await;
        let old = new_es256_key(None);
        let new = new_es256_key(None);
        let (base, hits, state) = serve_switching(200, &jwks_body(&[&old])).await;
        let md = json!({"issuer": "http://example.org", "jwks_uri": format!("{base}/jwks")});
        let c = test_oidc();
        verify_id_token(&md, &c, &id_token(&old, "n1"), "n1").await.expect("old kid-less key verifies");
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        *state.lock().unwrap() = (200, jwks_body(&[&new]));
        let claims = verify_id_token(&md, &c, &id_token(&new, "n2"), "n2").await.expect("kid-less rotated key verifies");
        assert_eq!(claims["nonce"], "n2");
        assert_eq!(hits.load(Ordering::SeqCst), 2);
    }

    /// Only a signature failure refreshes the keys: an expired token signed by
    /// a cached key is refused without asking the provider again.
    #[tokio::test]
    async fn an_expired_token_does_not_refresh_the_jwks() {
        let _guard = CACHE_TESTS.lock().await;
        let key = new_es256_key(Some("k1"));
        let (base, hits, _state) = serve_switching(200, &jwks_body(&[&key])).await;
        let md = json!({"issuer": "http://example.org", "jwks_uri": format!("{base}/jwks")});
        let c = test_oidc();
        verify_id_token(&md, &c, &id_token(&key, "n1"), "n1").await.unwrap();
        let expired = id_token_with_exp(&key, "n1", (crate::clock::now_s() as i64) - 3600);
        assert!(verify_id_token(&md, &c, &expired, "n1").await.is_err());
        assert_eq!(hits.load(Ordering::SeqCst), 1, "a non-signature failure must not refresh the JWKS");
    }

    /// jsonwebtoken 12 verifies RSA id_tokens through rsa 0.10, from a JWKS
    /// key: the accepted RS* and PS256 entries verify, while PS384 and HS256
    /// stay outside the allowlist and are refused before any JWKS fetch.
    #[tokio::test]
    async fn rsa_tokens_verify_with_rs_and_ps_and_the_allowlist_stays_exact() {
        use jsonwebtoken::Algorithm;
        let _guard = CACHE_TESTS.lock().await;
        let key = new_rsa_key(Some("rsa1"), Algorithm::RS256);
        let (base, hits, _state) = serve_switching(200, &jwks_body(&[&key])).await;
        let md = json!({"issuer": "http://example.org", "jwks_uri": format!("{base}/jwks")});
        let c = test_oidc();
        for alg in [Algorithm::RS256, Algorithm::RS384, Algorithm::RS512, Algorithm::PS256] {
            let token = id_token_alg(&key, alg, "n-rsa", (crate::clock::now_s() as i64) + 300);
            let claims = verify_id_token(&md, &c, &token, "n-rsa").await.unwrap_or_else(|e| panic!("{alg:?}: {e}"));
            assert_eq!(claims["sub"], "alice");
        }
        assert_eq!(hits.load(Ordering::SeqCst), 1, "one JWKS fetch serves every RSA token");

        let ps384 = id_token_alg(&key, Algorithm::PS384, "n-ps384", (crate::clock::now_s() as i64) + 300);
        let err = verify_id_token(&md, &c, &ps384, "n-ps384").await.unwrap_err();
        assert!(err.contains("unexpected id_token algorithm"), "PS384 is outside the allowlist, got {err}");
        let claims = json!({
            "iss": "http://example.org", "sub": "alice", "aud": "client",
            "exp": (crate::clock::now_s() as i64) + 300, "nonce": "n-hs",
        });
        let hs256 = jsonwebtoken::encode(
            &jsonwebtoken::Header::new(Algorithm::HS256),
            &claims,
            &jsonwebtoken::EncodingKey::from_secret(b"not-a-jwks-signing-key").unwrap(),
        )
        .unwrap();
        let err = verify_id_token(&md, &c, &hs256, "n-hs").await.unwrap_err();
        assert!(err.contains("unexpected id_token algorithm"), "HS256 is outside the allowlist, got {err}");
        assert_eq!(hits.load(Ordering::SeqCst), 1, "refused algorithms never fetch the JWKS");
    }
}
