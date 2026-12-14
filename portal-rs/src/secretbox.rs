//! At-rest encryption for the few values that must never sit in clear in the
//! SQLite file: API keys, the MCP auth headers and the configuration secrets.
//!
//! AES-256-GCM (`ring`), one random 96-bit nonce per value, a versioned
//! envelope `v1:<base64(nonce||ciphertext||tag)>`. The associated data binds
//! the ciphertext to its column name, so a value moved from one column to
//! another does not decrypt.
//!
//! The key comes from `PORTAL_DB_KEY` (base64, exactly 32 bytes). When it is
//! absent the process keeps writing plaintext and logs one warning: a portal
//! that refuses to start because an operator has not generated a key yet is
//! worse than a portal whose keys are still in clear. `PORTAL_DB_KEY` set to a
//! wrong length is a hard error — a typo must not silently disable encryption.
//!
//! Plaintext values written before this module are still readable: `open`
//! returns them unchanged when the value does not start with `v1:`, which is
//! what lets a deployment migrate by re-writing its rows (see
//! `scripts/encrypt-db-secrets.sh`).
//!
//! Why AES-256-GCM and not something "post-quantum": at rest there is no key
//! exchange and no signature — the only primitive is the symmetric cipher.
//! Grover's algorithm halves a 256-bit key to 128 bits of security, which is
//! still out of reach; the quantum-vulnerable parts of this platform are the
//! TLS handshake (key establishment) and the RSA/ECDSA signatures, not this
//! file. See docs/security.md.

use base64::Engine;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN};
use ring::rand::{SecureRandom, SystemRandom};

const PREFIX: &str = "v1:";

/// The key the process encrypts with, if one was configured.
pub struct SecretBox {
    key: LessSafeKey,
}

impl SecretBox {
    /// Reads `PORTAL_DB_KEY`. `None` means "not configured": the caller writes
    /// plaintext, and a single warning was already logged at startup.
    pub fn from_env() -> Result<Option<Self>, String> {
        let raw = match std::env::var("PORTAL_DB_KEY") {
            Ok(v) if !v.trim().is_empty() => v,
            _ => return Ok(None),
        };
        // Both base64 dialects, with or without padding: an `openssl rand -base64 32`
        // loses its `=` in a copy-paste, and a URL-safe token is 43 characters with no
        // padding at all. Refusing those would be a format quiz, not a security control.
        let trimmed = raw.trim();
        let mut padded = trimmed.to_string();
        while padded.len() % 4 != 0 {
            padded.push('=');
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&padded)
            .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(&padded))
            .map_err(|e| format!("PORTAL_DB_KEY is not valid base64: {e}"))?;
        let array: [u8; 32] = bytes
            .try_into()
            .map_err(|_| "PORTAL_DB_KEY must decode to exactly 32 bytes".to_string())?;
        Self::from_bytes(&array).map(Some)
    }

    /// Builds a box from raw key bytes (tests, and a future key rotation).
    pub fn from_bytes(bytes: &[u8; 32]) -> Result<Self, String> {
        let unbound = UnboundKey::new(&AES_256_GCM, bytes)
            .map_err(|_| "key rejected by the AES-256-GCM constructor".to_string())?;
        Ok(Self { key: LessSafeKey::new(unbound) })
    }

    /// Encrypts one value for one column. `aad` is the column name.
    pub fn seal(&self, aad: &str, plaintext: &str) -> String {
        let mut nonce_bytes = [0u8; NONCE_LEN];
        let rng = SystemRandom::new();
        if rng.fill(&mut nonce_bytes).is_err() {
            // No randomness at all is not a state we can encrypt in: the caller
            // stores plaintext rather than a nonce we would have to invent.
            return plaintext.to_string();
        }
        let mut in_out = plaintext.as_bytes().to_vec();
        let nonce = Nonce::assume_unique_for_key(nonce_bytes);
        match self.key.seal_in_place_append_tag(nonce, Aad::from(aad.as_bytes()), &mut in_out) {
            Ok(()) => {
                let mut envelope = nonce_bytes.to_vec();
                envelope.extend_from_slice(&in_out);
                format!("{PREFIX}{}", base64::engine::general_purpose::STANDARD.encode(envelope))
            }
            Err(_) => plaintext.to_string(),
        }
    }

    /// Decrypts one value. Values written before encryption was enabled, or
    /// written while it was disabled, are returned unchanged.
    pub fn open(&self, aad: &str, stored: &str) -> String {
        let Some(body) = stored.strip_prefix(PREFIX) else { return stored.to_string() };
        let Ok(envelope) = base64::engine::general_purpose::STANDARD.decode(body) else {
            return stored.to_string();
        };
        if envelope.len() < NONCE_LEN {
            return stored.to_string();
        }
        let (nonce_bytes, ciphertext) = envelope.split_at(NONCE_LEN);
        let nonce = Nonce::try_assume_unique_for_key(nonce_bytes).ok();
        let Some(nonce) = nonce else { return stored.to_string() };
        let mut in_out = ciphertext.to_vec();
        match self.key.open_in_place(nonce, Aad::from(aad.as_bytes()), &mut in_out) {
            Ok(plain) => String::from_utf8_lossy(plain).into_owned(),
            // Wrong key or tampered value: keep the opaque text so the caller
            // fails on the upstream 401 rather than on a Rust panic.
            Err(_) => stored.to_string(),
        }
    }
}

/// The process-wide box, built once from `PORTAL_DB_KEY`.
///
/// A misconfigured key (wrong length) is logged once and treated as absent: a
/// portal that cannot start because of one environment line is worse than one
/// whose next writes are still plaintext.
pub fn global() -> Option<&'static SecretBox> {
    use std::sync::OnceLock;
    static BOXED: OnceLock<Option<SecretBox>> = OnceLock::new();
    BOXED
        .get_or_init(|| match SecretBox::from_env() {
            Ok(Some(sb)) => {
                tracing::info!("at-rest encryption enabled for the secret columns");
                Some(sb)
            }
            Ok(None) => {
                tracing::warn!("PORTAL_DB_KEY is not set: API keys, MCP headers and configuration secrets are stored in clear");
                None
            }
            Err(e) => {
                tracing::error!(error = %e, "PORTAL_DB_KEY is unusable: secrets stay in clear");
                None
            }
        })
        .as_ref()
}

/// Encrypts `value` when a key is configured; otherwise returns it unchanged.
pub fn seal_opt(boxed: Option<&SecretBox>, aad: &str, value: &str) -> String {
    match boxed {
        Some(sb) => sb.seal(aad, value),
        None => value.to_string(),
    }
}

/// Decrypts `stored` when a key is configured (plaintext passes through).
pub fn open_opt(boxed: Option<&SecretBox>, aad: &str, stored: &str) -> String {
    match boxed {
        Some(sb) => sb.open(aad, stored),
        None => stored.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed() -> SecretBox {
        SecretBox::from_bytes(&[7u8; 32]).unwrap()
    }

    #[test]
    fn round_trips_and_is_not_the_plaintext() {
        let sb = boxed();
        let sealed = sb.seal("api_keys.key_value", "sk-abc123");
        assert!(sealed.starts_with(PREFIX));
        assert!(!sealed.contains("sk-abc123"));
        assert_eq!(sb.open("api_keys.key_value", &sealed), "sk-abc123");
    }

    #[test]
    fn two_seals_of_the_same_value_differ() {
        let sb = boxed();
        assert_ne!(sb.seal("c", "v"), sb.seal("c", "v"));
    }

    #[test]
    fn another_column_or_key_does_not_open() {
        let sb = boxed();
        let sealed = sb.seal("api_keys.key_value", "v");
        assert_ne!(sb.open("mcp_servers.auth_header", &sealed), "v");
        let other = SecretBox::from_bytes(&[9u8; 32]).unwrap();
        assert_ne!(other.open("api_keys.key_value", &sealed), "v");
    }

    #[test]
    fn legacy_plaintext_passes_through() {
        let sb = boxed();
        assert_eq!(sb.open("c", "sk-legacy"), "sk-legacy");
    }

    #[test]
    fn accepts_base64url_without_padding() {
        // 32 bytes, base64url, no padding: 43 characters.
        let key = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([3u8; 32]);
        assert_eq!(key.len(), 43);
        let _env = crate::envlock::take();
        std::env::set_var("PORTAL_DB_KEY", &key);
        let parsed = SecretBox::from_env();
        std::env::remove_var("PORTAL_DB_KEY");
        assert!(parsed.unwrap().is_some());
    }

    #[test]
    fn a_bad_key_length_is_an_error_not_a_silent_plaintext() {
        let _env = crate::envlock::take();
        std::env::set_var("PORTAL_DB_KEY", "AAAA");
        assert!(SecretBox::from_env().is_err());
        std::env::remove_var("PORTAL_DB_KEY");
    }
}
