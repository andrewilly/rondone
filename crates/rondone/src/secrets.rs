//! Storage for the credential vault key.
//!
//! The 32-byte AES key never appears in the vault file. It lives in
//! `vault.key` next to it, hex-encoded, and is restricted to the current user:
//! mode 0600 on Unix (macOS/Linux), the per-user profile ACLs on Windows.
//!
//! This is deliberately dependency-free and never shows an OS prompt: on any
//! failure the vault stays disabled instead of falling back to something
//! unprotected.

use std::fs;
use std::path::{Path, PathBuf};

use rondone_core::vault::KEY_LEN;

const KEY_FILE: &str = "vault.key";

/// Path of the key file inside `config_dir`.
pub fn key_path(config_dir: &Path) -> PathBuf {
    config_dir.join(KEY_FILE)
}

/// Load the vault key, generating and storing a new one on first use.
pub fn load_or_create_key(config_dir: &Path) -> Result<[u8; KEY_LEN], String> {
    let path = key_path(config_dir);
    match fs::read_to_string(&path) {
        Ok(text) => {
            let text = text.trim();
            if text.is_empty() {
                Err("vault key file is empty".to_string())
            } else {
                decode_key(text)
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let key = generate_key()?;
            store_key(&path, &encode_hex(&key))?;
            Ok(key)
        }
        Err(err) => Err(format!("cannot read vault key: {err}")),
    }
}

fn store_key(path: &Path, value: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("cannot create config directory: {err}"))?;
    }
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .map_err(|err| format!("cannot write vault key: {err}"))?;
        file.write_all(value.as_bytes())
            .map_err(|err| format!("cannot write vault key: {err}"))?;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        Ok(())
    }
    #[cfg(not(unix))]
    {
        fs::write(path, value).map_err(|err| format!("cannot write vault key: {err}"))
    }
}

fn generate_key() -> Result<[u8; KEY_LEN], String> {
    let mut key = [0u8; KEY_LEN];
    getrandom::fill(&mut key).map_err(|err| format!("cannot read random bytes: {err}"))?;
    Ok(key)
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn decode_key(hex: &str) -> Result<[u8; KEY_LEN], String> {
    let hex = hex.trim();
    let bytes = hex.as_bytes();
    if bytes.len() != KEY_LEN * 2 {
        return Err("vault key has an unexpected length".to_string());
    }
    let mut key = [0u8; KEY_LEN];
    for (i, chunk) in bytes.chunks_exact(2).enumerate() {
        let text =
            std::str::from_utf8(chunk).map_err(|_| "vault key is not valid hex".to_string())?;
        key[i] =
            u8::from_str_radix(text, 16).map_err(|_| "vault key is not valid hex".to_string())?;
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let mut path = std::env::temp_dir();
        path.push(format!("rondone-secrets-{}-{}", std::process::id(), name));
        path
    }

    #[test]
    fn hex_round_trip() {
        let key = [0xab_u8; KEY_LEN];
        let hex = encode_hex(&key);
        assert_eq!(hex.len(), KEY_LEN * 2);
        assert_eq!(decode_key(&hex).unwrap(), key);
        assert_eq!(decode_key(&format!("  {hex}\n")).unwrap(), key);
    }

    #[test]
    fn decode_rejects_bad_input() {
        assert!(decode_key("zz").is_err());
        assert!(decode_key(&"ab".repeat(KEY_LEN + 1)).is_err());
        assert!(decode_key(&"gg".repeat(KEY_LEN)).is_err());
    }

    #[test]
    fn key_is_created_once_and_reused() {
        let dir = temp_dir("create");
        let _ = fs::remove_dir_all(&dir);
        let first = load_or_create_key(&dir).unwrap();
        let second = load_or_create_key(&dir).unwrap();
        assert_eq!(first, second);
        assert_eq!(first.len(), KEY_LEN);
        let stored = fs::read_to_string(key_path(&dir)).unwrap();
        assert_eq!(stored, encode_hex(&first));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(key_path(&dir)).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_key_file_is_an_error() {
        let dir = temp_dir("corrupt");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(key_path(&dir), "not-hex").unwrap();
        assert!(load_or_create_key(&dir).is_err());
        assert_eq!(fs::read_to_string(key_path(&dir)).unwrap(), "not-hex");
        let _ = fs::remove_dir_all(&dir);
    }
}
