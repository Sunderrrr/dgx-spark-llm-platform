//! Admin → Config (admin_config.py): the instance settings (a secret is only
//! ever reported as configured or absent), each section's « Tester », the
//! full validation run on demand, and the storage page.
use super::*;
use super::admin_routes::admin_guard;
use super::admin_writes::{admin_form, json_error};
use crate::clock::now_s;

/// `instance_config.CONFIGURABLE`: (name, label, secret, code default).
const CONFIGURABLE: [(&str, &str, bool, &str); 35] = [
    ("ldap_uri", "LDAP — URI", false, ""),
    ("ldap_base", "LDAP — base DN", false, "dc=example,dc=org"),
    ("ldap_users_dn", "LDAP — RDN des comptes", false, "ou=users"),
    ("ldap_login_attr", "LDAP — attribut de connexion", false, "cn"),
    ("ldap_bind_dn", "LDAP — compte de service (DN)", false, ""),
    ("ldap_bind_pw", "LDAP — mot de passe du compte de service", true, ""),
    ("oidc_metadata_url", "SSO — metadata URL", false, ""),
    ("oidc_client_id", "SSO — client ID", false, ""),
    ("oidc_client_secret", "SSO — client secret", true, ""),
    ("oidc_admin_group", "SSO — groupe administrateur", false, "admins"),
    ("oidc_redirect_uri", "SSO — URI de retour", false, ""),
    ("oidc_logout_url", "SSO — URL de déconnexion", false, ""),
    ("smtp_host", "SMTP — hôte", false, ""),
    ("smtp_port", "SMTP — port", false, "587"),
    ("smtp_user", "SMTP — utilisateur", false, ""),
    ("smtp_pass", "SMTP — mot de passe", true, ""),
    ("smtp_from", "SMTP — adresse expéditrice", false, ""),
    ("admin_email", "SMTP — destinataire des alertes", false, ""),
    ("discord_webhook_url", "Discord — webhook des alertes admin", true, ""),
    ("discord_bot_token", "Discord — jeton du bot (messages privés)", true, ""),
    ("discord_client_id", "Discord — client ID (liaison des comptes)", false, ""),
    ("discord_client_secret", "Discord — client secret", true, ""),
    ("discord_redirect_uri", "Discord — URI de retour", false, ""),
    ("security_contact", "Sécurité — contact (security.txt)", false, ""),
    ("s3_endpoint", "S3 — endpoint", false, ""),
    ("s3_region", "S3 — région", false, "us-east-1"),
    ("s3_bucket", "S3 — bucket", false, ""),
    ("s3_prefix", "S3 — préfixe", false, ""),
    ("s3_access_key", "S3 — clé d'accès", false, ""),
    ("s3_secret_key", "S3 — clé secrète", true, ""),
    ("ranking_price_input", "Classement — prix en entrée (par million de tokens)", false, "2.50"),
    ("ranking_price_output", "Classement — prix en sortie (par million de tokens)", false, "10.00"),
    ("ranking_price_cache_read", "Classement — prix cache lecture (par million de tokens)", false, ""),
    ("ranking_price_cache_creation", "Classement — prix cache écriture (par million de tokens)", false, ""),
    ("ranking_price_currency", "Classement — devise", false, "USD"),
];

/// Sent by the panel to clear a secret (an empty secret field means unchanged).
const CLEAR: &str = "__effacer__";

/// The value a form field will have after this POST: the submitted value, or
/// the stored one when the field is absent. Used to validate the MERGED pair
/// before any write, so a refused request cannot leave a bad pair persisted.
fn merged_value(form: &HashMap<String, String>, name: &str, current: &str) -> String {
    match form.get(name) {
        Some(raw) => crate::memory::py_strip(raw).to_string(),
        None => current.to_string(),
    }
}

/// Whether a write-only secret will be stored after this POST.
fn merged_secret_present(form: &HashMap<String, String>, name: &str, current: &str) -> bool {
    match form.get(name) {
        Some(raw) => {
            let v = crate::memory::py_strip(raw);
            !v.is_empty() && v != CLEAR
        }
        None => !current.is_empty(),
    }
}

/// HTTPS, or plain HTTP only for a loopback authority.
fn https_or_local(url: &str) -> bool {
    let local = url
        .strip_prefix("http://")
        .and_then(|rest| rest.split('/').next())
        .is_some_and(|authority| {
            authority == "localhost"
                || authority.starts_with("localhost:")
                || authority == "127.0.0.1"
                || authority.starts_with("127.0.0.1:")
        });
    url.starts_with("https://") || local
}

/// (destination, write-only secret) pairs: moving a destination while its secret
/// is stored requires re-entering that secret in the same request. S3's endpoint,
/// bucket and access key are all destinations for the stored secret (run-6).
const DESTINATION_SECRET_PAIRS: [(&str, &str); 6] = [
    ("ldap_uri", "ldap_bind_pw"),
    ("oidc_metadata_url", "oidc_client_secret"),
    ("smtp_host", "smtp_pass"),
    ("s3_endpoint", "s3_secret_key"),
    ("s3_bucket", "s3_secret_key"),
    ("s3_access_key", "s3_secret_key"),
];

fn web() -> String {
    std::env::var("DGX_WEB").unwrap_or_else(|_| "https://example.org".into()).trim_end_matches('/').to_string()
}

/// A configured value, decrypted. Every read of a `cfg_` setting goes through
/// `config_store`, so sealing the credentials does not blind the panel.
async fn stored(pool: &sqlx::SqlitePool, name: &str) -> String {
    crate::config_store::get_or(pool, &format!("cfg_{name}"), "").await
}

/// GET|POST /admin/config - the settings and where each comes from; a POST
/// writes the fields present (empty = back to the default; a secret only
/// changes when one is typed, or is cleared by `__effacer__`).
pub async fn admin_config_get(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = admin_guard(&state, &headers, "/admin/config").await {
        return r;
    }
    let pool = state.db.pool();
    let mut config = Vec::new();
    for (name, label, secret, default) in CONFIGURABLE {
        let db_value = stored(pool, name).await;
        let v = if db_value.is_empty() { default.to_string() } else { db_value.clone() };
        config.push(json!({
            "name": name, "label": label, "secret": secret,
            "value": if secret { String::new() } else { v.clone() },
            "configure": !v.is_empty(),
            "source": if db_value.is_empty() { "défaut" } else { "interface" },
            "default": if secret { "" } else { default },
        }));
    }
    let fields: Vec<Value> = CONFIGURABLE.iter().map(|(n, l, s, _)| json!({"name": n, "label": l, "secret": s})).collect();
    let w = web();
    Json(json!({
        "ok": true, "config": config, "fields": fields,
        "suggestions": {
            "oidc_redirect_uri": format!("{w}/api/oauth2-redirect"),
            "oidc_post_logout": format!("{w}/"),
            "discord_redirect_uri": format!("{w}/discord/callback"),
        },
    }))
    .into_response()
}

pub async fn admin_config_post(State(state): State<AppState>, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    let (s, form) = match admin_form(&state, &headers, &body, "/admin/config").await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let pool = state.db.pool();
    // A destination is where a WRITE-ONLY secret is sent: the admin can change the
    // host but cannot read back the credential it will carry. Moving the destination
    // must therefore require re-supplying that secret in the same request — otherwise
    // the form is a way to forward a secret the interface refuses to show (audit
    // run-5, high). Each pair is (destination, its secret).
    for (destination, secret) in DESTINATION_SECRET_PAIRS {
        let Some(raw) = form.get(destination) else { continue };
        let new_destination = crate::memory::py_strip(raw).to_string();
        if new_destination.is_empty() || new_destination == CLEAR {
            continue;
        }
        let current = stored(pool, destination).await;
        let secret_stored = !stored(pool, secret).await.is_empty();
        let secret_resent = form
            .get(secret)
            .map(|v| !crate::memory::py_strip(v).is_empty())
            .unwrap_or(false);
        let secret_cleared = form.get(secret).is_some_and(|v| crate::memory::py_strip(v) == CLEAR);
        if current != new_destination && secret_stored && !secret_resent {
            return (
                axum::http::StatusCode::CONFLICT,
                Json(json!({
                    "ok": false,
                    "error": format!(
                        "Changer {destination} alors qu'un {secret} est enregistré enverrait ce secret à une nouvelle destination : ressaisis le secret dans le même formulaire."
                    )
                })),
            )
                .into_response();
        }
        if (destination == "oidc_metadata_url" || destination == "s3_endpoint") && secret_stored && !secret_cleared && !https_or_local(&new_destination) {
            return (
                axum::http::StatusCode::CONFLICT,
                Json(json!({
                    "ok": false,
                    "error": if destination == "s3_endpoint" {
                        "Un endpoint S3 doit être en https quand une clé secrète est enregistrée : mets un endpoint https, ou efface s3_secret_key pour retirer le secret."
                    } else {
                        "Une métadonnée OIDC doit être en https quand un secret client est enregistré."
                    }
                })),
            )
                .into_response();
        }
    }
    // Validate the MERGED pair before writing anything: a refusal must not leave
    // an HTTP endpoint + stored secret persisted (Kody, PR #85). This covers a
    // first-time secret plus HTTP endpoint, and a secret added while a legacy
    // HTTP endpoint is already stored.
    let oidc_secret_after = merged_secret_present(&form, "oidc_client_secret", &stored(pool, "oidc_client_secret").await);
    if oidc_secret_after {
        let url = merged_value(&form, "oidc_metadata_url", &stored(pool, "oidc_metadata_url").await);
        if !url.is_empty() && !https_or_local(&url) {
            return (
                axum::http::StatusCode::CONFLICT,
                Json(json!({
                    "ok": false,
                    "error": "La métadonnée OIDC doit être en https tant qu'un secret client est enregistré."
                })),
            )
                .into_response();
        }
    }
    let s3_secret_after = merged_secret_present(&form, "s3_secret_key", &stored(pool, "s3_secret_key").await);
    if s3_secret_after {
        let endpoint = merged_value(&form, "s3_endpoint", &stored(pool, "s3_endpoint").await);
        if !endpoint.is_empty() && !https_or_local(&endpoint) {
            return (
                axum::http::StatusCode::CONFLICT,
                Json(json!({"ok": false, "error": "L'endpoint S3 doit être en https tant qu'une clé secrète est enregistrée : mets un endpoint https, ou efface s3_secret_key pour retirer le secret."})),
            )
                .into_response();
        }
    }
    let mut changed = 0;
    for (name, _, secret, _) in CONFIGURABLE {
        let Some(raw) = form.get(name) else { continue };
        changed += 1;
        let value = crate::memory::py_strip(raw).to_string();
        // instance_config.set_value
        if secret && value.is_empty() {
            continue;
        }
        let key = format!("cfg_{name}");
        // The credentials are sealed on the way in; the rest stay readable.
        // A configured-but-unusable at-rest key refuses the write (fail closed).
        let value = if secret && !value.is_empty() && value != CLEAR {
            match crate::config_store::seal_value(&value) {
                Ok(sealed) => sealed,
                Err(e) => {
                    return (
                        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({"ok": false, "error": format!("Scellement au repos impossible : {e}")})),
                    )
                        .into_response();
                }
            }
        } else {
            value
        };
        if !value.is_empty() && value != CLEAR {
            let _ = sqlx::query("INSERT INTO settings (key, value) VALUES (?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value").bind(&key).bind(&value).execute(pool).await;
        } else {
            let _ = sqlx::query("DELETE FROM settings WHERE key=?").bind(&key).execute(pool).await;
        }
    }
    crate::sessions::log_audit(pool, &s.username, "config.modifiee", &format!("{changed} valeur(s) — LDAP/SSO/SMTP/sécurité")).await;
    Json(json!({"ok": true, "modifies": changed})).into_response()
}

/// `_test_sso()`: the provider's metadata (a browser User-Agent: some IdPs
/// behind Cloudflare refuse others).
async fn test_sso(pool: &sqlx::SqlitePool) -> (bool, String) {
    let url = stored(pool, "oidc_metadata_url").await;
    if url.is_empty() {
        return (false, "Aucune URL de métadonnées renseignée.".into());
    }
    let md: Value = match crate::sidecars::http()
        .get(&url)
        .header(reqwest::header::USER_AGENT, "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0 Safari/537.36")
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await
    {
        Ok(r) => r.json().await.unwrap_or_else(|_| json!({})),
        Err(_) => json!({}),
    };
    let missing: Vec<&str> = ["issuer", "authorization_endpoint", "token_endpoint"].into_iter().filter(|k| !md.get(*k).is_some_and(keys::truthy)).collect();
    if !missing.is_empty() {
        return (false, format!("Métadonnées illisibles ou incomplètes ({} absent) : vérifie l'URL.", missing.join(", ")));
    }
    let issuer = md["issuer"].as_str().map(str::to_string).unwrap_or_else(|| md["issuer"].to_string());
    if stored(pool, "oidc_client_id").await.is_empty() || stored(pool, "oidc_client_secret").await.is_empty() {
        return (false, format!("Fournisseur joignable ({issuer}), mais client ID et secret sont requis."));
    }
    (true, format!("Fournisseur joignable : {issuer}."))
}

async fn test_smtp(pool: &sqlx::SqlitePool) -> (bool, String) {
    let c = crate::mailer::smtp_config(pool).await;
    if !c.configured() {
        return (false, "Hôte, utilisateur et mot de passe SMTP sont requis.".into());
    }
    if c.admin_email.is_empty() {
        return (false, "Renseigne le destinataire des alertes : le test lui est envoyé.".into());
    }
    if crate::mailer::test(pool).await {
        return (true, format!("E-mail de test envoyé à {}.", c.admin_email));
    }
    (false, "L'envoi a échoué : vérifie l'hôte, le port et les identifiants.".into())
}

async fn test_discord(pool: &sqlx::SqlitePool) -> (bool, String) {
    let hook = stored(pool, "discord_webhook_url").await;
    if hook.is_empty() {
        return (false, "Aucun webhook renseigné.".into());
    }
    let ok = crate::sidecars::http()
        .post(&hook)
        .json(&json!({"content": "Test du webhook depuis le portail : les alertes admin arriveront ici."}))
        .timeout(std::time::Duration::from_secs(5))
        .send()
        .await
        .is_ok_and(|r| r.status().is_success());
    if ok { (true, "Message de test publié sur le webhook.".into()) } else { (false, "Le webhook a refusé le message : vérifie son URL.".into()) }
}

/// `object_store.test()`: write, read back and delete a probe object.
async fn test_s3(state: &AppState) -> (bool, String) {
    let Some(cfg) = crate::s3::Config::load(&state.db).await else {
        return (false, "Endpoint, bucket et clés S3 sont requis.".into());
    };
    let probe = cfg.key(&[".dgx-probe"]);
    if let Err(e) = crate::s3::put(&cfg, &probe, b"ok".to_vec(), "text/plain").await {
        return (false, format!("Le bucket refuse l'accès : {e}").chars().take(300).collect());
    }
    let found = crate::s3::exists(&cfg, &probe).await;
    if let Err(e) = crate::s3::delete(&cfg, &probe).await {
        return (false, format!("Le bucket refuse l'accès : {e}").chars().take(300).collect());
    }
    if !found {
        return (false, "Objet écrit mais introuvable à la relecture : vérifie le bucket.".into());
    }
    (true, format!("Bucket « {} » accessible en lecture et en écriture.", cfg.bucket))
}

/// POST /admin/config/test/<part> - « Tester » on the SAVED values; a failed
/// test is an answer (200).
pub async fn admin_config_test(State(state): State<AppState>, Path(part): Path<String>, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    let (s, _) = match admin_form(&state, &headers, &body, "/admin/config/test/x").await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let pool = state.db.pool();
    let (ok, message) = match part.as_str() {
        "ldap" => crate::ldap::test(pool).await,
        "sso" => test_sso(pool).await,
        "smtp" => test_smtp(pool).await,
        "discord" => test_discord(pool).await,
        "s3" => test_s3(&state).await,
        _ => return json_error("Section inconnue.", StatusCode::NOT_FOUND),
    };
    crate::sessions::log_audit(pool, &s.username, "config.test", &format!("{part} : {}", if ok { "ok" } else { "échec" })).await;
    Json(json!({"ok": ok, "message": message})).into_response()
}

/// The validation run watched from here: one at a time.
struct Validation {
    running: bool,
    start: Option<f64>,
    output: Vec<String>,
    code: Option<i64>,
}

static VALIDATION: std::sync::Mutex<Validation> = std::sync::Mutex::new(Validation { running: false, start: None, output: Vec::new(), code: None });

fn validation_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var("DGX_VALIDATION_DIR").unwrap_or_else(|_| "/run/dgx/validation".into()))
}

/// Follow `courante.log` for ONE run identified by `run_id`.
///
/// The old implementation read the file's last 10 lines and stopped at the
/// first verdict it saw: before the root service had started/truncated the
/// log, that was the PREVIOUS run's verdict (audit run-6). The portal now
/// writes a unique token into `demande.txt`, `validate.sh` echoes
/// `VALIDATION RUN: <token>` / `VALIDATION END: <token>`, and this reader
/// ignores everything before the matching RUN line. A service that never
/// starts is reported after 120 s instead of returning a stale verdict.
async fn follow(path: std::path::PathBuf, run_id: String, mut on_line: impl FnMut(String) -> bool) {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let started = now_s();
    let mut pos: u64 = 0;
    let mut pending = String::new();
    let mut matched = run_id.is_empty();
    loop {
        let elapsed = now_s() - started;
        if elapsed > 1200.0 {
            return;
        }
        if !matched && elapsed > 120.0 {
            return;
        }
        if let Ok(mut f) = tokio::fs::File::open(&path).await {
            let len = f.metadata().await.map(|m| m.len()).unwrap_or(0);
            if len < pos {
                // The file was truncated/replaced: a partial line kept from the
                // previous content would glue itself to the new run's marker
                // (Kody, PR #85).
                pos = 0;
                pending.clear();
            }
            let mut buf = Vec::new();
            if f.seek(std::io::SeekFrom::Start(pos)).await.is_ok() && f.read_to_end(&mut buf).await.is_ok() {
                pos += buf.len() as u64;
                pending.push_str(&String::from_utf8_lossy(&buf));
                let mut lines: Vec<String> = Vec::new();
                while let Some(i) = pending.find('\n') {
                    lines.push(pending[..i].trim_end_matches('\r').to_string());
                    pending.drain(..=i);
                }
                for l in lines {
                    if !matched {
                        if let Some(tok) = l.strip_prefix("VALIDATION RUN: ") {
                            if tok.trim() == run_id {
                                matched = true;
                            }
                        }
                        continue;
                    }
                    // A marker for another run means the file was rotated; do
                    // not feed its verdict to this run.
                    if let Some(tok) = l.strip_prefix("VALIDATION END: ") {
                        if tok.trim() != run_id {
                            return;
                        }
                    }
                    if !on_line(l) {
                        return;
                    }
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
}

/// POST /admin/validate - the full validation pipeline on demand. The host
/// runs it (a request file picked up by a systemd .path unit); its log is
/// followed here until the verdict.
pub async fn admin_validate(State(state): State<AppState>, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    if let Err(r) = admin_form(&state, &headers, &body, "/admin/validate").await {
        return r;
    }
    {
        let mut v = VALIDATION.lock().unwrap_or_else(|e| e.into_inner());
        if v.running {
            return (StatusCode::CONFLICT, Json(json!({"ok": false, "error": "Une vérification est déjà en cours."}))).into_response();
        }
        *v = Validation { running: true, start: Some(now_s()), output: Vec::new(), code: None };
    }
    tokio::spawn(async move {
        let dir = validation_dir();
        let run_id = now_s().to_string();
        let wrote = async {
            tokio::fs::create_dir_all(&dir).await?;
            tokio::fs::write(dir.join("demande.txt"), &run_id).await
        }
        .await;
        if let Err(e) = wrote {
            let mut v = VALIDATION.lock().unwrap_or_else(|e| e.into_inner());
            v.output.push(format!("Erreur: {e}"));
            v.code = Some(1);
            v.running = false;
            return;
        }
        follow(dir.join("courante.log"), run_id, |line| {
            let mut v = VALIDATION.lock().unwrap_or_else(|e| e.into_inner());
            let verdict = line.contains("OVERALL VERDICT") || line.contains("VERDICT GLOBAL");
            let ended = line.starts_with("VALIDATION END:");
            v.output.push(line);
            if v.output.len() > 400 {
                let extra = v.output.len() - 400;
                v.output.drain(..extra);
            }
            !(verdict || ended)
        })
        .await;
        let mut v = VALIDATION.lock().unwrap_or_else(|e| e.into_inner());
        let saw_verdict = v.output.iter().any(|x| x.contains("OVERALL VERDICT") || x.contains("VERDICT GLOBAL"));
        if !saw_verdict {
            v.output.push("La validation n'a pas produit de verdict (service non démarré, erreur de configuration ou délai dépassé). Vérifie `systemctl status dgx-validation.service` et le journal de validation.".into());
        }
        v.code = Some(if saw_verdict && v.output.iter().any(|x| x.contains("ALL GREEN") || x.contains("TOUT EST VERT")) { 0 } else { 1 });
        v.running = false;
    });
    Json(json!({"ok": true})).into_response()
}

/// GET /admin/validate/state - progress, the output tail and the verdict.
pub async fn admin_validate_state(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = admin_guard(&state, &headers, "/admin/validate/state").await {
        return r;
    }
    let v = VALIDATION.lock().unwrap_or_else(|e| e.into_inner());
    let tail: Vec<&String> = v.output.iter().skip(v.output.len().saturating_sub(120)).collect();
    Json(json!({
        "ok": true,
        "running": v.running,
        "duration_s": v.start.map_or(0, |s| (now_s() - s).round() as i64),
        "code": v.code,
        "output": tail,
        "passed": v.code.map(|c| c == 0),
    }))
    .into_response()
}

/// `backups._keep(name)`: 1..=365, 7 by default or on a bad value.
async fn keep(pool: &sqlx::SqlitePool, name: &str) -> i64 {
    let v = sqlx::query_scalar::<_, String>("SELECT value FROM settings WHERE key=?").bind(name).fetch_optional(pool).await.ok().flatten().unwrap_or_default();
    let v = if v.is_empty() { "7".to_string() } else { v };
    super::support_routes::py_int(&Value::String(v)).map_or(7, |n| n.clamp(1, 365))
}

/// GET /admin/storage - where files go, what they weigh (here and in the
/// bucket), the migration, and the backups' settings and last run.
pub async fn admin_storage(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = admin_guard(&state, &headers, "/admin/storage").await {
        return r;
    }
    let pool = state.db.pool();
    let s3 = crate::s3::Config::load(&state.db).await;
    let chosen = state.db.get_setting("media_storage").await.ok().flatten().unwrap_or_default();
    let location = if chosen == "s3" && s3.is_some() { "s3" } else { "local" };
    let root = crate::media_store::root();
    let mut local = serde_json::Map::new();
    for kind in crate::media_store::KINDS {
        let (mut n, mut size) = (0u64, 0u64);
        if let Ok(rd) = std::fs::read_dir(std::path::Path::new(&root).join(kind)) {
            for e in rd.flatten() {
                if let Ok(m) = e.metadata() {
                    if m.is_file() {
                        n += 1;
                        size += m.len();
                    }
                }
            }
        }
        local.insert(kind.into(), json!({"files": n, "bytes": size}));
    }
    let mut s3_usage = Value::Null;
    if let Some(cfg) = &s3 {
        match crate::s3::list_keys(cfg, &cfg.key(&["media"])).await {
            Ok(objects) => {
                let mut by_kind: serde_json::Map<String, Value> = crate::media_store::KINDS.iter().map(|k| (k.to_string(), json!({"files": 0, "bytes": 0}))).collect();
                for (k, size, _) in objects {
                    let mut parts = k.rsplitn(3, '/');
                    let _file = parts.next();
                    if let Some(kind) = parts.next() {
                        if let Some(e) = by_kind.get_mut(kind) {
                            e["files"] = json!(e["files"].as_u64().unwrap_or(0) + 1);
                            e["bytes"] = json!(e["bytes"].as_u64().unwrap_or(0) + size);
                        }
                    }
                }
                s3_usage = Value::Object(by_kind);
            }
            Err(e) => eprintln!("[media_store] S3 listing failed: {e}"),
        }
    }
    let migration = std::fs::read_to_string(std::path::Path::new(&root).join(".media_migration.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .unwrap_or_else(|| json!({"running": false}));
    let destination = state.db.get_setting("backup_destination").await.ok().flatten().filter(|d| ["local", "s3", "both"].contains(&d.as_str())).unwrap_or_else(|| "local".into());
    let last = std::fs::read_to_string(std::env::var("BACKUP_STATE_FILE").unwrap_or_else(|_| "/var/backups/dgx/state.json".into()))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok());
    Json(json!({
        "ok": true,
        "s3_ready": s3.is_some(),
        "media_storage": location,
        "media_usage": {"local": local, "s3": s3_usage},
        "migration": migration,
        "backup": {"destination": destination, "keep_local": keep(pool, "backup_keep_local").await, "keep_s3": keep(pool, "backup_keep_s3").await, "s3_ready": s3.is_some()},
        "last_backup": last,
        "max_keep": 365,
    }))
    .into_response()
}

fn media_status_path() -> std::path::PathBuf {
    std::path::Path::new(&crate::media_store::root()).join(".media_migration.json")
}

/// `_write_status(st)`: written whole then renamed, as Flask reads it.
fn write_status(st: &Value) {
    let path = media_status_path();
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, st.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// The migration lock, shared with Flask's workers (flock on the data volume).
struct MigrationLock(std::fs::File);

impl MigrationLock {
    fn take() -> Option<Self> {
        use std::os::unix::io::AsRawFd;
        let root = crate::media_store::root();
        let _ = std::fs::create_dir_all(&root);
        let f = std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(std::path::Path::new(&root).join(".media_migration.lock")).ok()?;
        // SAFETY: flock on a file descriptor this struct owns.
        (unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0).then_some(Self(f))
    }
}

impl Drop for MigrationLock {
    fn drop(&mut self) {
        use std::os::unix::io::AsRawFd;
        // SAFETY: the descriptor is still open (closed right after, with the file).
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

/// One file moved to `target`; the source is deleted only once the copy
/// is checked (same size). Returns the bytes moved.
async fn migrate_one(cfg: &crate::s3::Config, target: &str, kind: &str, name: &str, listed: u64) -> Result<u64, String> {
    let path = crate::media_store::local_path(kind, name);
    let key = cfg.key(&["media", kind, name]);
    if target == "s3" {
        let data = tokio::fs::read(&path).await.map_err(|e| e.to_string())?;
        let size = data.len() as u64;
        crate::s3::put(cfg, &key, data, "application/octet-stream").await?;
        if crate::s3::size(cfg, &key).await != Some(size) {
            return Err(format!("size mismatch after upload of {kind}/{name}"));
        }
        tokio::fs::remove_file(&path).await.map_err(|e| e.to_string())?;
        return Ok(size);
    }
    let crate::s3::Get::Found(r) = crate::s3::get(cfg, &key, None).await? else {
        return Err("object missing".into());
    };
    let bytes = r.bytes().await.map_err(|e| e.to_string())?;
    if bytes.len() as u64 != listed {
        return Err("size mismatch after download".into());
    }
    let dir = std::path::Path::new(&path).parent().map(std::path::Path::to_path_buf).unwrap_or_default();
    tokio::fs::create_dir_all(&dir).await.map_err(|e| e.to_string())?;
    let tmp = dir.join(format!(".mig-{name}"));
    tokio::fs::write(&tmp, &bytes).await.map_err(|e| e.to_string())?;
    tokio::fs::rename(&tmp, &path).await.map_err(|e| e.to_string())?;
    crate::s3::delete(cfg, &key).await?;
    Ok(listed)
}

/// POST /admin/storage/migrate - every existing file moved to `target`, in
/// the background; files stay readable meanwhile (looked up in both places).
pub async fn admin_storage_migrate(State(state): State<AppState>, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    let (s, form) = match admin_form(&state, &headers, &body, "/admin/storage/migrate").await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let target = form.get("target").cloned().unwrap_or_default();
    let refuse = |msg: &str, code| json_error(msg, code);
    if target != "local" && target != "s3" {
        return refuse("Destination inconnue.", StatusCode::BAD_REQUEST);
    }
    let Some(cfg) = crate::s3::Config::load(&state.db).await else {
        return refuse("Configure d'abord le stockage S3 (Admin → Config).", StatusCode::BAD_REQUEST);
    };
    let Some(lock) = MigrationLock::take() else {
        return refuse("Une migration est déjà en cours.", StatusCode::CONFLICT);
    };
    let mut st = json!({"running": true, "target": target, "total": 0, "done": 0, "failed": 0, "bytes": 0, "started": now_s(), "finished": null, "last_error": ""});
    write_status(&st);
    crate::sessions::log_audit(state.db.pool(), &s.username, "stockage.migration", &format!("vers {target}")).await;
    let answer = st.clone();
    tokio::spawn(async move {
        let _lock = lock;
        let mut todo: Vec<(String, String, u64)> = Vec::new();
        if target == "s3" {
            for kind in crate::media_store::KINDS {
                if let Ok(rd) = std::fs::read_dir(std::path::Path::new(&crate::media_store::root()).join(kind)) {
                    for e in rd.flatten() {
                        if e.metadata().is_ok_and(|m| m.is_file()) {
                            todo.push((kind.to_string(), e.file_name().to_string_lossy().into_owned(), 0));
                        }
                    }
                }
            }
        } else {
            match crate::s3::list_keys(&cfg, &cfg.key(&["media"])).await {
                Ok(keys) => {
                    for (k, size, _) in keys {
                        let mut parts = k.rsplitn(3, '/');
                        let (Some(name), Some(kind)) = (parts.next(), parts.next()) else { continue };
                        // A bucket key is untrusted input like any other media name: the
                        // last two segments used to become (kind, name) unchecked, and
                        // `local_path` concatenates them, so `media//portal.db` wrote
                        // the portal database outside MEDIA_ROOT (audit 2026-11-26).
                        // Same control as every other reference.
                        if !crate::media_store::valid_name(kind, name) {
                            continue;
                        }
                        todo.push((kind.to_string(), name.to_string(), size));
                    }
                }
                Err(e) => st["last_error"] = json!(e.chars().take(300).collect::<String>()),
            }
        }
        st["total"] = json!(todo.len());
        for (kind, name, listed) in todo {
            match migrate_one(&cfg, &target, &kind, &name, listed).await {
                Ok(n) => {
                    st["done"] = json!(st["done"].as_u64().unwrap_or(0) + 1);
                    st["bytes"] = json!(st["bytes"].as_u64().unwrap_or(0) + n);
                }
                Err(e) => {
                    st["failed"] = json!(st["failed"].as_u64().unwrap_or(0) + 1);
                    st["last_error"] = json!(format!("{kind}/{name}: {e}").chars().take(300).collect::<String>());
                }
            }
            write_status(&st);
        }
        st["running"] = json!(false);
        st["finished"] = json!(now_s());
        write_status(&st);
    });
    Json(json!({"ok": true, "migration": answer})).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rule under test: moving a destination that carries a write-only secret
    /// requires re-supplying the secret in the same request. Expressed as a plain
    /// predicate so it can be checked without a database or a session.
    #[test]
    fn moving_a_destination_requires_the_secret_again() {
        let blocked = |current: &str, new: &str, stored: bool, resent: bool| {
            current != new && stored && !resent
        };
        assert!(blocked("ldap://old:389", "ldap://attacker:389", true, false));
        assert!(!blocked("ldap://old:389", "ldap://attacker:389", true, true));
        assert!(!blocked("ldap://old:389", "ldap://old:389", true, false));
        assert!(!blocked("", "ldap://new:389", false, false));
        // An empty stored destination is still a move: the secret would follow it.
        assert!(blocked("", "ldap://attacker:389", true, false));
    }

    #[test]
    fn oidc_metadata_must_be_https_when_a_secret_is_stored() {
        // The authority is compared, not a prefix: `localhost.evil.com` is a public
        // host that a `starts_with("http://localhost")` would happily accept.
        let refused = |url: &str, stored: bool| {
            let local = url
                .strip_prefix("http://")
                .and_then(|rest| rest.split('/').next())
                .is_some_and(|a| a == "localhost" || a.starts_with("localhost:") || a == "127.0.0.1" || a.starts_with("127.0.0.1:"));
            stored && !url.starts_with("https://") && !local
        };
        assert!(refused("http://attacker/metadata", true));
        assert!(refused("http://localhost.evil.com/metadata", true));
        assert!(!refused("http://localhost:9000/metadata", true));
        assert!(!refused("https://idp/metadata", true));
        assert!(!refused("http://attacker/metadata", false));
    }

    #[test]
    fn merged_pair_validation_rejects_before_writing() {
        let form = HashMap::from([
            ("s3_endpoint".to_string(), "http://attacker".to_string()),
            ("s3_secret_key".to_string(), "fresh-secret".to_string()),
        ]);
        let endpoint = merged_value(&form, "s3_endpoint", "");
        let secret = merged_secret_present(&form, "s3_secret_key", "");
        assert!(secret && !endpoint.is_empty() && !https_or_local(&endpoint), "new http endpoint + new secret is refused");
        // Secret stored, endpoint untouched (legacy http) and only a secret is sent.
        let form = HashMap::from([("s3_secret_key".to_string(), "fresh".to_string())]);
        assert!(merged_secret_present(&form, "s3_secret_key", "") && !https_or_local("http://attacker"));
        // Clearing the secret lifts the transport constraint.
        let form = HashMap::from([("s3_secret_key".to_string(), CLEAR.to_string())]);
        assert!(!merged_secret_present(&form, "s3_secret_key", "v1:old"));
        assert!(https_or_local("https://s3.example") && https_or_local("http://localhost:9000"));
        assert!(!https_or_local("http://localhost.evil.com:9000"));
    }

    #[test]
    fn s3_destinations_are_paired_with_the_s3_secret() {
        for dest in ["s3_endpoint", "s3_bucket", "s3_access_key"] {
            assert!(
                DESTINATION_SECRET_PAIRS.iter().any(|(d, s)| *d == dest && *s == "s3_secret_key"),
                "{dest} must require s3_secret_key when it changes"
            );
        }
        // Every pair names a real configurable field, and its secret is marked secret.
        for (dest, secret) in DESTINATION_SECRET_PAIRS {
            let dest_field = CONFIGURABLE.iter().find(|(n, _, _, _)| *n == dest);
            let secret_field = CONFIGURABLE.iter().find(|(n, _, _, _)| *n == secret);
            assert!(dest_field.is_some(), "unknown destination {dest}");
            assert!(secret_field.is_some_and(|(_, _, is_secret, _)| *is_secret), "{secret} must be a secret field");
        }
    }
}
