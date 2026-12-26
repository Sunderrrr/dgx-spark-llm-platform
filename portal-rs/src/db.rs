use sqlx::sqlite::{SqlitePool, SqliteConnectOptions};
use std::str::FromStr;
use anyhow::Result;
use serde_json::Value;
use sha2::Digest;

#[derive(Debug, Clone, Default)]
pub struct UserPrefs {
    pub avatar_id: Option<String>,
    pub theme_id: Option<String>,
    pub lang: Option<String>,
    /// No row = an account that never set anything, hence never onboarded.
    pub onboarded: bool,
}

/// Who holds an account's password (local_users.password_management).
#[derive(Debug, Clone)]
pub struct PasswordManagement {
    /// 'portal' | 'ldap-directory' | 'sso-provider' | 'unknown'
    pub management: &'static str,
    /// Every login source seen, sorted (user_sources.sources is cumulative).
    pub sources: Vec<String>,
    pub local: bool,
    pub passkey: bool,
}

impl PasswordManagement {
    /// The rule of local_users.password_management: a local_users row is
    /// authoritative, then ldap, then sso. Pure: tested below.
    pub fn from_parts(local: bool, sources_csv: &str) -> Self {
        let mut sources: Vec<String> =
            sources_csv.split(',').filter(|s| !s.is_empty()).map(str::to_string).collect();
        sources.sort();
        let management = if local {
            "portal"
        } else if sources.iter().any(|s| s == "ldap") {
            "ldap-directory"
        } else if sources.iter().any(|s| s == "sso") {
            "sso-provider"
        } else {
            "unknown"
        };
        let passkey = matches!(management, "portal" | "ldap-directory");
        Self { management, sources, local, passkey }
    }
}

/// A local account's state: the portal is the sole master of it.
#[derive(Debug, Clone, Copy)]
pub struct LocalAccount {
    pub enabled: bool,
    /// Own flag OR its group's flag (local_users._local_user_is_admin).
    pub is_admin: bool,
}

/// What auth.account_state reads, gathered for a pure decision.
#[derive(Debug, Clone, Default)]
pub struct AccountFacts {
    pub blocked: bool,
    pub local: Option<LocalAccount>,
    pub is_owner: bool,
    /// The directory role recorded at the last login (None: no opinion).
    pub last_is_admin: Option<bool>,
}

pub struct Database {
    pool: SqlitePool,
}

impl Database {
    /// Test-only constructor around an already migrated pool (live_usage tests).
    #[cfg(test)]
    pub(crate) fn from_pool(pool: SqlitePool) -> Self {
        Database { pool }
    }

    pub async fn new(database_url: &str) -> Result<Self> {
        // Ensure parent directory exists
        if let Some(path) = database_url.strip_prefix("sqlite:") {
            if let Some(file_path) = path.split('?').next() {
                let path = std::path::Path::new(file_path);
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        std::fs::create_dir_all(parent)?;
                    }
                }
            }
        }

        // Connect with create=true if missing
        let url = if database_url.contains('?') {
            format!("{}&mode=rwc", database_url)
        } else {
            format!("{}?mode=rwc", database_url)
        };

        let options = SqliteConnectOptions::from_str(&url)?
            .create_if_missing(true);

        let pool = SqlitePool::connect_with(options).await?;

        // Set WAL mode for concurrency
        sqlx::raw_sql("PRAGMA journal_mode = WAL;")
            .execute(&pool)
            .await?;

        // The schema. `0001_init.sql` is idempotent (`IF NOT EXISTS`), so the same
        // file creates the tables on an empty volume and is a no-op on a database
        // that predates this code — including the live one, which carries the
        // Flask-era tables. A failure here is fatal on purpose: serving without a
        // schema gives a portal that answers 500 on every request.
        sqlx::migrate!("./migrations").run(&pool).await.map_err(|e| {
            anyhow::anyhow!("the database schema could not be brought up to date: {e}")
        })?;

        // First start: no owner and no token yet. `api_setup` compares the form to
        // `settings.setup_token`, and nothing ever wrote it — so the documented
        // first run ("the login page creates the OWNER account", token "printed in
        // the portal's log") could not complete. Generate it here, store it, and
        // print it once. A token that is already set (or an owner that exists) is
        // left alone: this runs at every boot.
        Self::ensure_setup_token(&pool).await?;

        Ok(Self { pool })
    }


    /// The setup token of a fresh install: generated once, stored, printed once.
    async fn ensure_setup_token(pool: &SqlitePool) -> Result<()> {
        let owner: Option<String> =
            sqlx::query_scalar(
                // `enabled = 1`: the setup gate asks the same question, and a
                // disabled admin counted as an owner would leave the token empty
                // while `api_setup` still offers the form — a deadlock.
                "SELECT username FROM local_users WHERE is_admin = 1 AND enabled = 1 LIMIT 1",
            )
                .fetch_optional(pool)
                .await
                .ok()
                .flatten();
        if owner.is_some() {
            return Ok(());
        }
        // A read that FAILS is not an absent token: treating the two the same
        // overwrote a token the operator already had in hand. The error is fatal
        // here on purpose — the next boot retries.
        let existing: Option<String> =
            sqlx::query_scalar("SELECT value FROM settings WHERE key = 'setup_token'")
                .fetch_optional(pool)
                .await
                .map_err(|e| anyhow::anyhow!("cannot read the setup token: {e}"))?;
        if existing.as_deref().is_some_and(|v| !v.trim().is_empty()) {
            return Ok(());
        }
        // 32 hex characters from the OS RNG. It only authorises the OWNER creation,
        // which `setup_required` closes as soon as one admin exists.
        use ring::rand::SecureRandom;
        let mut bytes = [0u8; 16];
        ring::rand::SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| anyhow::anyhow!("the OS random generator refused the setup token"))?;
        let token = hex::encode(bytes);
        sqlx::query("INSERT INTO settings (key, value) VALUES ('setup_token', ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value")
            .bind(&token)
            .execute(pool)
            .await?;
        // Printed to stdout exactly once per fresh install: it is a one-time
        // bootstrap credential, useless after the owner exists.
        println!("setup token: {token}");
        Ok(())
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// The raw session data for a cookie token (sha256 → web_sessions), or
    /// None when unknown or expired. Validation is auth::require_session's job.
    pub async fn get_session(&self, token: &str) -> Result<Option<Value>> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs_f64();
        let token_hash = hex::encode(sha2::Sha256::digest(token.as_bytes()));
        let row: Option<(String,)> = sqlx::query_as(
            "SELECT data FROM web_sessions WHERE token_hash = ? AND expires_at > ?",
        )
        .bind(token_hash)
        .bind(now)
        .fetch_optional(&self.pool)
        .await?;
        // Unreadable data is a session we cannot vouch for: treated as absent.
        Ok(row.and_then(|(data,)| serde_json::from_str::<Value>(&data).ok()))
    }

    /// user_sessions registry row: (revoked, expires_at), None when absent.
    pub async fn get_session_registry(&self, sid: &str) -> Result<Option<(bool, f64)>> {
        let row: Option<(i64, f64)> =
            sqlx::query_as("SELECT revoked, expires_at FROM user_sessions WHERE sid = ?")
                .bind(sid)
                .fetch_optional(&self.pool)
                .await?;
        Ok(row.map(|(revoked, expires_at)| (revoked != 0, expires_at)))
    }

    /// The facts `auth::account_state` decides on, in ONE statement (blocked,
    /// local account and its group's admin flag, owner, last directory role).
    /// Every guarded request reads them, so the round-trips matter.
    pub async fn get_account_facts(&self, username: &str) -> Result<AccountFacts> {
        let row: (i64, Option<i64>, Option<i64>, Option<i64>, Option<String>, Option<i64>) = sqlx::query_as(
            "SELECT EXISTS(SELECT 1 FROM blocked_users b WHERE b.username = ?), \
                    u.enabled, u.is_admin, g.is_admin, \
                    (SELECT value FROM settings WHERE key = 'owner_username'), \
                    us.last_is_admin \
             FROM (SELECT ? AS username) q \
             LEFT JOIN local_users u ON u.username = q.username \
             LEFT JOIN user_groups g ON g.name = u.group_name \
             LEFT JOIN user_sources us ON us.username = q.username",
        )
        .bind(username)
        .bind(username)
        .fetch_one(&self.pool)
        .await?;
        Ok(account_facts_from(row, username))
    }

    /// The session guard's two reads — the registry row of `sid` and the
    /// account facts — in ONE statement. An empty `sid` (a session predating
    /// the registry) leaves the registry columns NULL.
    pub async fn get_session_guard(&self, sid: &str, username: &str) -> Result<(Option<(bool, f64)>, AccountFacts)> {
        let row: (Option<i64>, Option<f64>, i64, Option<i64>, Option<i64>, Option<i64>, Option<String>, Option<i64>) =
            sqlx::query_as(
                "SELECT s.revoked, s.expires_at, \
                        EXISTS(SELECT 1 FROM blocked_users b WHERE b.username = ?), \
                        u.enabled, u.is_admin, g.is_admin, \
                        (SELECT value FROM settings WHERE key = 'owner_username'), \
                        us.last_is_admin \
                 FROM (SELECT ? AS sid, ? AS username) q \
                 LEFT JOIN user_sessions s ON s.sid = q.sid \
                 LEFT JOIN local_users u ON u.username = q.username \
                 LEFT JOIN user_groups g ON g.name = u.group_name \
                 LEFT JOIN user_sources us ON us.username = q.username",
            )
            .bind(username)
            .bind(sid)
            .bind(username)
            .fetch_one(&self.pool)
            .await?;
        let registry = row.0.zip(row.1).map(|(revoked, expires_at)| (revoked != 0, expires_at));
        Ok((registry, account_facts_from((row.2, row.3, row.4, row.5, row.6, row.7), username)))
    }

    /// Read a setting from the database, decrypted when it is a credential.
    ///
    /// Sealing is a property of the key, not of the column: `open_value` returns a
    /// value that carries no `v1:` envelope unchanged, so this accessor stays
    /// correct for `cfg_smtp_port` and for a database that is not migrated yet.
    pub async fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let row: Option<(String,)> = sqlx::query_as(
            "SELECT value FROM settings WHERE key = ?"
        )
        .bind(key)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.map(|(v,)| crate::config_store::open_value(&v)))
    }

    /// A setting that is set: an empty or blank value counts as unset, like
    /// Flask's truthiness checks on `get_setting`.
    pub async fn get_setting_set(&self, key: &str) -> Option<String> {
        self.get_setting(key)
            .await
            .ok()
            .flatten()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    }

    /// An instance setting from Admin → Config (instance_config.setting): stored
    /// as `cfg_<name>`, empty = unset. The code defaults of the settings read
    /// here are all empty, so unset is None.
    pub async fn get_config(&self, name: &str) -> Option<String> {
        self.get_setting_set(&format!("cfg_{name}")).await
    }

    /// The account's preferences, raw (the route applies the defaults).
    pub async fn get_user_prefs(&self, username: &str) -> Result<UserPrefs> {
        let row: Option<(Option<String>, Option<String>, Option<String>, Option<i64>)> = sqlx::query_as(
            "SELECT avatar_id, theme_id, lang, onboarded FROM user_prefs WHERE username = ?",
        )
        .bind(username)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row
            .map(|(avatar_id, theme_id, lang, onboarded)| UserPrefs {
                avatar_id,
                theme_id,
                lang,
                onboarded: onboarded.unwrap_or(0) != 0,
            })
            .unwrap_or_default())
    }

    /// Who holds the password, parity with local_users.password_management.
    pub async fn get_password_management(&self, username: &str) -> Result<PasswordManagement> {
        let local: Option<(i64,)> = sqlx::query_as("SELECT 1 FROM local_users WHERE username = ?")
            .bind(username)
            .fetch_optional(&self.pool)
            .await?;
        let sources: Option<(Option<String>,)> =
            sqlx::query_as("SELECT sources FROM user_sources WHERE username = ?")
                .bind(username)
                .fetch_optional(&self.pool)
                .await?;
        let csv = sources.and_then(|(s,)| s).unwrap_or_default();
        Ok(PasswordManagement::from_parts(local.is_some(), &csv))
    }

    /// Accounts that really exist (stats._known_accounts): local, or recorded
    /// as a login source. None when unreadable — the caller concludes nothing.
    pub async fn known_accounts(&self) -> Option<std::collections::HashSet<String>> {
        let local: Vec<(String,)> = sqlx::query_as("SELECT username FROM local_users")
            .fetch_all(&self.pool)
            .await
            .ok()?;
        let sources: Vec<(String,)> = sqlx::query_as("SELECT DISTINCT username FROM user_sources")
            .fetch_all(&self.pool)
            .await
            .ok()?;
        Some(local.into_iter().chain(sources).map(|(u,)| u).collect())
    }

    /// account → its groups, local group + directory groups (ranking._user_groups),
    /// in first-seen order (Python iterates its dict that way); empty when unreadable.
    pub async fn user_groups(&self) -> Vec<(String, std::collections::BTreeSet<String>)> {
        let local: Result<Vec<(String, String)>, _> = sqlx::query_as(
            "SELECT username, group_name FROM local_users WHERE group_name IS NOT NULL AND group_name != ''",
        )
        .fetch_all(&self.pool)
        .await;
        let directory: Result<Vec<(String, String)>, _> =
            sqlx::query_as("SELECT username, group_name FROM user_directory_groups")
                .fetch_all(&self.pool)
                .await;
        let (Ok(local), Ok(directory)) = (local, directory) else {
            return Vec::new();
        };
        let mut out: Vec<(String, std::collections::BTreeSet<String>)> = Vec::new();
        for (u, g) in local.into_iter().chain(directory) {
            match out.iter_mut().find(|(name, _)| *name == u) {
                Some((_, groups)) => {
                    groups.insert(g);
                }
                None => out.push((u, std::iter::once(g).collect())),
            }
        }
        out
    }

    /// Accounts that chose to appear anonymously in the leaderboard.
    pub async fn anonymous_accounts(&self) -> std::collections::HashSet<String> {
        sqlx::query_as::<_, (String,)>("SELECT username FROM user_prefs WHERE ranking_anonymous = 1")
            .fetch_all(&self.pool)
            .await
            .map(|rows| rows.into_iter().map(|(u,)| u).collect())
            .unwrap_or_default()
    }

    /// Every account's avatar, in ONE read (not one per ranking row).
    pub async fn avatars(&self) -> std::collections::HashMap<String, Option<String>> {
        sqlx::query_as::<_, (String, Option<String>)>("SELECT username, avatar_id FROM user_prefs")
            .fetch_all(&self.pool)
            .await
            .map(|rows| rows.into_iter().collect())
            .unwrap_or_default()
    }

    /// Réglages: appear anonymously in the leaderboard (ranking_routes.api_ranking_privacy).
    pub async fn set_ranking_anonymous(&self, username: &str, anonymous: bool) -> Result<()> {
        sqlx::query(
            "INSERT INTO user_prefs (username, ranking_anonymous) VALUES (?, ?) \
             ON CONFLICT(username) DO UPDATE SET ranking_anonymous = excluded.ranking_anonymous",
        )
        .bind(username)
        .bind(anonymous as i64)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// model_configs (engine, vllm_args) of a catalog model.
    pub async fn model_config(&self, name: &str) -> Result<Option<(Option<String>, Option<String>)>> {
        // TWO STEPS, in that order. `name` is unique; `hf_model_id` is NOT (sharing
        // weights between two entries is supported), so an `OR` with a single fetch
        // returned whichever row SQLite felt like — two entries with the same weights
        // could give the dashboard another model's engine and arguments.
        let by_name: Option<(Option<String>, Option<String>)> =
            sqlx::query_as("SELECT engine, vllm_args FROM model_configs WHERE name = ?")
                .bind(name)
                .fetch_optional(&self.pool)
                .await?;
        if by_name.is_some() {
            return Ok(by_name);
        }
        let candidates: Vec<(Option<String>, Option<String>)> =
            sqlx::query_as("SELECT engine, vllm_args FROM model_configs WHERE hf_model_id = ? LIMIT 2")
                .bind(name)
                .fetch_all(&self.pool)
                .await?;
        match candidates.len() {
            0 => Ok(None),
            // One row: the runner reported a `local:` id and the catalogue has the
            // weights. This is the case that keeps the dashboard honest.
            1 => Ok(candidates.into_iter().next()),
            // Two rows share the weights and nothing here can tell which one the
            // runner meant: refusing beats inventing.
            _ => {
                tracing::warn!(model = %name, "ambiguous hf_model_id: two catalogue rows share this id");
                Ok(None)
            }
        }
    }

    /// stats.accumulate_generated_tokens, READ-ONLY: the same total, never
    /// written. While the Flask backend served the dashboard it was the only writer — two
    /// probers updating one row from slightly different readings would take a
    /// later reading for a counter reset and archive it twice.
    pub async fn generated_tokens_total(&self, model: &str, value: i64) -> Option<i64> {
        let row: Option<(i64, i64)> = sqlx::query_as("SELECT base, last_value FROM model_counters WHERE model = ?")
            .bind(model)
            .fetch_optional(&self.pool)
            .await
            .ok()?;
        Some(match row {
            None => value,
            Some((base, last)) if value >= last => base + value,
            Some((base, last)) => base + last + value,
        })
    }

    /// stats.live_decode_rate: sum of tokens / decode time over the in-flight
    /// requests (written by the chat relay), in tok/s.
    pub async fn live_decode_rate(&self) -> Option<f64> {
        let rows: Vec<(f64, f64, Option<f64>)> = sqlx::query_as(
            "SELECT CAST(tokens AS REAL), started_at, decode_since FROM inflight_requests WHERE tokens > 0",
        )
        .fetch_all(&self.pool)
        .await
        .ok()?;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs_f64();
        let total: f64 = rows
            .into_iter()
            .map(|(tok, start, since)| (tok, now - since.unwrap_or(start)))
            .filter(|(_, age)| *age > 1.0)
            .map(|(tok, age)| tok / age)
            .sum();
        Some(crate::ranking::round_to(total, 1))
    }

    /// Maintenance mode (db.maintenance_active).
    pub async fn maintenance_active(&self) -> bool {
        self.get_setting("maintenance_mode").await.ok().flatten().as_deref() == Some("1")
    }
}

/// Build the pure account facts from the one-statement reads above (order:
/// blocked, local enabled, own admin flag, group admin flag, owner setting,
/// last directory role). The owner setting is opened through `config_store`,
/// as `get_setting_set` did (`owner_username` is not sealed, but the boundary
/// is the same for every setting).
fn account_facts_from(row: (i64, Option<i64>, Option<i64>, Option<i64>, Option<String>, Option<i64>), username: &str) -> AccountFacts {
    let owner = row.4
        .map(|v| crate::config_store::open_value(&v))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    AccountFacts {
        blocked: row.0 != 0,
        local: row.1.map(|enabled| LocalAccount {
            enabled: enabled != 0,
            is_admin: row.2.unwrap_or(0) != 0 || row.3.unwrap_or(0) != 0,
        }),
        is_owner: owner.as_deref() == Some(username),
        last_is_admin: row.5.map(|v| v != 0),
    }
}

#[cfg(test)]
mod tests {
    use super::{Database, PasswordManagement};
    use sqlx::sqlite::{SqlitePool, SqlitePoolOptions};

    async fn migrated_pool() -> SqlitePool {
        let pool = SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        pool
    }

    #[test]
    fn a_local_row_is_authoritative() {
        let m = PasswordManagement::from_parts(true, "sso,ldap");
        assert_eq!(m.management, "portal");
        assert!(m.passkey);
        assert_eq!(m.sources, vec!["ldap", "sso"]);
    }

    #[test]
    fn directory_before_sso() {
        assert_eq!(PasswordManagement::from_parts(false, "sso,ldap").management, "ldap-directory");
        let sso = PasswordManagement::from_parts(false, "sso");
        assert_eq!(sso.management, "sso-provider");
        assert!(!sso.passkey);
    }

    #[test]
    fn nothing_known_is_unknown() {
        let m = PasswordManagement::from_parts(false, "");
        assert_eq!(m.management, "unknown");
        assert!(m.sources.is_empty());
    }

    /// The facts of the session guard in ONE statement: blocked, local role
    /// (own flag or group), owner, last directory role, missing data.
    #[tokio::test]
    async fn account_facts_are_read_in_one_statement() {
        let pool = migrated_pool().await;
        sqlx::query("INSERT INTO settings (key, value) VALUES ('owner_username', 'alice')").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO user_groups (name, is_admin, created_at) VALUES ('platform-admins', 1, '2026-01-01')").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO local_users (username, password_hash, fullname, is_admin, group_name, enabled, created_at) VALUES ('alice','x','Alice',0,'platform-admins',1,'2026-01-01')").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO local_users (username, password_hash, fullname, is_admin, enabled, created_at) VALUES ('bob','x','Bob',0,0,'2026-01-01')").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO blocked_users (username, blocked_at) VALUES ('bob','2026-01-02')").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO user_sources (username, sources, last_is_admin) VALUES ('carol','ldap',1)").execute(&pool).await.unwrap();
        let db = Database { pool };

        let alice = db.get_account_facts("alice").await.unwrap();
        assert!(!alice.blocked);
        assert!(alice.is_owner);
        assert_eq!(alice.local.map(|l| (l.enabled, l.is_admin)), Some((true, true)), "the group carries the admin flag");
        assert_eq!(alice.last_is_admin, None);
        let bob = db.get_account_facts("bob").await.unwrap();
        assert!(bob.blocked);
        assert!(!bob.is_owner);
        assert_eq!(bob.local.map(|l| (l.enabled, l.is_admin)), Some((false, false)));
        let carol = db.get_account_facts("carol").await.unwrap();
        assert!(!carol.blocked);
        assert!(!carol.is_owner);
        assert!(carol.local.is_none());
        assert_eq!(carol.last_is_admin, Some(true));
        let nobody = db.get_account_facts("nobody").await.unwrap();
        assert!(!nobody.blocked);
        assert!(nobody.local.is_none());
        assert!(!nobody.is_owner);
        assert_eq!(nobody.last_is_admin, None);
    }

    /// Registry row and facts in ONE statement: live, revoked, expired, a
    /// session without `sid`, and an unknown account.
    #[tokio::test]
    async fn the_session_guard_reads_registry_and_facts_together() {
        let pool = migrated_pool().await;
        sqlx::query("INSERT INTO local_users (username, password_hash, fullname, is_admin, enabled, created_at) VALUES ('alice','x','Alice',0,1,'2026-01-01')").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO user_sessions (sid, username, auth_at, expires_at, revoked, created_at) VALUES ('sid-1','alice',1,9999999999.0,0,1)").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO user_sessions (sid, username, auth_at, expires_at, revoked, created_at) VALUES ('sid-2','alice',1,9999999999.0,1,1)").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO user_sessions (sid, username, auth_at, expires_at, revoked, created_at) VALUES ('sid-3','alice',1,1.0,0,1)").execute(&pool).await.unwrap();
        let db = Database { pool };

        let (reg, facts) = db.get_session_guard("sid-1", "alice").await.unwrap();
        assert_eq!(reg.map(|(revoked, expires)| (revoked, expires > 100.0)), Some((false, true)));
        assert_eq!(facts.local.map(|l| l.enabled), Some(true));
        let (reg, _) = db.get_session_guard("sid-2", "alice").await.unwrap();
        assert_eq!(reg.map(|(revoked, _)| revoked), Some(true));
        let (reg, _) = db.get_session_guard("sid-3", "alice").await.unwrap();
        assert_eq!(reg.map(|(_, expires)| expires), Some(1.0));
        let (reg, facts) = db.get_session_guard("", "alice").await.unwrap();
        assert!(reg.is_none(), "a session without sid has no registry row");
        assert_eq!(facts.local.map(|l| l.enabled), Some(true), "the facts still come back");
        let (reg, facts) = db.get_session_guard("missing", "ghost").await.unwrap();
        assert!(reg.is_none());
        assert!(facts.local.is_none());
    }
}

#[cfg(test)]
mod migration_tests {
    use super::*;

    /// A fresh database gets the whole schema, and a second run is a no-op: the
    /// live database applies the same file, where every table already exists.
    #[tokio::test]
    async fn the_migration_creates_the_schema_and_is_idempotent() {
        // ONE connection: an in-memory SQLite gives a separate database per
        // connection, so a shared pool would test several different schemas.
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        let dir = std::env::temp_dir().join("portal-migration-test");
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        for table in ["local_users", "model_configs", "settings", "web_sessions", "api_keys", "conversations"] {
            let n: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?",
            )
            .bind(table)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(n, 1, "{table} missing");
        }
        // THE CLAIM THAT PROTECTS THE LIVE DATABASE: the same DDL runs a second
        // time without failing, on a schema that already exists. Running the
        // migration once only proves it works on an empty file.
        sqlx::raw_sql(include_str!("../migrations/0001_init.sql"))
            .execute(&pool)
            .await
            .expect("the migration must be repeatable on an existing schema");
        // The tables the owner bootstrap needs are usable, not just present.
        sqlx::query("INSERT INTO settings (key, value) VALUES ('probe', 'x')")
            .execute(&pool)
            .await
            .unwrap();
        let _ = dir;
    }

    /// The token is created once, and never overwritten on the next boot.
    #[tokio::test]
    async fn the_setup_token_is_created_once() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        Database::ensure_setup_token(&pool).await.unwrap();
        let first: String = sqlx::query_scalar("SELECT value FROM settings WHERE key='setup_token'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(first.len(), 32);
        Database::ensure_setup_token(&pool).await.unwrap();
        let second: String = sqlx::query_scalar("SELECT value FROM settings WHERE key='setup_token'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(first, second);
    }

    /// An install that already has an owner never gets a bootstrap token.
    #[tokio::test]
    async fn an_owner_disables_the_token() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO local_users (username, password_hash, is_admin, enabled, created_at) \
             VALUES ('alice', 'x', 1, 1, '2026-01-01T00:00:00')",
        )
        .execute(&pool)
        .await
        .unwrap();
        Database::ensure_setup_token(&pool).await.unwrap();
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM settings WHERE key='setup_token'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 0);
    }
}

#[cfg(test)]
mod identity_tests {
    use super::*;

    async fn pool_with(rows: &[(&str, &str)], hf: &str) -> SqlitePool {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        for name in rows {
            sqlx::query(
                "INSERT INTO model_configs (name, hf_model_id, vllm_args, engine, added_at) \
                 VALUES (?, ?, ?, ?, '2026-01-01T00:00:00')",
            )
            .bind(name.0)
            .bind(hf)
            .bind(format!("--ctx-size 1048576 --n-predict 65536 /*{}*/", name.1))
            .bind(name.1)
            .execute(&pool)
            .await
            .unwrap();
        }
        pool
    }

    /// The catalogue name wins, exactly, even when another row shares its weights.
    #[tokio::test]
    async fn an_exact_name_is_resolved_first() {
        let pool = pool_with(&[("a", "vllm"), ("b", "llamacpp")], "local:shared").await;
        let db = Database { pool };
        let (engine, args) = db.model_config("b").await.unwrap().unwrap();
        assert_eq!(engine.as_deref(), Some("llamacpp"));
        assert!(args.unwrap().contains("llamacpp"));
    }

    /// A `local:` id resolves when exactly one row carries those weights.
    #[tokio::test]
    async fn a_local_id_resolves_through_the_weights() {
        let pool = pool_with(&[("a", "vllm")], "local:shared").await;
        let db = Database { pool };
        let (engine, _) = db.model_config("local:shared").await.unwrap().unwrap();
        assert_eq!(engine.as_deref(), Some("vllm"));
    }

    /// Two rows, one set of weights, and only the `local:` id: refuse, do not pick.
    #[tokio::test]
    async fn an_ambiguous_hf_model_id_is_refused() {
        let pool = pool_with(&[("a", "vllm"), ("b", "llamacpp")], "local:shared").await;
        let db = Database { pool };
        assert!(db.model_config("local:shared").await.unwrap().is_none());
    }

    /// Unknown: `None`, not a guess.
    #[tokio::test]
    async fn an_unknown_name_is_none() {
        let pool = pool_with(&[("a", "vllm")], "local:shared").await;
        let db = Database { pool };
        assert!(db.model_config("nobody").await.unwrap().is_none());
    }
}
