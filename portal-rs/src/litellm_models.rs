//! A catalog model's route in LiteLLM (litellm_client.py): created or
//! refreshed when the admin adds or edits it, removed with it. The context
//! advertised to clients comes from the engine args (health::ctx_split).
use serde_json::{json, Value};
use std::time::Duration;

use crate::health::model_sees;

fn base() -> String {
    crate::probes::litellm_url().trim_end_matches('/').to_string()
}

fn master_key() -> String {
    std::env::var("LITELLM_MASTER_KEY").unwrap_or_default()
}

/// `config.VLLM_API_BASE`: where LiteLLM reaches the served engine.
fn engine_base() -> String {
    std::env::var("VLLM_API_BASE").unwrap_or_else(|_| "http://host.docker.internal:8000/v1".into())
}

async fn post(path: &str, body: &Value, secs: u64) -> Option<reqwest::Response> {
    crate::sidecars::http().post(format!("{}{path}", base())).bearer_auth(master_key()).json(body).timeout(Duration::from_secs(secs)).send().await.ok()
}

/// `_litellm_model_entry(name)`: (id, full entry) of the route of that name.
async fn entry(name: &str) -> (Option<String>, Option<Value>) {
    let got = async {
        let r = crate::sidecars::http().get(format!("{}/model/info", base())).bearer_auth(master_key()).timeout(Duration::from_secs(5)).send().await.ok()?;
        r.json::<Value>().await.ok()
    }
    .await;
    for m in got.as_ref().and_then(|v| v.get("data")).and_then(Value::as_array).into_iter().flatten() {
        if m.get("model_name").and_then(Value::as_str) == Some(name) {
            let id = m.get("model_info").and_then(|i| i.get("id")).and_then(|v| v.as_str().map(str::to_string).or_else(|| (!v.is_null()).then(|| v.to_string())));
            return (id, Some(m.clone()));
        }
    }
    (None, None)
}

/// `_restore_model(entry)`: put a route back as it was (best effort).
async fn restore(entry: &Value) -> bool {
    let mut info = entry.get("model_info").and_then(Value::as_object).cloned().unwrap_or_default();
    info.remove("id");
    info.remove("db_model");
    let body = json!({
        "model_name": entry.get("model_name"),
        "litellm_params": entry.get("litellm_params").filter(|v| crate::keys::truthy(v)).cloned().unwrap_or_else(|| json!({})),
        "model_info": info,
    });
    post("/model/new", &body, 8).await.is_some_and(|r| r.status().as_u16() < 300)
}

/// `_model_upstream(name, engine)`: ds4 is asked for its non-thinking mode.
/// Public to the crate: the ranking's per-model prices resolve a SpendLogs
/// `model` back to its catalog entry through this same mapping.
pub(crate) fn upstream(name: &str, engine: &str) -> String {
    if engine == "ds4" { "deepseek-chat".into() } else { name.to_string() }
}

/// The engine's own token, when it needs one. Edge0 (edge0-strata) refuses to
/// listen beyond loopback without `--api-key-file`, so its route cannot use the
/// placeholder the other engines accept.
fn engine_api_key(engine: &str) -> String {
    if engine != "edge0" {
        return "dummy".into();
    }
    let path = std::env::var("EDGE0_KEY_FILE").unwrap_or_else(|_| "/etc/edge0/api-key".into());
    std::fs::read_to_string(path).map(|s| s.trim().to_string()).unwrap_or_else(|_| "dummy".into())
}

/// `_litellm_upsert`: (re)create the route `public_name` → `upstream` on the
/// engine; the previous entry is put back when the creation is refused.
async fn upsert(public_name: &str, upstream: &str, max_input: i64, max_output: i64, api_key: &str, kwargs: Option<serde_json::Value>, caps: &EngineCaps) -> bool {
    if master_key().is_empty() {
        return false;
    }
    // The template kwargs are only present when the LAUNCH set some: the app
    // decides its reasoning level per request, the platform must not pin it
    // (operator, 2026-11-24). A model launched without --chat-template-kwargs keeps
    // its template's own default, and an absent key is not an empty one.
    let mut params = json!({
        "model": format!("openai/{upstream}"),
        "api_base": engine_base(),
        "api_key": api_key,
        "input_cost_per_token": 1,
        "output_cost_per_token": 1,
        // Cache tokens are budget tokens too: one unit per cache-read /
        // cache-creation token, like input and output. LiteLLM's custom
        // pricing defaults them to the input cost; write them explicitly so
        // its "cache costs default to 0" warning stops and /model/info shows
        // the real unit. The portal's manual reference prices are separate.
        "cache_read_input_token_cost": 1,
        "cache_creation_input_token_cost": 1,
    });
    if let Some(k) = kwargs {
        params["chat_template_kwargs"] = k.clone();
        // The same, for the Anthropic endpoint, which only forwards extra_body.
        params["extra_body"] = json!({"chat_template_kwargs": k});
    }
    let body = json!({
        "model_name": public_name,
        "litellm_params": params,
        "model_info": model_info(max_input, max_output, caps),
    });
    let (existing, before) = entry(public_name).await;
    if let Some(id) = &existing {
        let _ = post("/model/delete", &json!({"id": id}), 5).await;
    }
    let Some(r) = post("/model/new", &body, 8).await else { return false };
    if r.status().as_u16() < 300 {
        return true;
    }
    if let (Some(_), Some(prev)) = (existing, before) {
        let restored = restore(&prev).await;
        eprintln!(
            "LiteLLM: creation of « {public_name} » refused (HTTP {}) — previous entry {}",
            r.status().as_u16(),
            if restored { "restored" } else { "LOST" }
        );
    }
    false
}

/// The `model_info` LiteLLM advertises to clients. Capabilities must be the
/// engine's own: an app greys out its thinking control when `supports_reasoning`
/// is absent, hides its image control when `supports_vision` is absent, and
/// sends a level this template may reject when the list is wider than reality
/// (measured 2026-11-25: `high` → 400). `supports_vision` comes from the launch
/// args through the same `model_sees` rule the playground's image control uses.
fn model_info(max_input: i64, max_output: i64, caps: &EngineCaps) -> Value {
    json!({
        "mode": "chat",
        "supports_function_calling": true,
        "supports_vision": caps.vision,
        // Repeated here because LiteLLM's registration warning reads the
        // cache pricing from model_info (probe on 1.113.5: both places
        // persist, pricing_overrides lists all four rates).
        "cache_read_input_token_cost": 1,
        "cache_creation_input_token_cost": 1,
        "supports_reasoning": caps.reasoning,
        "reasoning_effort_levels": caps.levels.clone(),
        "supports_none_reasoning_effort": caps.levels.iter().any(|l| l == "none"),
        "supports_minimal_reasoning_effort": caps.levels.iter().any(|l| l == "minimal"),
        "supports_low_reasoning_effort": caps.levels.iter().any(|l| l == "low"),
        "supports_high_reasoning_effort": caps.levels.iter().any(|l| l == "high"),
        "supports_xhigh_reasoning_effort": caps.levels.iter().any(|l| l == "xhigh"),
        "supports_max_reasoning_effort": caps.levels.iter().any(|l| l == "max"),
        "max_input_tokens": max_input,
        "max_output_tokens": max_output,
    })
}

/// Does an existing LiteLLM entry advertise the capabilities the running
/// engine reports? Missing or stale fields are stale, never "probably true".
/// Vision alone is not enough: a route registered while the engine was still
/// loading (launch registers before `/props` exists) kept `supports_reasoning:
/// false` and empty levels after the model was ready, greying out Reasoning on
/// the named route while `auto-model` was right.
fn caps_match(entry: Option<&Value>, caps: &EngineCaps) -> bool {
    let Some(info) = entry.and_then(|m| m.get("model_info")) else { return false };
    if info.get("supports_vision").and_then(Value::as_bool) != Some(caps.vision) {
        return false;
    }
    // `/props` unreadable (engine starting, or control plane frozen during a
    // long prefill): reasoning/levels are UNKNOWN, not "absent". Judge only the
    // vision capability that comes from the launch args, so a failed probe never
    // deletes/degrades a healthy route.
    if !caps.props_known {
        return true;
    }
    let same_levels = match info.get("reasoning_effort_levels").and_then(Value::as_array) {
        Some(a) => a.iter().filter_map(Value::as_str).eq(caps.levels.iter().map(String::as_str)),
        None => caps.levels.is_empty(),
    };
    info.get("supports_reasoning").and_then(Value::as_bool) == Some(caps.reasoning) && same_levels
}

/// Does `auto-model` already point at this engine model with the expected
/// capabilities? Used by the startup refresh to leave healthy routes alone.
fn auto_points_to(entry: Option<&Value>, name: &str, engine: &str, caps: &EngineCaps) -> bool {
    let want = format!("openai/{}", upstream(name, engine));
    let target = entry
        .and_then(|m| m.get("litellm_params"))
        .and_then(|p| p.get("model"))
        .and_then(Value::as_str);
    target == Some(want.as_str()) && caps_match(entry, caps)
}

/// The virtual chat alias, normalized once for every reader: trimmed and
/// falling back to `auto-model` when unset or blank.
pub(crate) fn auto_model_name() -> String {
    std::env::var("AUTO_MODEL_NAME").ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).unwrap_or_else(|| "auto-model".into())
}

/// The chat aliases the gateway advertises. `auto-model` is the virtual alias
/// clients wire once; `custom/auto-model` is the same alias under the provider
/// prefix that OpenAI-compatible clients such as Decepticon add to
/// `CUSTOM_OPENAI_MODEL=auto-model`. Both must follow the running chat model.
fn chat_aliases_for(auto: &str) -> Vec<String> {
    let auto = auto.trim();
    if auto.is_empty() {
        return Vec::new();
    }
    let mut aliases = vec![auto.to_string()];
    if !auto.starts_with("custom/") {
        aliases.push(format!("custom/{auto}"));
    }
    aliases
}

pub(crate) fn chat_aliases() -> Vec<String> {
    chat_aliases_for(&auto_model_name())
}

/// Register the model if LiteLLM does not know it yet (or advertises a stale
/// `supports_vision`), and make sure the chat alias still designates it. Called
/// once the engine reports the model running, so "a new model answers in the
/// chat and through the API" holds even when the registration at launch time
/// was lost.
pub async fn ensure_served(name: &str, args: &str, engine: &str) -> bool {
    let caps = engine_caps(args, engine).await;
    let (_, existing) = entry(name).await;
    if (existing.is_none() || !caps_match(existing.as_ref(), &caps)) && !register_with_caps(name, args, engine, &caps).await {
        return false;
    }
    point_auto_model_with_caps(name, args, engine, &caps).await
}

/// The `--chat-template-kwargs` a model was launched with, if any. LiteLLM must
/// forward the SAME kwargs, otherwise the API and the playground behave
/// differently for one model (a thinking template that needs `reasoning_effort`
/// ignores `enable_thinking`, and every API client gets an empty answer at a
/// small max_tokens — 2026-11-23).
fn template_kwargs(args: &str) -> Option<serde_json::Value> {
    let tokens: Vec<&str> = args.split_whitespace().collect();
    let i = tokens.iter().position(|t| *t == "--chat-template-kwargs")?;
    let raw = tokens.get(i + 1)?;
    serde_json::from_str(raw).ok()
}

/// `_register_litellm_model(name, vllm_args, engine)`.
/// What the running engine can do, read from its own `/props` instead of guessed.
///
/// `chat_template_caps` is the engine TELLING us, for the template it actually
/// loaded, whether an effort is accepted and which levels are. Advertising a
/// superset breaks clients: on 2026-11-25 the registration announced seven
/// levels while this model's template accepts three, so any app sending `high`
/// got `reasoning_effort "high" is not supported by the chat template`.
#[derive(Default, Debug, PartialEq, Eq)]
struct EngineCaps {
    vision: bool,
    reasoning: bool,
    levels: Vec<String>,
    /// `/props` answered with `chat_template_caps`: reasoning/levels are known.
    /// False when the probe failed or the engine is too old to publish caps.
    props_known: bool,
}

/// `chat_template_caps` from the engine's `/props`; all capabilities come from
/// the launch args and the template it actually loaded, never guessed.
fn engine_caps_from(args: &str, engine: &str, props: Option<&Value>) -> EngineCaps {
    let vision = model_sees(args, engine);
    let Some(v) = props else { return EngineCaps { vision, ..Default::default() } };
    let Some(caps) = v.get("chat_template_caps") else { return EngineCaps { vision, ..Default::default() } };
    let levels: Vec<String> = caps
        .get("reasoning_effort_levels")
        .and_then(|l| l.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let effort_ok = caps.get("supports_reasoning_effort").and_then(|b| b.as_bool()) == Some(true);
    let preserve = caps.get("supports_preserve_reasoning").and_then(|b| b.as_bool()) == Some(true);
    EngineCaps {
        vision,
        // A template that preserves reasoning or accepts an effort produces
        // `reasoning_content`; one that does neither never will.
        reasoning: effort_ok || preserve || !levels.is_empty(),
        levels,
        props_known: true,
    }
}

async fn fetch_props() -> Option<Value> {
    let base = std::env::var("VLLM_API_URL").unwrap_or_else(|_| "http://172.19.0.1:8000/v1".into());
    let root = base.trim_end_matches('/').trim_end_matches("/v1");
    let resp = crate::sidecars::http().get(format!("{root}/props")).timeout(std::time::Duration::from_secs(3)).send().await.ok()?;
    resp.json::<serde_json::Value>().await.ok()
}

async fn engine_caps(args: &str, engine: &str) -> EngineCaps {
    engine_caps_from(args, engine, fetch_props().await.as_ref())
}


pub async fn register(name: &str, args: &str, engine: &str) -> bool {
    let caps = engine_caps(args, engine).await;
    register_with_caps(name, args, engine, &caps).await
}

/// `upsert` with a capability snapshot already read: the refresh paths call
/// `/props` once and share the answer between the stale check, the named route
/// and `auto-model` (no second/third probe, no client rebuild).
async fn register_with_caps(name: &str, args: &str, engine: &str, caps: &EngineCaps) -> bool {
    let (max_input, max_output) = crate::health::ctx_split(args, engine);
    // Whatever the engine runs with, the API sends — and nothing more: a model
    // launched without --chat-template-kwargs keeps its template's default, so the
    // CLIENT chooses its reasoning level.
    let kwargs = template_kwargs(args);
    upsert(name, &upstream(name, engine), max_input, max_output, &engine_api_key(engine), kwargs, caps).await
}

/// Where LiteLLM reaches the decision engine: its own port, never :8000.
fn decisions_base() -> String {
    std::env::var("DECISIONS_API_BASE").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "http://172.19.0.1:8002/v1".into())
}

/// `_register_decision_model`: the route LiteLLM serves on `/v1/systemone`.
///
/// `mode: "decisions"` is what makes the proxy answer it on the decision routes
/// instead of the chat ones; the provider is `hosted_vllm`, the only
/// self-hosted decision provider LiteLLM has, and its transport IS the System
/// One API (`POST {api_base}/v1/systemone`) that llama.cpp implements for Clef.
/// Costs are stamped at 1 like the chat models: the platform bills tokens, not
/// a vendor price. No `chat_template_kwargs` here — there is no chat template.
pub async fn register_decisions(name: &str) -> bool {
    if master_key().is_empty() {
        return false;
    }
    let body = json!({
        "model_name": name,
        "litellm_params": {
            "model": format!("hosted_vllm/{name}"),
            "api_base": decisions_base(),
            "api_key": "dummy",
            "input_cost_per_token": 1,
            "output_cost_per_token": 1,
            "cache_read_input_token_cost": 1,
            "cache_creation_input_token_cost": 1,
        },
        "model_info": {
            "mode": "decisions",
            "cache_read_input_token_cost": 1,
            "cache_creation_input_token_cost": 1,
        },
    });
    let (existing, before) = entry(name).await;
    if let Some(id) = &existing {
        let _ = post("/model/delete", &json!({"id": id}), 5).await;
    }
    let Some(r) = post("/model/new", &body, 8).await else { return false };
    if r.status().as_u16() < 300 {
        return true;
    }
    if let (Some(_), Some(prev)) = (existing, before) {
        let _ = restore(&prev).await;
    }
    false
}

/// `_unregister_litellm_model(name)`: true when no route of that name is left.
pub async fn unregister(name: &str) -> bool {
    if master_key().is_empty() {
        return false;
    }
    let (Some(id), _) = entry(name).await else { return true };
    post("/model/delete", &json!({"id": id}), 5).await.is_some_and(|r| r.status().as_u16() < 300)
}

/// `_point_auto_model(name, vllm_args, engine)`: the virtual `auto-model`
/// follows the chat model just launched.
/// Whether `name` is the decision model's public name.
///
/// One place for the rule: the alias points at a chat engine, the decision model
/// answers on its own route, and the two must not be confused by a launch.
pub fn is_decision_model(name: &str) -> bool {
    name == crate::decisions::model_name()
}

pub async fn point_auto_model(name: &str, args: &str, engine: &str) -> bool {
    let caps = engine_caps(args, engine).await;
    point_auto_model_with_caps(name, args, engine, &caps).await
}

async fn point_auto_model_with_caps(name: &str, args: &str, engine: &str, caps: &EngineCaps) -> bool {
    // `auto-model` is the CHAT alias: it must never designate the decision
    // model. A decision engine has no chat endpoint (measured: the gateway
    // answers 501 and points at /v1/systemone), so pointing the alias at it
    // would break every client that wired `auto-model` once. The decision model
    // has its own name, registered on its own route.
    if crate::litellm_models::is_decision_model(name) {
        return false;
    }
    let mut ok = true;
    for alias in chat_aliases() {
        if !upsert_alias(&alias, name, args, engine, caps).await {
            ok = false;
        }
    }
    ok
}

async fn upsert_alias(alias: &str, name: &str, args: &str, engine: &str, caps: &EngineCaps) -> bool {
    let (max_input, max_output) = crate::health::ctx_split(args, engine);
    upsert(alias, &upstream(name, engine), max_input, max_output, &engine_api_key(engine), template_kwargs(args), caps).await
}

/// Refresh the LiteLLM routes of the model that is already serving when the
/// portal starts. Registration fixes (a capability such as `supports_vision`)
/// must reach the existing model name and `auto-model` without relaunching the
/// chat model, which would interrupt in-flight generations; healthy routes are
/// left untouched. Best-effort: launches and Admin → Models edits keep them
/// current afterwards.
pub async fn refresh_served_routes(state: &crate::AppState) {
    let running = crate::models::running_models().await;
    let Some(name) = running.first() else { return };
    if is_decision_model(name) {
        return;
    }
    // Two-step exact-name lookup: shared `hf_model_id` rows are ambiguous and
    // must never donate another entry's engine/args to the served model.
    let Some((engine, args)) = state.db.model_config(name).await.ok().flatten() else { return };
    let args = args.unwrap_or_default();
    let engine = engine.filter(|e| !e.is_empty()).unwrap_or_else(|| "vllm".into());
    let (_, served) = entry(name).await;
    let caps = engine_caps(&args, &engine).await;
    if !caps_match(served.as_ref(), &caps) && !register_with_caps(name, &args, &engine, &caps).await {
        eprintln!("LiteLLM: could not refresh the route of « {name} »");
        return;
    }
    let aliases = chat_aliases();
    let mut stale = Vec::new();
    for alias in &aliases {
        let (_, current) = entry(alias).await;
        if !auto_points_to(current.as_ref(), name, &engine, &caps) {
            stale.push(alias.clone());
        }
    }
    // Only touch missing/stale routes: a healthy alias must not be deleted and
    // recreated (a request could land in the DELETE→POST window).
    for alias in stale {
        if !upsert_alias(&alias, name, &args, &engine, &caps).await {
            eprintln!("LiteLLM: could not refresh the route of « {alias} »");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_auto_model_alias_never_designates_the_decision_model() {
        // Both directions matter: the decision model is refused, and an ordinary
        // chat model is not (a guard that refused everything would look green).
        assert!(is_decision_model(&crate::decisions::model_name()));
        assert!(!is_decision_model("qwen38-27b"));
        assert!(!is_decision_model(""));
    }

    #[test]
    fn the_chat_aliases_include_the_custom_provider_spelling() {
        assert_eq!(chat_aliases_for("auto-model"), vec!["auto-model", "custom/auto-model"]);
        assert_eq!(chat_aliases_for("  auto-model  "), vec!["auto-model", "custom/auto-model"]);
        assert_eq!(chat_aliases_for("my-chat"), vec!["my-chat", "custom/my-chat"]);
        // An operator who already names the custom alias must not get a double
        // prefix (`custom/custom/auto-model`).
        assert_eq!(chat_aliases_for("custom/auto-model"), vec!["custom/auto-model"]);
        assert!(chat_aliases_for("  ").is_empty());
    }

    #[test]
    fn registration_advertises_vision_and_refreshes_stale_routes() {
        let mut caps = EngineCaps::default();
        assert_eq!(model_info(196608, 65536, &caps)["supports_vision"], json!(false));
        caps.vision = true;
        assert_eq!(model_info(196608, 65536, &caps)["supports_vision"], json!(true));
        caps.reasoning = true;
        caps.levels = vec!["low".into(), "high".into(), "max".into()];
        caps.props_known = true;
        let info = model_info(196608, 65536, &caps);
        let healthy = json!({
            "litellm_params": {"model": "openai/qwen4"},
            "model_info": info,
        });
        // A route registered before the engine answered /props: vision right,
        // reasoning advertised as absent. It must be refreshed once ready.
        let stale_reasoning = json!({
            "litellm_params": {"model": "openai/qwen4"},
            "model_info": {"supports_vision": true, "supports_reasoning": false, "reasoning_effort_levels": []},
        });
        let stale_vision = json!({
            "litellm_params": {"model": "openai/qwen4"},
            "model_info": {"supports_vision": false, "supports_reasoning": true, "reasoning_effort_levels": ["low", "high", "max"]},
        });
        let stale_levels = json!({
            "litellm_params": {"model": "openai/qwen4"},
            "model_info": {"supports_vision": true, "supports_reasoning": true, "reasoning_effort_levels": ["low", "high", "xhigh"]},
        });
        assert!(caps_match(Some(&healthy), &caps));
        assert!(!caps_match(Some(&stale_reasoning), &caps));
        assert!(!caps_match(Some(&stale_vision), &caps));
        assert!(!caps_match(Some(&stale_levels), &caps));
        assert!(!caps_match(None, &caps));
        // A failed /props probe leaves reasoning/levels unknown: only vision is
        // enforced, so a healthy route is never rewritten with degraded caps.
        let unknown = engine_caps_from("--mmproj p.gguf", "llamacpp", None);
        assert!(!unknown.props_known && unknown.vision);
        assert!(caps_match(Some(&healthy), &unknown));
        assert!(!caps_match(Some(&stale_vision), &unknown));
        assert!(auto_points_to(Some(&healthy), "qwen4", "llamacpp", &unknown));
        assert!(auto_points_to(Some(&healthy), "qwen4", "llamacpp", &caps));
        assert!(!auto_points_to(Some(&healthy), "other", "llamacpp", &caps));
        assert!(!auto_points_to(Some(&stale_reasoning), "qwen4", "llamacpp", &caps));
        assert!(!auto_points_to(None, "qwen4", "llamacpp", &caps));
    }

    #[test]
    fn vision_survives_props_failures() {
        // `/props` unreachable: vision still comes from the launch args.
        let offline = engine_caps_from("--mmproj p.gguf", "llamacpp", None);
        assert!(offline.vision);
        assert!(!offline.reasoning);
        assert!(!offline.props_known);
        assert!(!engine_caps_from("", "llamacpp", None).vision);
        let props = json!({"chat_template_caps": {
            "supports_reasoning_effort": true,
            "reasoning_effort_levels": ["low"],
        }});
        let online = engine_caps_from("--mmproj p.gguf", "llamacpp", Some(&props));
        assert!(online.vision && online.reasoning && online.props_known);
        assert_eq!(online.levels, vec!["low".to_string()]);
    }
}
