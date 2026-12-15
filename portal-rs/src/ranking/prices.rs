//! Per-model reference prices for the leaderboard's computed cost.
//!
//! LiteLLM's cost fields are the token-budget unit (one per token), so
//! « ce que ça aurait coûté » is computed in the portal from SpendLogs tokens
//! and the rates loaded here (Admin → Models, over the Admin → Config default).

use std::collections::HashMap;

use serde_json::Value;

use crate::db::Database;

/// Per-model reference prices (Admin → Models) layered over the global rate.
///
/// LiteLLM's own cost fields are the token-budget unit (1 per token), not money,
/// so the leaderboard's « ce que ça aurait coûté » is computed here. A row is
/// priced on the model LiteLLM actually called (`LiteLLM_SpendLogs.model`), so
/// an `auto-model` request follows the served model's price; a model with no
/// price keeps the global rate. Each side is optional: setting only the output
/// price leaves the input at the default.
pub(super) struct PriceBook {
    default: (f64, f64),
    models: HashMap<String, (Option<f64>, Option<f64>)>,
    /// LiteLLM upstream model name → catalog name (ds4 answers as `deepseek-chat`).
    /// A key shared by several catalog rows is removed: the upstream alone cannot
    /// tell them apart, so pricing must come from the model group instead.
    upstreams: HashMap<String, String>,
}

/// One catalog row read for `PriceBook`: (name, engine, input price, output price).
type CatalogPriceRow = (String, Option<String>, Option<f64>, Option<f64>);

impl PriceBook {
    pub(super) async fn load(db: &Database, price: &Value) -> Self {
        let default = (
            price["input"].as_f64().unwrap_or(2.5),
            price["output"].as_f64().unwrap_or(10.0),
        );
        // A failed read (older schema, locked database) means « no per-model
        // price », never an empty ranking: callers fall back to the global rate.
        let rows: Vec<CatalogPriceRow> = sqlx::query_as(
            "SELECT name, engine, CAST(price_input AS REAL), CAST(price_output AS REAL) FROM model_configs",
        )
        .fetch_all(db.pool())
        .await
        .unwrap_or_default();
        Self::from_rows(default, rows)
    }

    fn from_rows(default: (f64, f64), rows: Vec<CatalogPriceRow>) -> Self {
        let mut book = PriceBook { default, models: HashMap::new(), upstreams: HashMap::new() };
        let clean = |v: Option<f64>| v.filter(|v| v.is_finite() && *v >= 0.0);
        // `ds4` maps every catalog entry to `deepseek-chat`. With two such rows
        // the upstream alone cannot say which tariff applies; drop the ambiguous
        // key instead of letting the last row price the other's traffic, and
        // let the model group resolve directly addressed requests.
        let mut upstream_rows: HashMap<String, u8> = HashMap::new();
        for (name, engine, pin, pout) in rows {
            let engine = engine.filter(|e| !e.is_empty()).unwrap_or_else(|| "vllm".into());
            let upstream = crate::litellm_models::upstream(&name, &engine);
            let seen = upstream_rows.entry(upstream.clone()).or_insert(0);
            *seen = seen.saturating_add(1);
            if *seen == 1 {
                book.upstreams.insert(upstream, name.clone());
            } else {
                book.upstreams.remove(&upstream);
            }
            let (pin, pout) = (clean(pin), clean(pout));
            if pin.is_some() || pout.is_some() {
                book.models.insert(name, (pin, pout));
            }
        }
        book
    }

    /// (input, output) price per million tokens for one SpendLogs row.
    fn row_prices(&self, model: Option<&str>, group: Option<&str>) -> (f64, f64) {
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
            if let Some((pin, pout)) = self.models.get(c) {
                return (pin.unwrap_or(self.default.0), pout.unwrap_or(self.default.1));
            }
            if let Some(name) = self.upstreams.get(c) {
                return match self.models.get(name) {
                    Some((pin, pout)) => (pin.unwrap_or(self.default.0), pout.unwrap_or(self.default.1)),
                    // A catalog model without its own price must not fall through
                    // to a later candidate: the group could name another model.
                    None => self.default,
                };
            }
        }
        self.default
    }

    /// Raw cost of one row, before the cents rounding applied to a total.
    pub(super) fn raw_cost(&self, prompt: i64, completion: i64, model: Option<&str>, group: Option<&str>) -> f64 {
        let (pin, pout) = self.row_prices(model, group);
        prompt.max(0) as f64 / 1e6 * pin + completion.max(0) as f64 / 1e6 * pout
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn book(default: (f64, f64), priced: &[(&str, Option<f64>, Option<f64>)]) -> PriceBook {
        let mut models = HashMap::new();
        for (name, pin, pout) in priced {
            models.insert((*name).to_string(), (*pin, *pout));
        }
        PriceBook { default, models, upstreams: HashMap::new() }
    }

    #[test]
    fn a_model_without_a_price_keeps_the_global_rate() {
        let b = book((2.5, 10.0), &[]);
        assert_eq!(b.row_prices(Some("openai/llama"), Some("llama")), (2.5, 10.0));
    }

    #[test]
    fn a_model_price_follows_the_actual_model_behind_an_alias() {
        // Rows are grouped by their public model_group (`auto-model`), but the
        // price must follow the model LiteLLM really called.
        let b = book((2.5, 10.0), &[("qwen4", Some(0.3), Some(1.2)), ("qwen38", Some(0.5), Some(2.0))]);
        assert_eq!(b.row_prices(Some("openai/qwen4"), Some("auto-model")), (0.3, 1.2));
        assert_eq!(b.row_prices(Some("openai/qwen38"), Some("auto-model")), (0.5, 2.0));
        assert_eq!(b.raw_cost(1_000_000, 1_000_000, Some("openai/qwen4"), Some("auto-model")), 1.5);
    }

    #[test]
    fn a_partial_price_falls_back_to_the_default_on_the_missing_side() {
        let b = book((2.5, 10.0), &[("m", None, Some(4.0))]);
        assert_eq!(b.row_prices(Some("openai/m"), None), (2.5, 4.0));
    }

    #[test]
    fn a_ds4_alias_resolves_to_its_catalog_entry() {
        // ds4 answers under `deepseek-chat` while the catalog names it otherwise.
        let mut b = book((2.5, 10.0), &[("deepseek-v4", Some(1.0), Some(2.0))]);
        b.upstreams.insert("deepseek-chat".into(), "deepseek-v4".into());
        assert_eq!(b.row_prices(Some("openai/deepseek-chat"), Some("deepseek-v4")), (1.0, 2.0));
    }

    #[test]
    fn an_unpriced_catalog_model_does_not_borrow_another_models_price() {
        // qwen38 is a catalog model with no price; its group could name another
        // (priced) model, which must not leak onto it.
        let mut b = book((2.5, 10.0), &[("qwen4", Some(9.0), Some(9.0))]);
        b.upstreams.insert("qwen38".into(), "qwen38".into());
        assert_eq!(b.row_prices(Some("openai/qwen38"), Some("qwen4")), (2.5, 10.0));
    }

    #[test]
    fn two_ds4_models_do_not_borrow_each_others_price() {
        // Both ds4 rows answer as `deepseek-chat`: the upstream alone cannot
        // tell them apart, so the ambiguous key is dropped. A directly addressed
        // model still resolves through its group; an alias that names neither
        // keeps the default instead of taking whichever row came last.
        let b = PriceBook::from_rows(
            (2.5, 10.0),
            vec![
                ("ds4-a".into(), Some("ds4".into()), Some(1.0), Some(2.0)),
                ("ds4-b".into(), Some("ds4".into()), Some(5.0), Some(6.0)),
            ],
        );
        assert!(!b.upstreams.contains_key("deepseek-chat"));
        assert_eq!(b.row_prices(Some("openai/deepseek-chat"), Some("auto-model")), (2.5, 10.0));
        assert_eq!(b.row_prices(Some("openai/deepseek-chat"), Some("ds4-b")), (5.0, 6.0));
    }

    #[tokio::test]
    async fn price_book_reads_the_catalog_and_maps_the_engines() {
        let dir = std::env::temp_dir().join(format!("portal-ranking-book-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db = Database::new(&format!("sqlite:{}/t.db", dir.display())).await.unwrap();
        for (name, engine, pin, pout) in [
            ("qwen4", "llamacpp", Some(0.3), Some(1.2)),
            ("deepseek-v4", "ds4", Some(1.0), Some(2.0)),
            ("qwen38", "vllm", Some(0.5), None),
        ] {
            sqlx::query(
                "INSERT INTO model_configs (name, hf_model_id, engine, added_at, price_input, price_output) \
                 VALUES (?, 'x', ?, '2026-01-01T00:00:00', ?, ?)",
            )
            .bind(name)
            .bind(engine)
            .bind(pin)
            .bind(pout)
            .execute(db.pool())
            .await
            .unwrap();
        }
        let price = json!({"input": 2.5, "output": 10.0, "currency": "USD"});
        let b = PriceBook::load(&db, &price).await;
        // A priced model: both sides used, whatever the alias the client called.
        assert_eq!(b.row_prices(Some("openai/qwen4"), Some("auto-model")), (0.3, 1.2));
        // ds4 is called as `deepseek-chat`: its catalog price still applies.
        assert_eq!(b.row_prices(Some("openai/deepseek-chat"), Some("deepseek-v4")), (1.0, 2.0));
        // Only the output price is set: the input side keeps the global rate.
        assert_eq!(b.row_prices(Some("openai/qwen38"), Some("auto-model")), (0.5, 10.0));
        // Unknown / historical model: the global rate.
        assert_eq!(b.row_prices(Some("openai/old-model"), Some("old-model")), (2.5, 10.0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
