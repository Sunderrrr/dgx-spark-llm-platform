//! The configuration secrets: one boundary instead of seven call sites.
//!
//! `settings` holds both public values (`cfg_smtp_port` = "587") and credentials
//! (LDAP bind password, OIDC client secret, SMTP password, Discord webhook and
//! bot token, S3 secret key). Sealing is a property of the KEY, not of the table,
//! so sealing "the settings column" would encrypt the port and break the readers
//! that never decrypt — the mistake this module exists to prevent.
//!
//! Every writer seals through [`seal_value`], every reader opens through
//! [`get`]/[`get_set`]. `open_opt` passes a value that does not carry the `v1:`
//! envelope through unchanged, so this module is also correct on a database that
//! was not migrated yet, and on the non-secret keys it will never see.

use sqlx::SqlitePool;

/// The `CONFIGURABLE` entries marked `secret = true`, in their stored key form.
/// Kept here so the writer, the readers, `seal-secrets` and the at-rest gate all
/// agree on ONE list; a name added to the admin form without this list is sealed
/// on write anyway, and the gate then reports it.
pub const SECRET_KEYS: [&str; 7] = [
    "cfg_ldap_bind_pw",
    "cfg_oidc_client_secret",
    "cfg_smtp_pass",
    "cfg_discord_webhook_url",
    "cfg_discord_bot_token",
    "cfg_discord_client_secret",
    "cfg_s3_secret_key",
];

/// Associated data of the `settings` column, as the migration uses it.
const AAD: &str = "settings.value";

/// Is this stored key a credential? (used by the gate and the CLI)
pub fn is_secret(key: &str) -> bool {
    SECRET_KEYS.contains(&key)
}

/// The stored form of a value written into `settings`; an error when the
/// configured at-rest key is unusable (fail closed — never write clear text).
pub fn seal_value(plaintext: &str) -> Result<String, String> {
    crate::secretbox::seal_opt(crate::secretbox::global(), AAD, plaintext)
}

/// The plaintext of a stored `settings` value (legacy values pass through).
pub fn open_value(stored: &str) -> String {
    crate::secretbox::open_opt(crate::secretbox::global(), AAD, stored)
}

/// A setting, decrypted. `None` when absent or blank.
pub async fn get(pool: &SqlitePool, key: &str) -> Option<String> {
    let raw: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
        .bind(key)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten();
    raw.map(|v| open_value(&v)).filter(|v| !v.trim().is_empty())
}

/// The same, already in the shape most callers want (`Option`).
pub async fn get_or(pool: &SqlitePool, key: &str, fallback: &str) -> String {
    get(pool, key).await.unwrap_or_else(|| fallback.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;

    /// The seven credentials chosen by the admin form, and nothing else.
    #[test]
    fn the_secret_list_is_the_credential_list() {
        for key in SECRET_KEYS {
            assert!(key.starts_with("cfg_"), "{key}");
            assert!(is_secret(key));
        }
        // The values that MUST stay readable without a key.
        for key in ["cfg_smtp_port", "cfg_ldap_uri", "cfg_s3_bucket", "owner_username"] {
            assert!(!is_secret(key), "{key} must not be sealed");
        }
    }

    /// A sealed value never equals its plaintext, and opens back to it.
    ///
    /// A LOCAL box, not `global()`: the process-wide key is initialised once from
    /// the environment, and a test run has no `PORTAL_DB_KEY` — asserting on the
    /// global would test "no key configured" instead of the round trip.
    #[test]
    fn a_value_survives_the_round_trip() {
        let sb = crate::secretbox::SecretBox::from_bytes(&[7u8; 32]).unwrap();
        let sealed = sb.seal("settings.value", "hunter2").unwrap();
        assert_ne!(sealed, "hunter2");
        assert!(sealed.starts_with("v1:"));
        assert_eq!(sb.open("settings.value", &sealed), "hunter2");
    }

    /// A legacy clear value is returned as-is: the code is correct before and
    /// after the migration, so deploying this does not require resealing first.
    #[test]
    fn a_legacy_value_is_passed_through() {
        assert_eq!(open_value("hunter2"), "hunter2");
        assert_eq!(open_value(""), "");
    }

    /// `get` reads and opens; a blank value counts as unset.
    ///
    /// The stored value is a legacy clear one on purpose: this test runs without
    /// `PORTAL_DB_KEY`, and the point is that the reader is correct BEFORE and
    /// AFTER the migration, so deploying this does not require resealing first.
    #[tokio::test]
    async fn reads_are_opened_and_blanks_are_unset() {
        let pool = SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
        sqlx::query("CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO settings (key, value) VALUES (?, ?)")
            .bind("cfg_smtp_pass")
            .bind("s3cret")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO settings (key, value) VALUES (?, ?)")
            .bind("cfg_ldap_bind_pw")
            .bind("   ")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(get(&pool, "cfg_smtp_pass").await.as_deref(), Some("s3cret"));
        assert_eq!(get(&pool, "cfg_ldap_bind_pw").await, None);
        assert_eq!(get(&pool, "cfg_smtp_port").await, None);
    }
}
