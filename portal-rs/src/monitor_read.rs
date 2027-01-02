//! Read-only answers for the host monitor (monitoring/monitor.py). Its unit has
//! no capability left and the data volume is 0700, so it cannot open the
//! database itself: it runs `docker exec dgx-portal-rs portal monitor-<what>`,
//! as it did with Python inside the Flask container. The database is opened
//! read-only; nothing here writes.
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{ConnectOptions, Row};
use std::str::FromStr;

/// The settings keys the monitor needs to send its alerts (Admin → Config).
const SMTP_KEYS: [&str; 6] = ["cfg_smtp_host", "cfg_smtp_port", "cfg_smtp_user", "cfg_smtp_pass", "cfg_smtp_from", "cfg_admin_email"];

/// A read-only connection: the CLI answers questions, it never writes.
pub async fn connect(db_url: &str) -> anyhow::Result<sqlx::SqliteConnection> {
    Ok(SqliteConnectOptions::from_str(db_url)?.read_only(true).connect().await?)
}

/// `<conversations> <image and video jobs>`, the data-integrity watermark.
pub async fn counters(db_url: &str) -> anyhow::Result<String> {
    let mut c = connect(db_url).await?;
    let conv: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM conversations").fetch_one(&mut c).await?;
    let mut jobs = 0i64;
    for t in ["image_jobs", "video_jobs"] {
        // `t` comes from the literal list above, never from input.
        jobs += sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {t}"))).fetch_one(&mut c).await?;
    }
    Ok(format!("{conv} {jobs}"))
}

/// The SMTP settings as a JSON object of the keys present.
pub async fn smtp(db_url: &str) -> anyhow::Result<String> {
    let mut c = connect(db_url).await?;
    let mut q = sqlx::QueryBuilder::<sqlx::Sqlite>::new("SELECT key, value FROM settings WHERE key IN (");
    let mut sep = q.separated(", ");
    for k in SMTP_KEYS {
        sep.push_bind(k);
    }
    sep.push_unseparated(")");
    let mut out = serde_json::Map::new();
    for row in q.build().fetch_all(&mut c).await? {
        let k: String = row.try_get(0)?;
        let v: Option<String> = row.try_get(1).ok();
        // cfg_smtp_pass is sealed at rest: the monitor needs the PLAINTEXT to
        // log in to SMTP. It used to receive the v1: ciphertext and fail (run-6).
        let v = v.map(|s| if crate::config_store::is_secret(&k) { crate::config_store::open_value(&s) } else { s });
        out.insert(k, v.map(serde_json::Value::String).unwrap_or(serde_json::Value::Null));
    }
    Ok(serde_json::Value::Object(out).to_string())
}

/// `portal monitor-counters` / `portal monitor-smtp`: Some(exit code) when the
/// command line asked for one of them, None to start the server.
pub async fn run_from_args(db_url: &str) -> Option<i32> {
    let arg = std::env::args().nth(1)?;
    let res = match arg.as_str() {
        "monitor-counters" => counters(db_url).await,
        "monitor-smtp" => smtp(db_url).await,
        _ => return None,
    };
    Some(match res {
        Ok(line) => {
            println!("{line}");
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    })
}
