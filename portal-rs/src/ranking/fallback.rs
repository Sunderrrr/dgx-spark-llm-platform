//! Direct computation from LiteLLM's `LiteLLM_SpendLogs`, kept as the
//! reference path: it is used before the rollup is ready, when the rollup is
//! disabled, when the display zone has a fractional-hour offset, and whenever a
//! rollup query fails. It is also the oracle parity tests compare against.

use sqlx::PgPool;

use super::sql::{qualified, spend_cache_sql, Fetched, ModelRow, PrevRow, RankingRow, Window};

/// Fetch the three shapes the leaderboard aggregation needs: current-period
/// rows per bucket/key/model, previous-period rows per key, and the models seen
/// over the current period.
pub(super) async fn fetch(
    pool: &PgPool,
    w: &Window,
    period: &str,
    tz: &str,
    model: Option<&str>,
) -> Result<Fetched, sqlx::Error> {
    // Every interpolated fragment is compile-time SQL or a quoted identifier
    // resolved from the catalog; all values are bound.
    let model_sql = if model.is_some() { " AND model_group = $3" } else { "" };
    let (cache_read_sql, cache_creation_sql) = spend_cache_sql();
    let logs = qualified(&w.schema, "LiteLLM_SpendLogs");
    // Current period, per bucket, key AND model. The actual model is carried
    // beside the public `model_group` so the reference cost can follow the model
    // that was really called (an `auto-model` request bills the served model).
    // The materialized raw CTE extracts the cache counts once per SpendLogs row
    // (without MATERIALIZED the planner inlines it and evaluates each JSON
    // path/regex twice: once for the cache sums and once for `pr`), then
    // Postgres aggregates in ranking.py's order, so ties come out as they do in
    // Flask. `pr` is the regular input clamped per row before summing: a
    // malformed row whose cache counts exceed its prompt must not reduce
    // another row's billable input. `p` stays the full prompt total displayed.
    // The explicit ORDER BY makes the stable tie order deterministic: the rollup
    // path sorts by the same key, whereas a generic prepared plan switches to
    // HashAggregate after a few executions and returns an arbitrary row order.
    let sql = format!(
        "WITH raw AS MATERIALIZED (\
         SELECT api_key, model_group, model, prompt_tokens, completion_tokens, status, \
         {cached} AS cached, {creation} AS creation, {b} AS b \
         FROM {logs} WHERE \"startTime\" >= $2::timestamp{model_sql}) \
         SELECT b::text, api_key, model_group, model, p::bigint, c::bigint, cr::bigint, cc::bigint, pr::bigint, n FROM (\
         SELECT b, api_key, model_group, model, SUM(prompt_tokens) AS p, SUM(completion_tokens) AS c, \
         SUM(cached)::bigint AS cr, SUM(creation)::bigint AS cc, \
         SUM(GREATEST(COALESCE(prompt_tokens,0) - cached - creation, 0))::bigint AS pr, \
         COUNT(*) FILTER (WHERE status = 'success') AS n \
         FROM raw GROUP BY b, api_key, model_group, model) s ORDER BY b, api_key, model_group, model",
        b = w.bucket_sql,
        cached = cache_read_sql,
        creation = cache_creation_sql,
        logs = logs,
    );
    let mut q = sqlx::query_as::<_, RankingRow>(sqlx::AssertSqlSafe(sql)).bind(tz).bind(&w.cur_utc);
    if let Some(m) = model {
        q = q.bind(m);
    }
    let current = q.fetch_all(pool).await?;

    // Previous period, same metric and model; « depuis le début » has none.
    let mut previous: Vec<PrevRow> = Vec::new();
    if period != "all" {
        let sql = format!(
            "SELECT api_key, SUM(COALESCE(prompt_tokens,0))::bigint, SUM(COALESCE(completion_tokens,0))::bigint, \
             COUNT(*) FILTER (WHERE status = 'success') FROM {logs} \
             WHERE \"startTime\" >= $1::timestamp AND \"startTime\" < $2::timestamp{} GROUP BY api_key",
            if model.is_some() { " AND model_group = $3" } else { "" },
            logs = &logs,
        );
        let mut q = sqlx::query_as::<_, PrevRow>(sqlx::AssertSqlSafe(sql)).bind(&w.prev_utc).bind(&w.cur_utc);
        if let Some(m) = model {
            q = q.bind(m);
        }
        previous = q.fetch_all(pool).await?;
    }

    // Models seen over the period, for the filter (never filtered itself).
    let models: Vec<ModelRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT model_group, COUNT(*) FILTER (WHERE status = 'success'), \
         SUM(COALESCE(prompt_tokens,0) + COALESCE(completion_tokens,0))::bigint FROM {logs} \
         WHERE \"startTime\" >= $1::timestamp AND model_group IS NOT NULL AND model_group != '' \
         GROUP BY model_group ORDER BY model_group"
    )))
    .bind(&w.cur_utc)
    .fetch_all(pool)
    .await?;

    Ok(Fetched { current, previous, models })
}
