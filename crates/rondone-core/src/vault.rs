//! Encrypted credential vault for site logins.
//!
//! Credentials are kept in memory as `(origin, username, password)` entries and
//! persisted only in sealed form: JSON encrypted with AES-256-GCM using a random
//! nonce. The 32-byte key is owned by the shell (OS keychain or a 0600 key file)
//! and never written into the vault file.
//!
//! Origins are restricted to `https://` URLs and plain-HTTP loopback addresses
//! (`localhost`, `127.0.0.1`, `[::1]`) used during development.

use std::fmt;

use aes_gcm::aead::{Aead, Generate, KeyInit};
use aes_gcm::aes::cipher::consts::U12;
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use serde::{Deserialize, Serialize};

/// Length of the AES-256 vault key in bytes.
pub const KEY_LEN: usize = 32;
/// Maximum number of credentials kept (oldest entries are dropped first).
pub const MAX_CREDENTIALS: usize = 200;
/// Longest accepted password / username / origin.
pub const MAX_PASSWORD_LEN: usize = 512;
pub const MAX_USERNAME_LEN: usize = 256;
pub const MAX_ORIGIN_LEN: usize = 255;

const NONCE_LEN: usize = 12;
const SEALED_VERSION: u8 = 1;

type Nonce12 = Nonce<U12>;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Credential {
    origin: String,
    username: String,
    password: String,
}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credential")
            .field("origin", &self.origin)
            .field("username", &self.username)
            .field("password", &"<redacted>")
            .finish()
    }
}

impl Drop for Credential {
    fn drop(&mut self) {
        // Best-effort wipe so the password does not linger in freed memory.
        // The buffer is owned exclusively and the length is unchanged.
        unsafe {
            self.password.as_bytes_mut().fill(0);
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Vault {
    #[serde(default)]
    entries: Vec<Credential>,
}

impl fmt::Debug for Vault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Vault")
            .field("entries", &self.entries.len())
            .finish()
    }
}

impl Vault {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Save (or replace the password of) a credential.
    ///
    /// Returns `false` and changes nothing when the origin is not allowed or a
    /// field is empty or too long.
    pub fn add(&mut self, origin: &str, username: &str, password: &str) -> bool {
        let origin = origin.trim();
        let username = username.trim();
        if !is_allowed_origin(origin)
            || password.is_empty()
            || password.len() > MAX_PASSWORD_LEN
            || username.len() > MAX_USERNAME_LEN
            || origin.len() > MAX_ORIGIN_LEN
        {
            return false;
        }
        self.entries
            .retain(|entry| !(entry.origin == origin && entry.username == username));
        self.entries.push(Credential {
            origin: origin.to_string(),
            username: username.to_string(),
            password: password.to_string(),
        });
        self.trim();
        true
    }

    /// Most recently saved credential for `origin`.
    pub fn lookup(&self, origin: &str) -> Option<(&str, &str)> {
        let origin = origin.trim();
        if !is_allowed_origin(origin) {
            return None;
        }
        self.entries
            .iter()
            .rev()
            .find(|entry| entry.origin == origin)
            .map(|entry| (entry.username.as_str(), entry.password.as_str()))
    }

    /// All stored `(origin, username)` pairs, most recent first. Passwords are
    /// never exposed here (the chrome and panels only ever see this list).
    pub fn list(&self) -> Vec<(&str, &str)> {
        self.entries
            .iter()
            .rev()
            .map(|entry| (entry.origin.as_str(), entry.username.as_str()))
            .collect()
    }

    /// Most recent credential for an exact `(origin, username)` pair.
    pub fn lookup_user(&self, origin: &str, username: &str) -> Option<(&str, &str)> {
        let origin = origin.trim();
        let username = username.trim();
        if !is_allowed_origin(origin) {
            return None;
        }
        self.entries
            .iter()
            .rev()
            .find(|entry| entry.origin == origin && entry.username == username)
            .map(|entry| (entry.username.as_str(), entry.password.as_str()))
    }

    /// Move an existing credential to the most recent position.
    /// Returns `true` when the order actually changed.
    pub fn touch(&mut self, origin: &str, username: &str) -> bool {
        let Some(index) = self
            .entries
            .iter()
            .position(|entry| entry.origin == origin && entry.username == username)
        else {
            return false;
        };
        if index == self.entries.len() - 1 {
            return false;
        }
        let entry = self.entries.remove(index);
        self.entries.push(entry);
        true
    }

    pub fn remove(&mut self, origin: &str, username: Option<&str>) -> bool {
        let origin = origin.trim();
        let before = self.entries.len();
        match username {
            Some(username) => self
                .entries
                .retain(|entry| !(entry.origin == origin && entry.username == username)),
            None => self.entries.retain(|entry| entry.origin != origin),
        }
        self.entries.len() != before
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    fn trim(&mut self) {
        if self.entries.len() > MAX_CREDENTIALS {
            let excess = self.entries.len() - MAX_CREDENTIALS;
            self.entries.drain(0..excess);
        }
    }

    fn sanitized(mut self) -> Self {
        self.entries.retain(|entry| {
            is_allowed_origin(&entry.origin)
                && !entry.password.is_empty()
                && entry.password.len() <= MAX_PASSWORD_LEN
                && entry.username.len() <= MAX_USERNAME_LEN
        });
        self.trim();
        self
    }
}

/// Whether credentials may be stored or filled for this origin.
///
/// HTTPS only, plus loopback HTTP for local development.
pub fn is_allowed_origin(origin: &str) -> bool {
    let trimmed = origin.trim();
    if trimmed.len() > MAX_ORIGIN_LEN {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(host) = lower.strip_prefix("https://") {
        return !host.is_empty() && !host.contains('/') && !host.chars().any(char::is_whitespace);
    }
    if let Some(rest) = lower.strip_prefix("http://") {
        let host = rest.split('/').next().unwrap_or(rest);
        return host == "localhost"
            || host.starts_with("localhost:")
            || host == "127.0.0.1"
            || host.starts_with("127.0.0.1:")
            || host == "[::1]"
            || host.starts_with("[::1]:");
    }
    false
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultError {
    /// Decryption failed: wrong key or tampered data.
    Crypto,
    /// The sealed envelope is malformed or unsupported.
    Format,
}

impl fmt::Display for VaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VaultError::Crypto => f.write_str("vault authentication failed"),
            VaultError::Format => f.write_str("invalid vault format"),
        }
    }
}

impl std::error::Error for VaultError {}

#[derive(Debug, Serialize, Deserialize)]
struct Sealed {
    version: u8,
    nonce: String,
    data: String,
}

/// Serialize and encrypt the vault; returns the JSON envelope to persist.
pub fn seal(vault: &Vault, key: &[u8; KEY_LEN]) -> Result<String, VaultError> {
    let cipher = Aes256Gcm::new(&Key::<Aes256Gcm>::from(*key));
    let nonce = Nonce12::generate();
    let plaintext = serde_json::to_vec(vault).map_err(|_| VaultError::Format)?;
    let ciphertext = cipher
        .encrypt(&nonce, plaintext.as_slice())
        .map_err(|_| VaultError::Crypto)?;
    let sealed = Sealed {
        version: SEALED_VERSION,
        nonce: B64.encode(nonce.as_slice()),
        data: B64.encode(ciphertext),
    };
    serde_json::to_string(&sealed).map_err(|_| VaultError::Format)
}

/// Decrypt and parse a sealed vault.
pub fn open(sealed_json: &str, key: &[u8; KEY_LEN]) -> Result<Vault, VaultError> {
    let sealed: Sealed = serde_json::from_str(sealed_json).map_err(|_| VaultError::Format)?;
    if sealed.version != SEALED_VERSION {
        return Err(VaultError::Format);
    }
    let nonce_bytes = B64
        .decode(sealed.nonce.as_bytes())
        .map_err(|_| VaultError::Format)?;
    if nonce_bytes.len() != NONCE_LEN {
        return Err(VaultError::Format);
    }
    let mut nonce_array = [0u8; NONCE_LEN];
    nonce_array.copy_from_slice(&nonce_bytes);
    let data = B64
        .decode(sealed.data.as_bytes())
        .map_err(|_| VaultError::Format)?;
    let cipher = Aes256Gcm::new(&Key::<Aes256Gcm>::from(*key));
    let nonce = Nonce12::from(nonce_array);
    let plaintext = cipher
        .decrypt(&nonce, data.as_slice())
        .map_err(|_| VaultError::Crypto)?;
    let vault: Vault = serde_json::from_slice(&plaintext).map_err(|_| VaultError::Format)?;
    Ok(vault.sanitized())
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; KEY_LEN] = [7u8; KEY_LEN];

    #[test]
    fn origins_must_be_https_or_loopback() {
        assert!(is_allowed_origin("https://example.com"));
        assert!(is_allowed_origin("https://sub.example.com:8443"));
        assert!(is_allowed_origin("http://localhost:3000"));
        assert!(is_allowed_origin("http://127.0.0.1:8080"));
        assert!(is_allowed_origin("http://[::1]:5173"));
        assert!(!is_allowed_origin("http://example.com"));
        assert!(!is_allowed_origin("https://"));
        assert!(!is_allowed_origin("https://example.com/path"));
        assert!(!is_allowed_origin("javascript:alert(1)"));
        assert!(!is_allowed_origin("file:///tmp/x"));
        assert!(!is_allowed_origin(""));
    }

    #[test]
    fn add_lookup_replace_remove() {
        let mut vault = Vault::default();
        assert!(vault.add("https://example.com", "ada", "first"));
        assert_eq!(vault.lookup("https://example.com"), Some(("ada", "first")));
        assert!(vault.add("https://example.com", "ada", "second"));
        assert_eq!(vault.len(), 1);
        assert_eq!(vault.lookup("https://example.com"), Some(("ada", "second")));
        assert!(vault.add("https://example.com", "bob", "bobpass"));
        assert_eq!(
            vault.lookup("https://example.com"),
            Some(("bob", "bobpass"))
        );
        assert!(vault.remove("https://example.com", Some("bob")));
        assert_eq!(vault.lookup("https://example.com"), Some(("ada", "second")));
        assert!(vault.remove("https://example.com", None));
        assert!(vault.is_empty());
        assert_eq!(vault.lookup("https://example.com"), None);
    }

    #[test]
    fn add_rejects_bad_origins_and_oversized_fields() {
        let mut vault = Vault::default();
        assert!(!vault.add("http://example.com", "ada", "pw"));
        assert!(!vault.add("https://example.com", "ada", ""));
        assert!(!vault.add("https://example.com", &"u".repeat(300), "pw"));
        assert!(!vault.add("https://example.com", "ada", &"p".repeat(600)));
        assert!(vault.is_empty());
    }

    #[test]
    fn lookup_ignores_disallowed_origins() {
        let mut vault = Vault::default();
        assert!(vault.add("https://example.com", "ada", "pw"));
        assert_eq!(vault.lookup("http://example.com"), None);
    }

    #[test]
    fn capacity_drops_oldest_entries() {
        let mut vault = Vault::default();
        for i in 0..(MAX_CREDENTIALS + 5) {
            assert!(vault.add(&format!("https://e{i}.example"), "u", "p"));
        }
        assert_eq!(vault.len(), MAX_CREDENTIALS);
        assert_eq!(vault.lookup("https://e0.example"), None);
        assert_eq!(
            vault.lookup(&format!("https://e{}.example", MAX_CREDENTIALS + 4)),
            Some(("u", "p"))
        );
    }

    #[test]
    fn seal_open_round_trip() {
        let mut vault = Vault::default();
        vault.add("https://example.com", "ada", "s3cret-password");
        let sealed = seal(&vault, &KEY).unwrap();
        assert!(!sealed.contains("s3cret-password"));
        assert!(!sealed.contains("ada"));
        assert!(!sealed.contains("example.com"));
        let opened = open(&sealed, &KEY).unwrap();
        assert_eq!(
            opened.lookup("https://example.com"),
            Some(("ada", "s3cret-password"))
        );
    }

    #[test]
    fn wrong_key_is_rejected() {
        let mut vault = Vault::default();
        vault.add("https://example.com", "ada", "pw");
        let sealed = seal(&vault, &KEY).unwrap();
        let other = [9u8; KEY_LEN];
        assert_eq!(open(&sealed, &other), Err(VaultError::Crypto));
    }

    #[test]
    fn tampered_data_is_rejected() {
        let mut vault = Vault::default();
        vault.add("https://example.com", "ada", "pw");
        let sealed = seal(&vault, &KEY).unwrap();
        let mut envelope: serde_json::Value = serde_json::from_str(&sealed).unwrap();
        // Flip one bit in the middle of the ciphertext bytes (deterministic:
        // changing base64 characters can hit padding-only bits).
        let mut bytes = B64.decode(envelope["data"].as_str().unwrap()).unwrap();
        let middle = bytes.len() / 2;
        bytes[middle] ^= 0x01;
        envelope["data"] = serde_json::Value::String(B64.encode(&bytes));
        let tampered = envelope.to_string();
        assert_eq!(open(&tampered, &KEY), Err(VaultError::Crypto));
    }

    #[test]
    fn malformed_envelopes_are_rejected() {
        assert_eq!(open("not json", &KEY), Err(VaultError::Format));
        assert_eq!(
            open(r#"{"version":2,"nonce":"AA==","data":"AA=="}"#, &KEY),
            Err(VaultError::Format)
        );
        assert_eq!(
            open(r#"{"version":1,"nonce":"AA==","data":"AA=="}"#, &KEY),
            Err(VaultError::Format)
        );
    }

    #[test]
    fn open_sanitizes_injected_entries() {
        let mut vault = Vault::default();
        vault.add("https://ok.example", "ada", "pw");
        let mut raw = serde_json::to_vec(&vault).unwrap();
        let mut evil: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        evil["entries"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "origin": "http://insecure.example",
                "username": "x",
                "password": "y"
            }));
        raw = serde_json::to_vec(&evil).unwrap();
        let cipher = Aes256Gcm::new(&Key::<Aes256Gcm>::from(KEY));
        let nonce = Nonce12::generate();
        let data = cipher.encrypt(&nonce, raw.as_slice()).unwrap();
        let sealed = serde_json::json!({
            "version": 1,
            "nonce": B64.encode(nonce.as_slice()),
            "data": B64.encode(data),
        })
        .to_string();
        let opened = open(&sealed, &KEY).unwrap();
        assert_eq!(opened.len(), 1);
        assert_eq!(opened.lookup("https://ok.example"), Some(("ada", "pw")));
    }

    #[test]
    fn list_and_lookup_user_support_multiple_accounts() {
        let mut vault = Vault::default();
        assert!(vault.add("https://example.com", "ada", "first"));
        assert!(vault.add("https://example.com", "bob", "second"));
        assert!(vault.add("https://other.example", "zoe", "third"));

        assert_eq!(
            vault.list(),
            vec![
                ("https://other.example", "zoe"),
                ("https://example.com", "bob"),
                ("https://example.com", "ada"),
            ]
        );
        assert_eq!(vault.lookup("https://example.com"), Some(("bob", "second")));
        assert_eq!(
            vault.lookup_user("https://example.com", "ada"),
            Some(("ada", "first"))
        );
        assert_eq!(vault.lookup_user("https://example.com", "carol"), None);
        assert_eq!(vault.lookup_user("http://example.com", "ada"), None);
    }

    #[test]
    fn touch_promotes_a_credential_to_most_recent() {
        let mut vault = Vault::default();
        vault.add("https://example.com", "ada", "first");
        vault.add("https://example.com", "bob", "second");
        assert!(!vault.touch("https://example.com", "bob"));
        assert!(vault.touch("https://example.com", "ada"));
        assert_eq!(vault.lookup("https://example.com"), Some(("ada", "first")));
        assert!(!vault.touch("https://example.com", "nobody"));
    }

    #[test]
    fn debug_output_never_contains_passwords() {
        let mut vault = Vault::default();
        vault.add("https://example.com", "ada", "top-secret");
        let text = format!("{vault:?}");
        assert!(!text.contains("top-secret"));
        let entries = format!("{:?}", vault.entries);
        assert!(!entries.contains("top-secret"));
        assert!(entries.contains("<redacted>"));
    }
}
