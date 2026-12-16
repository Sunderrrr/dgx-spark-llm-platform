//! Per-model reference prices for the leaderboard's computed cost.
//!
//! LiteLLM's cost fields are the token-budget unit (one per token), so
//! « ce que ça aurait coûté » is computed in the portal from SpendLogs tokens
//! and the rates loaded here (Admin → Models, over the Admin → Config default).
//! Cache tokens are priced like LiteLLM's custom pricing does: regular input,
//! cache reads and cache creations have their own per-million rates.

use std::collections::HashMap;

use serde_json::Value;

use crate::db::Database;

/// Effective per-million rates of one row: input, output, cache read and cache
/// creation. The cache rates keep cached prompts from being billed at the full
/// input rate on a commercial API's tariff.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rates {
    input: f64,
    output: f64,
    cache_read: f64,
    cache_creation: f64,
}

/// Rates explicitly set on a catalog model; `None` means « not set ».
#[derive(Clone, Copy, Default)]
struct ModelRates {
    input: Option<f64>,
    output: Option<f64>,
    cache_read: Option<f64>,
    cache_creation: Option<f64>,
}

impl ModelRates {
    /// A model's effective rates: its own value, else the global default. A
    /// model priced by hand keeps its own input rate for cache tokens unless it
    /// names cache rates too, rather than borrowing the default scale's cache
    /// price.
    fn effective(&self, default: Rates) -> Rates {
        Rates {
            input: self.input.unwrap_or(default.input),
            output: self.output.unwrap_or(default.output),
            cache_read: self.cache_read.unwrap_or(self.input.unwrap_or(default.cache_read)),
            cache_creation: self.cache_creation.unwrap_or(self.input.unwrap_or(default.cache_creation)),
        }
    }
}

/// Per-model reference prices (Admin → Models) layered over the global rate.
///
/// LiteLLM's own cost fields are the token-budget unit (1 per token), not money,
/// so the leaderboard's « ce que ça aurait coûté » is computed here. A row is
/// priced on the model LiteLLM actually called (`LiteLLM_SpendLogs.model`), so
/// an `auto-model` request follows the served model's price; a model with no
/// price keeps the global rate.
pub(super) struct PriceBook {
    default: Rates,
    models: HashMap<String, ModelRates>,
    /// LiteLLM upstream model name → catalog name (ds4 answers as `deepseek-chat`).
    /// A key shared by several catalog rows is removed: the upstream alone cannot
    /// tell them apart, so pricing must come from the model group instead.
    upstreams: HashMap<String, String>,
}

/// One catalog row read for `PriceBook`: (name, engine, input price, output
/// price, cache-read price, cache-creation price).
type CatalogPriceRow = (String, Option<String>, Option<f64>, Option<f64>, Option<f64>, Option<f64>);

impl PriceBook {
    pub(super) async fn load(db: &Database, price: &Value) -> Self {
        let input = price["input"].as_f64().unwrap_or(2.5);
        let output = price["output"].as_f64().unwrap_or(10.0);
        let default = Rates {
            input,
            output,
            cache_read: price["cache_read"].as_f64().unwrap_or(input),
            cache_creation: price["cache_creation"].as_f64().unwrap_or(input),
        };
        // A failed read (older schema, locked database) means « no per-model
        // price », never an empty ranking: callers fall back to the global rate.
        let rows: Vec<CatalogPriceRow> = sqlx::query_as(
            "SELECT name, engine, CAST(price_input AS REAL), CAST(price_output AS REAL), \
             CAST(price_cache_read AS REAL), CAST(price_cache_creation AS REAL) FROM model_configs",
        )
        .fetch_all(db.pool())
        .await
        .unwrap_or_default();
        Self::from_rows(default, rows)
    }

    fn from_rows(default: Rates, rows: Vec<CatalogPriceRow>) -> Self {
        let mut book = PriceBook { default, models: HashMap::new(), upstreams: HashMap::new() };
        let clean = |v: Option<f64>| v.filter(|v| v.is_finite() && *v >= 0.0);
        // `ds4` maps every catalog entry to `deepseek-chat`. With two such rows
        // the upstream alone cannot say which tariff applies; drop the ambiguous
        // key instead of letting the last row price the other's traffic, and
        // let the model group resolve directly addressed requests.
        let mut upstream_rows: HashMap<String, u8> = HashMap::new();
        for (name, engine, pin, pout, cread, cwrite) in rows {
            let engine = engine.filter(|e| !e.is_empty()).unwrap_or_else(|| "vllm".into());
            let upstream = crate::litellm_models::upstream(&name, &engine);
            let seen = upstream_rows.entry(upstream.clone()).or_insert(0);
            *seen = seen.saturating_add(1);
            if *seen == 1 {
                book.upstreams.insert(upstream, name.clone());
            } else {
                book.upstreams.remove(&upstream);
            }
            let rates = ModelRates {
                input: clean(pin),
                output: clean(pout),
                cache_read: clean(cread),
                cache_creation: clean(cwrite),
            };
            if rates.input.is_some() || rates.output.is_some() || rates.cache_read.is_some() || rates.cache_creation.is_some() {
                book.models.insert(name, rates);
            }
        }
        book
    }

    /// Effective rates for one SpendLogs row: the actual model (provider prefix
    /// stripped), then the model group.
    fn rates(&self, model: Option<&str>, group: Option<&str>) -> Rates {
        let mut candidates: Vec<&str> = Vec::new();
        if let Some(m) = model.filter(|m| !m.is_empty()) {
            candidates.push(m);
            if let Some((_, tail)) = m.split_once('/') {
                candidates.push(tail);
            }
        }
        if let Some(g) = group.filter(|g| !g.is_empty()) {
            candidates.push(g);
        }
        for c in candidates {
            if let Some(m) = self.models.get(c) {
                return m.effective(self.default);
            }
            if let Some(name) = self.upstreams.get(c) {
                return match self.models.get(name) {
                    Some(m) => m.effective(self.default),
                    // A catalog model without its own price must not fall through
                    // to a later candidate: the group could name another model.
                    None => self.default,
                };
            }
        }
        self.default
    }

    /// Raw cost of one row, or of a group of rows whose regular input was
    /// clamped per row before summing, before the cents rounding applied to a
    /// total.
    ///
    /// All our routes are OpenAI-compatible (`openai/`, `hosted_vllm/`):
    /// `prompt_tokens` already includes cache-read and cache-creation tokens, as
    /// LiteLLM's custom-pricing helper assumes. `regular` is what remains
    /// (`max(prompt - cached - creation, 0)`, computed per SpendLogs row in SQL
    /// so one malformed row cannot reduce another row's billable input) and is
    /// billed at the input rate.
    pub(super) fn raw_cost(&self, regular: i64, completion: i64, cache_read: i64, cache_creation: i64, model: Option<&str>, group: Option<&str>) -> f64 {
        let r = self.rates(model, group);
        let regular = regular.max(0) as f64;
        let read = cache_read.max(0) as f64;
        let created = cache_creation.max(0) as f64;
        regular / 1e6 * r.input
            + read / 1e6 * r.cache_read
            + created / 1e6 * r.cache_creation
            + completion.max(0) as f64 / 1e6 * r.output
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rates(input: f64, output: f64, cache_read: f64, cache_creation: f64) -> Rates {
        Rates { input, output, cache_read, cache_creation }
    }

    fn book(default: Rates, priced: &[(&str, Option<f64>, Option<f64>, Option<f64>, Option<f64>)]) -> PriceBook {
        let mut models = HashMap::new();
        for (name, pin, pout, cread, cwrite) in priced {
            models.insert(
                (*name).to_string(),
                ModelRates { input: *pin, output: *pout, cache_read: *cread, cache_creation: *cwrite },
            );
        }
        PriceBook { default, models, upstreams: HashMap::new() }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-12
    }

    #[test]
    fn a_model_without_a_price_keeps_the_global_rate() {
        let d = rates(2.5, 10.0, 0.25, 5.0);
        let b = book(d, &[]);
        assert_eq!(b.rates(Some("openai/llama"), Some("llama")), d);
    }

    #[test]
    fn a_model_price_follows_the_actual_model_behind_an_alias() {
        // Rows are grouped by their public model_group (`auto-model`), but the
        // price must follow the model LiteLLM really called. No cache price is
        // set: cache tokens keep that model's input price, not the global cache
        // scale.
        let d = rates(2.5, 10.0, 0.25, 5.0);
        let b = book(
            d,
            &[
                ("qwen4", Some(0.3), Some(1.2), None, None),
                ("qwen38", Some(0.5), Some(2.0), Some(0.05), Some(0.6)),
            ],
        );
        assert_eq!(b.rates(Some("openai/qwen4"), Some("auto-model")), rates(0.3, 1.2, 0.3, 0.3));
        assert_eq!(b.rates(Some("openai/qwen38"), Some("auto-model")), rates(0.5, 2.0, 0.05, 0.6));
        assert!(close(b.raw_cost(1_000_000, 1_000_000, 0, 0, Some("openai/qwen4"), Some("auto-model")), 1.5));
    }

    #[test]
    fn cache_rates_price_regular_cached_and_created_tokens_separately() {
        let d = rates(2.5, 10.0, 0.25, 5.0);
        let b = book(d, &[("qwen4", Some(2.5), Some(10.0), Some(0.25), Some(5.0))]);
        // prompt 400k includes 200k cached and 50k created, so SQL sums 150k
        // regular input; 150k*2.5 + 200k*0.25 + 50k*5 + 100k*10, per million.
        let c = b.raw_cost(150_000, 100_000, 200_000, 50_000, Some("openai/qwen4"), Some("auto-model"));
        assert!(close(c, 0.375 + 0.05 + 0.25 + 1.0), "{c}");
        // Without cache tokens the same regular input is billed at the input rate.
        assert!(close(b.raw_cost(400_000, 0, 0, 0, Some("openai/qwen4"), None), 1.0));
        // A row whose cached count exceeds its own prompt contributes regular 0
        // (clamped per row in SQL); its cache tokens are still priced.
        assert!(close(b.raw_cost(0, 0, 1_000, 0, Some("openai/qwen4"), None), 1_000.0 * 0.25 / 1e6));
    }

    #[test]
    fn a_partial_price_falls_back_to_the_default_on_the_missing_side() {
        let d = rates(2.5, 10.0, 0.25, 5.0);
        let b = book(d, &[("m", None, Some(4.0), None, None)]);
        // No own input price: cache rates come from the global cache defaults.
        assert_eq!(b.rates(Some("openai/m"), None), rates(2.5, 4.0, 0.25, 5.0));
    }

    #[test]
    fn a_hand_priced_model_keeps_its_input_rate_for_cache_unless_set() {
        let d = rates(2.5, 10.0, 0.25, 5.0);
        let b = book(d, &[("m", Some(5.0), None, None, None)]);
        assert_eq!(b.rates(Some("openai/m"), None), rates(5.0, 10.0, 5.0, 5.0));
    }

    #[test]
    fn a_ds4_alias_resolves_to_its_catalog_entry() {
        // ds4 answers under `deepseek-chat` while the catalog names it otherwise.
        let d = rates(2.5, 10.0, 0.25, 5.0);
        let mut b = book(d, &[("deepseek-v4", Some(1.0), Some(2.0), None, None)]);
        b.upstreams.insert("deepseek-chat".into(), "deepseek-v4".into());
        assert_eq!(b.rates(Some("openai/deepseek-chat"), Some("deepseek-v4")), rates(1.0, 2.0, 1.0, 1.0));
    }

    #[test]
    fn an_unpriced_catalog_model_does_not_borrow_another_models_price() {
        // qwen38 is a catalog model with no price; its group could name another
        // (priced) model, which must not leak onto it.
        let d = rates(2.5, 10.0, 0.25, 5.0);
        let mut b = book(d, &[("qwen4", Some(9.0), Some(9.0), None, None)]);
        b.upstreams.insert("qwen38".into(), "qwen38".into());
        assert_eq!(b.rates(Some("openai/qwen38"), Some("qwen4")), d);
    }

    #[test]
    fn two_ds4_models_do_not_borrow_each_others_price() {
        // Both ds4 rows answer as `deepseek-chat`: the upstream alone cannot
        // tell them apart, so the ambiguous key is dropped. A directly addressed
        // model still resolves through its group; an alias that names neither
        // keeps the default instead of taking whichever row came last.
        let d = rates(2.5, 10.0, 0.25, 5.0);
        let b = PriceBook::from_rows(
            d,
            vec![
                ("ds4-a".into(), Some("ds4".into()), Some(1.0), Some(2.0), None, None),
                ("ds4-b".into(), Some("ds4".into()), Some(5.0), Some(6.0), None, None),
            ],
        );
        assert!(!b.upstreams.contains_key("deepseek-chat"));
        assert_eq!(b.rates(Some("openai/deepseek-chat"), Some("auto-model")), d);
        assert_eq!(b.rates(Some("openai/deepseek-chat"), Some("ds4-b")), rates(5.0, 6.0, 5.0, 5.0));
    }

    #[tokio::test]
    async fn price_book_reads_the_catalog_and_maps_the_engines() {
        let dir = std::env::temp_dir().join(format!("portal-ranking-book-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db = Database::new(&format!("sqlite:{}/t.db", dir.display())).await.unwrap();
        for (name, engine, pin, pout, cread, cwrite) in [
            ("qwen4", "llamacpp", Some(0.3), Some(1.2), Some(0.03), Some(0.3)),
            ("deepseek-v4", "ds4", Some(1.0), Some(2.0), None, None),
            ("qwen38", "vllm", Some(0.5), None, None, None),
            ("cache-only", "vllm", None, None, Some(0.1), None),
        ] {
            sqlx::query(
                "INSERT INTO model_configs (name, hf_model_id, engine, added_at, price_input, price_output, \
                 price_cache_read, price_cache_creation) VALUES (?, 'x', ?, '2026-01-01T00:00:00', ?, ?, ?, ?)",
            )
            .bind(name)
            .bind(engine)
            .bind(pin)
            .bind(pout)
            .bind(cread)
            .bind(cwrite)
            .execute(db.pool())
            .await
            .unwrap();
        }
        let price = json!({"input": 2.5, "output": 10.0, "cache_read": 0.25, "cache_creation": 5.0, "currency": "USD"});
        let b = PriceBook::load(&db, &price).await;
        // A priced model: all four rates come from the catalog, whatever the alias.
        assert_eq!(b.rates(Some("openai/qwen4"), Some("auto-model")), rates(0.3, 1.2, 0.03, 0.3));
        // 1M prompt (500k cached → 500k regular), 1M completion:
        // 500k*0.3 + 500k*0.03 + 1M*1.2.
        assert!(close(b.raw_cost(500_000, 1_000_000, 500_000, 0, Some("openai/qwen4"), Some("auto-model")), 1.365));
        // ds4 is called as `deepseek-chat`: its catalog price still applies,
        // with cache falling back to its own input rate.
        assert_eq!(b.rates(Some("openai/deepseek-chat"), Some("deepseek-v4")), rates(1.0, 2.0, 1.0, 1.0));
        // Only the output price is set: the other sides keep the global rates.
        assert_eq!(b.rates(Some("openai/qwen38"), Some("auto-model")), rates(0.5, 10.0, 0.5, 0.5));
        // Cache-only row: it has a price of its own; input/output stay global,
        // and creation falls back to the global cache rate.
        assert_eq!(b.rates(Some("openai/cache-only"), None), rates(2.5, 10.0, 0.1, 5.0));
        // Unknown / historical model: the global rate.
        assert_eq!(b.rates(Some("openai/old-model"), Some("old-model")), rates(2.5, 10.0, 0.25, 5.0));
        // A payload without cache rates (older backend) keeps cache at the input rate.
        let legacy = PriceBook::load(&db, &json!({"input": 2.5, "output": 10.0, "currency": "USD"})).await;
        assert_eq!(legacy.rates(Some("openai/old-model"), None), rates(2.5, 10.0, 2.5, 2.5));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
