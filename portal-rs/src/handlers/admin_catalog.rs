//! The chat models' catalog (admin_models.py): add, edit the engine args,
//! delete (route at LiteLLM, then the weights on disk unless another entry
//! uses them). Launching and stopping are not in this module.
use super::*;
use super::admin_writes::{add_announcement, admin_form, field, json_error, json_ok};

/// `re.sub(r'[^a-zA-Z0-9_-]', '-', name)[:40]`.
fn catalog_name(raw: &str) -> String {
    raw.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '-' }).take(40).collect()
}

/// A reference price is per million tokens; above this a typo would turn the
/// leaderboard's « ce que ça aurait coûté » into nonsense. Deliberately far
/// above any real commercial API rate.
const MAX_REFERENCE_PRICE: f64 = 1_000_000.0;

/// A per-model reference price from the admin form (Admin → Models). `Ok(None)`
/// means the field was ABSENT (leave the stored price untouched), `Ok(Some(None))`
/// that it was sent empty (back to the global rate from Admin → Config).
/// A comma decimal separator is accepted; a negative, non-finite, non-numeric
/// or absurd value is refused.
fn form_price(
    form: &std::collections::HashMap<String, String>,
    key: &str,
) -> Result<Option<Option<f64>>, ()> {
    if !form.contains_key(key) {
        return Ok(None);
    }
    let raw = field(form, key).replace(',', ".");
    if raw.is_empty() {
        return Ok(Some(None));
    }
    match super::admin_writes::parse_py_float(&raw) {
        Some(v) if v.is_finite() && (0.0..=MAX_REFERENCE_PRICE).contains(&v) => Ok(Some(Some(v))),
        _ => Err(()),
    }
}

/// One edited catalog entry read back: (name, engine, vllm_args, input price,
/// output price, cache-read price, cache-creation price).
type EditRow = (String, Option<String>, Option<String>, Option<f64>, Option<f64>, Option<f64>, Option<f64>);

/// The audit trail's short note for the reference prices of a model.
fn price_note(pin: Option<f64>, pout: Option<f64>, cread: Option<f64>, cwrite: Option<f64>) -> String {
    let p = |v: Option<f64>| v.map_or_else(|| "défaut".to_string(), |v| format!("{v}"));
    format!(
        " — tarif entrée {}, sortie {}, cache lecture {}, écriture {} (par million de tokens)",
        p(pin),
        p(pout),
        p(cread),
        p(cwrite)
    )
}

/// `<int:mid>`: digits only, else werkzeug's 404 before any other check.
fn int_id(raw: &str) -> Option<i64> {
    (!raw.is_empty() && raw.bytes().all(|c| c.is_ascii_digit())).then(|| raw.parse().ok()).flatten()
}

/// POST /admin/model/plan — what launching this catalog entry will cost:
/// weights, KV cache, and the RAM before/after, from /proc/meminfo and the
/// model's own header. Read-only: the launch is a separate click.
pub async fn admin_model_plan(State(state): State<AppState>, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    let (_s, form) = match admin_form(&state, &headers, &body, "/admin/model/plan").await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let name = field(&form, "model_name");
    let cfg: Option<(String, Option<String>, Option<String>)> =
        sqlx::query_as("SELECT hf_model_id, vllm_args, engine FROM model_configs WHERE name=?")
            .bind(&name)
            .fetch_optional(state.db.pool())
            .await
            .ok()
            .flatten();
    let Some((hf_id, args, engine)) = cfg else {
        return json_error("Modèle introuvable dans le catalogue.", StatusCode::NOT_FOUND);
    };
    let models_dir = std::env::var("MODELS_MOUNT").unwrap_or_else(|_| "/models".into());
    let models = std::path::Path::new(&models_dir);
    // What stopping the CURRENT model gives back: the launch frees it first, and
    // without this the bar announced a launch that could never fit.
    let served = crate::system::runner_status().await;
    let served_name = served.get("model").and_then(Value::as_str).unwrap_or("").to_string();
    let mut freed = 0.0;
    // Same model: relaunching frees it first too, so its own footprint counts as
    // freed — otherwise relaunching the running model always looked impossible.
    if !served_name.is_empty() {
        let row: Option<(String, Option<String>, Option<String>)> =
            sqlx::query_as("SELECT hf_model_id, vllm_args, engine FROM model_configs WHERE name=?")
                .bind(&served_name)
                .fetch_optional(state.db.pool())
                .await
                .ok()
                .flatten();
        if let Some((cur_hf, cur_args, cur_engine)) = row {
            let p = crate::launch_plan::plan(
                &served_name,
                cur_engine.filter(|e| !e.is_empty()).as_deref().unwrap_or("vllm"),
                &cur_hf,
                cur_args.as_deref().unwrap_or(""),
                models,
                0.0,
            );
            freed = p.get("added_gb").and_then(Value::as_f64).unwrap_or(0.0);
        }
    }
    Json(crate::launch_plan::plan(
        &name,
        engine.filter(|e| !e.is_empty()).as_deref().unwrap_or("vllm"),
        &hf_id,
        args.as_deref().unwrap_or(""),
        models,
        freed,
    ))
    .into_response()
}

/// POST /admin/model/preset — what the search dialog needs to prefill:
/// catalog name, engine, the engine arguments, the context and the download
/// size of a Hugging Face repository. Admin-only: it costs two HF calls.
pub async fn admin_model_preset(State(state): State<AppState>, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    let (s, form) = match admin_form(&state, &headers, &body, "/admin/model/preset").await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let repo = field(&form, "hf_model_id").trim().to_string();
    if repo.is_empty() {
        return json_error("Identifiant Hugging Face requis.", StatusCode::BAD_REQUEST);
    }
    match crate::hf::repo_preset(&repo).await {
        Ok(v) => {
            crate::sessions::log_audit(state.db.pool(), &s.username, "model.preset", &repo).await;
            Json(v).into_response()
        }
        Err(crate::hf::HfError::Unavailable(msg)) => json_error(
            &format!("Préréglage indisponible : {msg}."),
            StatusCode::SERVICE_UNAVAILABLE,
        ),
    }
}

/// POST /admin/model/add - a catalog entry, routed by LiteLLM at once.
pub async fn admin_model_add(State(state): State<AppState>, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    let (s, form) = match admin_form(&state, &headers, &body, "/admin/model/add").await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let name = catalog_name(&field(&form, "name"));
    let hf_id = field(&form, "hf_model_id");
    let args = field(&form, "vllm_args");
    let engine = crate::memory::py_strip(form.get("engine").map(String::as_str).unwrap_or("vllm")).to_lowercase();
    // Refused, not coerced: an `edge0` entry used to become `vllm` without a word,
    // and the launch then failed for a reason nobody could see (audit run-6, M1).
    if !crate::models::engine_known(&engine) {
        return json_error(
            &format!("Moteur inconnu : « {} ». Connus : {}.", engine, crate::models::ENGINES.join(", ")),
            StatusCode::BAD_REQUEST,
        );
    }
    if name.is_empty() || hf_id.is_empty() {
        return json_error("Nom et HF model ID requis.", StatusCode::BAD_REQUEST);
    }
    let (price_input, price_output, price_cache_read, price_cache_creation) = match (
        form_price(&form, "price_input"),
        form_price(&form, "price_output"),
        form_price(&form, "price_cache_read"),
        form_price(&form, "price_cache_creation"),
    ) {
        (Ok(i), Ok(o), Ok(r), Ok(w)) => (i.flatten(), o.flatten(), r.flatten(), w.flatten()),
        _ => return json_error("Prix invalide : nombre positif inférieur à 1 000 000 attendu, ou champ vide pour le tarif par défaut.", StatusCode::BAD_REQUEST),
    };
    let pool = state.db.pool();
    let r = sqlx::query(
        "INSERT INTO model_configs (name, hf_model_id, vllm_args, engine, added_at, price_input, price_output, \
         price_cache_read, price_cache_creation) VALUES (?,?,?,?,?,?,?,?,?)",
    )
    .bind(&name)
    .bind(&hf_id)
    .bind(&args)
    .bind(&engine)
    .bind(keys::iso(&chrono::Local::now().naive_local()))
    .bind(price_input)
    .bind(price_output)
    .bind(price_cache_read)
    .bind(price_cache_creation)
    .execute(pool)
    .await;
    match r {
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => return json_error("Un modèle avec ce nom existe déjà.", StatusCode::CONFLICT),
        Err(_) => return auth::html_status(StatusCode::INTERNAL_SERVER_ERROR),
        Ok(_) => {}
    }
    add_announcement(pool, "model_add", &name, "").await;
    let ok = crate::litellm_models::register(&name, &args, &engine).await;
    let tail = if ok { "" } else { " — enregistrement LiteLLM ÉCHOUÉ" };
    let note = if price_input.is_some() || price_output.is_some() || price_cache_read.is_some() || price_cache_creation.is_some() {
        price_note(price_input, price_output, price_cache_read, price_cache_creation)
    } else {
        String::new()
    };
    crate::sessions::log_audit(pool, &s.username, "model.add", &format!("{name} ({engine}, {hf_id}){tail}{note}")).await;
    if ok {
        json_ok(&format!("Modèle {name} ajouté ({engine}) et routé par LiteLLM."), json!({}))
    } else {
        json_ok(&format!("Modèle {name} ajouté ({engine})."), json!({"warning": "Enregistrement LiteLLM échoué : le modèle n'est pas routé."}))
    }
}

/// POST /admin/model/edit/<int:mid> - the engine args and the reference prices
/// (input, output, cache read, cache creation); the route's context limits
/// follow. The flags are checked by the runner at launch, not here. Reference
/// prices only feed the leaderboard's computed cost (Admin → Config gives the
/// default); LiteLLM's route stays priced at one budget unit per token, so the
/// quota is untouched.
pub async fn admin_model_edit(State(state): State<AppState>, Path(mid): Path<String>, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    let Some(mid) = int_id(&mid) else { return auth::html_status(StatusCode::NOT_FOUND) };
    let (s, form) = match admin_form(&state, &headers, &body, "/admin/model/edit/x").await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let args = field(&form, "vllm_args");
    let (new_in, new_out, new_read, new_write) = match (
        form_price(&form, "price_input"),
        form_price(&form, "price_output"),
        form_price(&form, "price_cache_read"),
        form_price(&form, "price_cache_creation"),
    ) {
        (Ok(i), Ok(o), Ok(r), Ok(w)) => (i, o, r, w),
        _ => return json_error("Prix invalide : nombre positif inférieur à 1 000 000 attendu, ou champ vide pour le tarif par défaut.", StatusCode::BAD_REQUEST),
    };
    let pool = state.db.pool();
    let row: Option<EditRow> = sqlx::query_as(
        "SELECT name, engine, vllm_args, CAST(price_input AS REAL), CAST(price_output AS REAL), \
         CAST(price_cache_read AS REAL), CAST(price_cache_creation AS REAL) FROM model_configs WHERE id=?",
    )
    .bind(mid)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();
    let Some((name, engine, cur_args, cur_in, cur_out, cur_read, cur_write)) = row else {
        return json_error("Modèle introuvable dans le catalogue.", StatusCode::NOT_FOUND);
    };
    let (price_input, price_output) = (new_in.unwrap_or(cur_in), new_out.unwrap_or(cur_out));
    let (price_cache_read, price_cache_creation) = (new_read.unwrap_or(cur_read), new_write.unwrap_or(cur_write));
    // A failed write must not answer success: the caller would believe the new
    // tariff/args are stored, and the audit trail would record a change that
    // never happened.
    if sqlx::query(
        "UPDATE model_configs SET vllm_args=?, price_input=?, price_output=?, price_cache_read=?, \
         price_cache_creation=? WHERE id=?",
    )
        .bind(&args)
        .bind(price_input)
        .bind(price_output)
        .bind(price_cache_read)
        .bind(price_cache_creation)
        .bind(mid)
        .execute(pool)
        .await
        .is_err()
    {
        return auth::html_status(StatusCode::INTERNAL_SERVER_ERROR);
    }
    // Only the engine args change the LiteLLM route. A price-only edit must not
    // delete and recreate it: the brief gap would fail in-flight requests for
    // nothing, since LiteLLM's cost is the budget unit and ignores this price.
    let args_changed = args != cur_args.unwrap_or_default();
    let ok = if args_changed {
        let engine = engine.filter(|e| !e.is_empty()).unwrap_or_else(|| "vllm".into());
        crate::litellm_models::register(&name, &args, &engine).await
    } else {
        true
    };
    let tail = if args_changed && !ok { " — routage LiteLLM ÉCHOUÉ" } else { "" };
    let note = if price_input != cur_in
        || price_output != cur_out
        || price_cache_read != cur_read
        || price_cache_creation != cur_write
    {
        price_note(price_input, price_output, price_cache_read, price_cache_creation)
    } else {
        String::new()
    };
    crate::sessions::log_audit(pool, &s.username, "model.edit", &format!("{name} — modèle mis à jour{tail}{note}")).await;
    if !args_changed {
        json_ok("Modèle mis à jour.", json!({}))
    } else if ok {
        json_ok("Modèle mis à jour (routage LiteLLM rafraîchi).", json!({}))
    } else {
        json_ok(
            "Modèle mis à jour.",
            json!({"warning": "Rafraîchissement LiteLLM échoué : les limites de contexte annoncées par la passerelle peuvent être fausses."}),
        )
    }
}

/// `runner_delete_files(hf_model_id)`: (ok, bytes, reason); nothing to
/// erase counts as done.
async fn delete_files(hf_id: &str) -> (bool, u64, String) {
    let token = std::env::var("RUNNER_TOKEN").unwrap_or_default();
    let sent = crate::sidecars::http()
        .post(format!("{}/models/delete-files", crate::probes::runner_url()))
        .bearer_auth(token)
        .json(&json!({"hf_model_id": hf_id}))
        .timeout(std::time::Duration::from_secs(620))
        .send()
        .await;
    let r = match sent {
        Ok(r) => r,
        Err(e) => return (false, 0, format!("runner injoignable ({})", if e.is_timeout() { "ReadTimeout" } else { "ConnectionError" })),
    };
    let status = r.status();
    let body: Value = r.json().await.unwrap_or_else(|_| json!({}));
    if status.is_success() {
        let bytes = body.get("bytes").and_then(|b| b.as_u64().or_else(|| b.as_f64().map(|f| f as u64))).unwrap_or(0);
        return (true, bytes, String::new());
    }
    if status.as_u16() == 404 && body.get("absent").is_some_and(keys::truthy) {
        return (true, 0, "aucun fichier sur le disque".into());
    }
    let reason = body.get("error").filter(|v| keys::truthy(v)).and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
    (false, 0, reason)
}

/// POST /admin/model/delete/<int:mid> - the entry, its LiteLLM route, its
/// « added » announcement, and its weights unless another entry shares them.
pub async fn admin_model_delete(State(state): State<AppState>, Path(mid): Path<String>, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    let Some(mid) = int_id(&mid) else { return auth::html_status(StatusCode::NOT_FOUND) };
    let (s, _) = match admin_form(&state, &headers, &body, "/admin/model/delete/x").await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let pool = state.db.pool();
    let row: Option<(String, String)> = sqlx::query_as("SELECT name, hf_model_id FROM model_configs WHERE id=?").bind(mid).fetch_optional(pool).await.ok().flatten();
    let Some((name, hf_id)) = row else {
        return json_error("Modèle introuvable dans le catalogue.", StatusCode::NOT_FOUND);
    };
    // The served model: its weights are being read; stop it first.
    if crate::models::running_models().await.contains(&name) {
        return json_error(
            &format!("{name} est le modèle actuellement servi : arrête-le d'abord, puis supprime-le (ses fichiers seront effacés du disque)."),
            StatusCode::CONFLICT,
        );
    }
    let share: Vec<String> = sqlx::query_scalar("SELECT name FROM model_configs WHERE hf_model_id=? AND id<>? UNION SELECT name FROM ocr_configs WHERE hf_model_id=?")
        .bind(&hf_id)
        .bind(mid)
        .bind(&hf_id)
        .fetch_all(pool)
        .await
        .unwrap_or_default();
    let _ = sqlx::query("DELETE FROM model_configs WHERE id=?").bind(mid).execute(pool).await;
    let deregistered = crate::litellm_models::unregister(&name).await;
    let removed = sqlx::query("DELETE FROM announcements WHERE kind='model_add' AND a=?").bind(&name).execute(pool).await.map(|r| r.rows_affected()).unwrap_or(0);
    let mut warnings = Vec::new();
    let files = if !share.is_empty() {
        warnings.push(format!("Fichiers conservés : {} les utilise aussi.", share.join(", ")));
        format!("fichiers conservés (utilisés aussi par {})", share.join(", "))
    } else {
        let (ok, bytes, reason) = delete_files(&hf_id).await;
        if ok {
            let gib = 1u64 << 30;
            let size = if bytes >= gib {
                format!("{:.1} Gio", bytes as f64 / gib as f64)
            } else {
                format!("{} Mio", ((bytes as f64 / (1u64 << 20) as f64).round_ties_even() as u64).max(1))
            };
            if bytes > 0 { format!("{size} effacés du disque") } else { "aucun fichier sur le disque".to_string() }
        } else {
            warnings.push(format!("Les fichiers n'ont pas pu être effacés : {reason}"));
            format!("fichiers NON effacés ({reason})")
        }
    };
    if !deregistered {
        warnings.push("L'entrée LiteLLM n'a pas pu être retirée : elle survit sans ligne de catalogue. Vérifie la passerelle.".into());
    }
    crate::sessions::log_audit(
        pool,
        &s.username,
        "model.delete",
        &format!(
            "{name} — retiré du catalogue, LiteLLM {}, {files}, {removed} annonce(s) retirée(s)",
            if deregistered { "dérégistré" } else { "NON DÉRÉGISTRÉ" }
        ),
    )
    .await;
    let message = format!("{name} supprimé : catalogue, LiteLLM, {files}.");
    if warnings.is_empty() {
        json_ok(&message, json!({}))
    } else {
        json_ok(&message, json!({"warning": warnings.join(" ")}))
    }
}

/// POST /admin/model/launch - the chat model. A doubt (no answer in time)
/// answers 202 and alerts nobody: the load may be under way.
pub async fn admin_model_launch(State(state): State<AppState>, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    let (s, form) = match admin_form(&state, &headers, &body, "/admin/model/launch").await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let name = field(&form, "model_name");
    let pool = state.db.pool();
    let cfg: Option<(String, String, Option<String>, Option<String>)> =
        sqlx::query_as("SELECT name, hf_model_id, vllm_args, engine FROM model_configs WHERE name=?").bind(&name).fetch_optional(pool).await.ok().flatten();
    let Some((cname, hf_id, args, engine)) = cfg else {
        return (StatusCode::NOT_FOUND, Json(json!({"ok": false, "error": "Modèle introuvable."}))).into_response();
    };
    let (ok, reason, uncertain) =
        crate::launches::launch_chat(pool, &hf_id, &cname, args.as_deref().unwrap_or(""), engine.as_deref().filter(|e| !e.is_empty()).unwrap_or("vllm")).await;
    if ok {
        crate::sessions::log_audit(pool, &s.username, "model.launch", &format!("lancement de {name}")).await;
        return json_ok(&format!("Lancement de {name} accepté — chargement en cours."), json!({}));
    }
    let how = if uncertain { " (délai dépassé, issue inconnue)" } else { " (refusé)" };
    crate::sessions::log_audit(pool, &s.username, "model.launch_échec", &format!("lancement de {name} : {reason}{how}")).await;
    if !uncertain {
        let detail = if reason.is_empty() { "launch refused" } else { reason.as_str() };
        crate::mailer::infra_alert(pool, "Chat model launch failed", &format!("{name}: {detail}")).await;
    }
    let msg = if reason.is_empty() { "Lancement refusé par le runner." } else { reason.as_str() };
    (if uncertain { StatusCode::ACCEPTED } else { StatusCode::SERVICE_UNAVAILABLE }, Json(json!({"ok": false, "error": msg, "uncertain": uncertain}))).into_response()
}

/// POST /admin/model/download — fetch a catalog model's weights.
///
/// The console must not need the operator's shell for this: the weights are
/// tens of gigabytes, they need the platform's HF token, and until now adding
/// a model only wrote a catalog row that a launch then refused with « not in HF
/// cache — download it first ». The runner does the work (it owns the paths and
/// the token); this route only says WHICH repository and WHERE.
pub async fn admin_model_download(State(state): State<AppState>, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    let (s, form) = match admin_form(&state, &headers, &body, "/admin/model/download").await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let name = field(&form, "model_name");
    let pool = state.db.pool();
    let cfg: Option<(String, String, String)> = sqlx::query_as("SELECT name, hf_model_id, engine FROM model_configs WHERE name=?")
        .bind(&name)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten();
    let Some((cname, hf_id, engine)) = cfg else {
        return (StatusCode::NOT_FOUND, Json(json!({"ok": false, "error": "Modèle introuvable."}))).into_response();
    };
    // A `local:` entry resolves its files under MODELS_DIR; a bare `owner/name`
    // resolves them from the HF cache. The download must land where the launch
    // will look, otherwise it is wasted bandwidth.
    let (repo, target) = if hf_id.starts_with("local:") {
        // `local:<slug>` does not name a repository: the catalog row's engine
        // does not help either, so the UI sends the repo explicitly.
        (field(&form, "repo"), "local")
    } else {
        (hf_id.clone(), "cache")
    };
    if repo.trim().is_empty() {
        return (StatusCode::BAD_REQUEST, Json(json!({"ok": false, "error": "Dépôt Hugging Face requis (propriétaire/nom) pour un modèle local."}))).into_response();
    }
    let payload = json!({"repo": repo.trim(), "target": target});
    let sent = crate::launches::runner_post_public("/models/download", Some(&payload), 30).await;
    let answer = match sent {
        Err(e) => {
            let msg = if e.is_timeout() { "Runner injoignable (délai dépassé)." } else { "Runner injoignable." };
            crate::sessions::log_audit(pool, &s.username, "model.download_échec", &format!("{cname} : {msg}")).await;
            return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"ok": false, "error": msg}))).into_response();
        }
        Ok(r) => r,
    };
    let status = answer.status();
    let text = answer.text().await.unwrap_or_default();
    let parsed: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if !status.is_success() {
        let detail = parsed.get("detail").and_then(|v| v.as_str()).unwrap_or("téléchargement refusé").to_string();
        crate::sessions::log_audit(pool, &s.username, "model.download_refusé", &format!("{cname} : {detail}")).await;
        return (StatusCode::CONFLICT, Json(json!({"ok": false, "error": detail}))).into_response();
    }
    crate::sessions::log_audit(pool, &s.username, "model.download", &format!("{cname} ({repo}, {target}, {engine})")).await;
    json_ok(&format!("Téléchargement de {cname} lancé ({repo})."), json!({"repo": repo, "target": target}))
}

/// GET /api/model/download — the runner's download state, for the console.
/// Admin only: the log path and the repository names are operational data.
pub async fn api_model_download(State(state): State<AppState>, uri: axum::http::Uri, headers: HeaderMap) -> Response {
    if let Err(r) = admin_guard(&state, &headers, uri.path()).await {
        return r;
    }
    let sent = crate::launches::runner_get_public("/models/download/status", 10).await;
    match sent {
        Ok(v) => Json(v).into_response(),
        Err(_) => (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"ok": false, "error": "Runner injoignable."}))).into_response(),
    }
}

/// POST /admin/model/stop - the chat model.
pub async fn admin_model_stop(State(state): State<AppState>, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    let (s, _) = match admin_form(&state, &headers, &body, "/admin/model/stop").await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let (ok, reason, uncertain) = crate::launches::stop_chat().await;
    let line = if ok { "arrêt du modèle de chat".to_string() } else { format!("échec de l'arrêt : {reason}") };
    crate::sessions::log_audit(state.db.pool(), &s.username, "model.stop", &line).await;
    if ok {
        return json_ok("Modèle arrêté.", json!({}));
    }
    let msg = if reason.is_empty() { "Échec de l'arrêt du modèle." } else { reason.as_str() };
    (if uncertain { StatusCode::ACCEPTED } else { StatusCode::SERVICE_UNAVAILABLE }, Json(json!({"ok": false, "error": msg, "uncertain": uncertain}))).into_response()
}

/// The media launches' shared answer: audit, the infra alert on a failure.
async fn media_launch_answer(state: &AppState, who: &str, audit: (&str, String, String), alert: (&str, String), failure: String, ok: bool) -> Response {
    let pool = state.db.pool();
    crate::sessions::log_audit(pool, who, audit.0, if ok { &audit.1 } else { &audit.2 }).await;
    if !ok {
        crate::mailer::infra_alert(pool, alert.0, &alert.1).await;
    }
    (if ok { StatusCode::OK } else { StatusCode::SERVICE_UNAVAILABLE }, Json(json!({"ok": ok, "error": (!ok).then_some(failure)}))).into_response()
}

/// POST /admin/ocr/catalog/launch - recreate the OCR container with a catalog model.
pub async fn admin_ocr_launch(State(state): State<AppState>, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    let (s, form) = match admin_form(&state, &headers, &body, "/admin/ocr/catalog/launch").await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let name = field(&form, "ocr_name");
    let cfg: Option<(String, Option<String>)> = sqlx::query_as("SELECT hf_model_id, vllm_args FROM ocr_configs WHERE name=?").bind(&name).fetch_optional(state.db.pool()).await.ok().flatten();
    let Some((hf_id, args)) = cfg else {
        return (StatusCode::NOT_FOUND, Json(json!({"ok": false, "error": "Modèle OCR introuvable."}))).into_response();
    };
    if let Some(err) = crate::chat::tools::media::mem_guard("ocr") {
        return (StatusCode::INSUFFICIENT_STORAGE, Json(json!({"ok": false, "error": err}))).into_response();
    }
    let (ok, detail) = crate::launches::launch_media("ocr", json!({"hf_model_id": hf_id, "vllm_args": args.unwrap_or_default()}), 90).await;
    media_launch_answer(
        &state,
        &s.username,
        ("ocr.launch", format!("lancement OCR {hf_id}"), format!("échec du lancement OCR : {detail}")),
        ("OCR launch failed", format!("{hf_id}: {detail}")),
        format!("Échec de la relance OCR : {detail}"),
        ok,
    )
    .await
}

/// POST /admin/voice/catalog/launch - recreate the voice container with a catalog variant.
pub async fn admin_voice_launch(State(state): State<AppState>, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    let (s, form) = match admin_form(&state, &headers, &body, "/admin/voice/catalog/launch").await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let name = field(&form, "voice_name");
    let cfg: Option<String> = sqlx::query_scalar("SELECT repo_id FROM voice_configs WHERE name=?").bind(&name).fetch_optional(state.db.pool()).await.ok().flatten();
    let Some(repo_id) = cfg else {
        return json_error("Modèle voix introuvable.", StatusCode::NOT_FOUND);
    };
    if let Some(err) = crate::chat::tools::media::mem_guard("voice") {
        return json_error(&err, StatusCode::INSUFFICIENT_STORAGE);
    }
    let (ok, detail) = crate::launches::launch_media("voice", json!({"repo_id": repo_id}), 90).await;
    let pool = state.db.pool();
    crate::sessions::log_audit(pool, &s.username, "voice.launch", &if ok { format!("relance voix {repo_id}") } else { format!("échec relance voix : {detail}") }).await;
    if !ok {
        crate::mailer::infra_alert(pool, "Voice model launch failed", &format!("{name}: {detail}")).await;
        return json_error(&format!("Échec de la relance voix : {detail}"), StatusCode::SERVICE_UNAVAILABLE);
    }
    json_ok(&format!("Relance voix avec {name} en cours…"), json!({}))
}

/// POST /admin/image/launch - recreate the image container with an allowed model.
pub async fn admin_image_launch(State(state): State<AppState>, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    let (s, form) = match admin_form(&state, &headers, &body, "/admin/image/launch").await {
        Ok(v) => v,
        Err(r) => return r,
    };
    // The catalog decides, not a constant: FLUX was the only entry on
    // 2026-11-17, and a second model could not be launched at all.
    let model_id = field(&form, "model_id");
    let Some(row) = crate::image_catalog::find(state.db.pool(), &model_id).await else {
        return (StatusCode::BAD_REQUEST, Json(json!({"ok": false, "error": "Modèle image inconnu."}))).into_response();
    };
    if let Some(err) = crate::chat::tools::media::mem_guard("image") {
        return (StatusCode::INSUFFICIENT_STORAGE, Json(json!({"ok": false, "error": err}))).into_response();
    }
    let (ok, detail) = crate::launches::launch_media("image", json!({"model_id": row.hf_model_id, "slug": row.slug, "name": row.name, "steps": row.steps, "guidance": row.guidance}), 180).await;
    media_launch_answer(
        &state,
        &s.username,
        ("image.launch", format!("lancement image {model_id}"), format!("échec du lancement image : {detail}")),
        ("Image model launch failed", format!("{model_id}: {detail}")),
        format!("Échec de la relance image : {detail}"),
        ok,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(pairs: &[(&str, &str)]) -> std::collections::HashMap<String, String> {
        pairs.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect()
    }

    #[test]
    fn a_reference_price_is_optional_positive_and_bounded() {
        // Absent: the caller leaves the stored price untouched.
        assert_eq!(form_price(&form(&[]), "price_input"), Ok(None));
        // Empty: back to the global rate.
        assert_eq!(form_price(&form(&[("price_input", "  ")]), "price_input"), Ok(Some(None)));
        // French decimal comma accepted; zero is a legitimate reference (free).
        assert_eq!(form_price(&form(&[("price_input", "0,30")]), "price_input"), Ok(Some(Some(0.3))));
        assert_eq!(form_price(&form(&[("price_input", "0")]), "price_input"), Ok(Some(Some(0.0))));
        // Refused: negative, non-numeric, non-finite, absurd.
        for bad in ["-1", "abc", "inf", "NaN", "1e9"] {
            assert_eq!(form_price(&form(&[("price_input", bad)]), "price_input"), Err(()), "{bad}");
        }
    }

    #[test]
    fn the_audit_note_names_every_rate() {
        assert_eq!(
            price_note(Some(0.3), Some(1.2), Some(0.03), Some(0.36)),
            " — tarif entrée 0.3, sortie 1.2, cache lecture 0.03, écriture 0.36 (par million de tokens)"
        );
        assert_eq!(
            price_note(None, Some(1.0), None, None),
            " — tarif entrée défaut, sortie 1, cache lecture défaut, écriture défaut (par million de tokens)"
        );
    }
}
