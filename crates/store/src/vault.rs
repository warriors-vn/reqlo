//! Secrets at rest. Secret variables and auth credentials are encrypted
//! (XChaCha20-Poly1305) before a document reaches SQLite, with a key kept
//! in the OS keyring: Secret Service on Linux, Keychain on macOS,
//! Credential Manager on Windows. The database file alone then holds no
//! secret in the clear. One key per database, so the keyring is asked once
//! at startup rather than on every save.
//!
//! Where there's no keyring (a server without Secret Service, say), the
//! values are stored as they always were, and [`Status`] says so.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD_NO_PAD as B64;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde_json::Value;

/// Marks an encrypted value; no value someone types starts with it.
const PREFIX: &str = "\u{1}reqlo-sealed:1:";
const SERVICE: &str = "reqlo";

/// Where secrets are kept, for Settings to say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Encrypted, with the key in the OS keyring.
    Keyring,
    /// Encrypted with a key that lives only as long as this process (tests
    /// and headless runs, which must not touch the real keyring).
    Memory,
    /// In the clear: no keyring, or it's turned off. The reason, for the user.
    Plain(String),
}

pub struct Vault {
    cipher: Option<XChaCha20Poly1305>,
    pub status: Status,
    /// Encrypted values that couldn't be opened (the key was lost).
    pub unreadable: std::cell::Cell<usize>,
}

impl Vault {
    pub fn plain(reason: impl Into<String>) -> Self {
        Self { cipher: None, status: Status::Plain(reason.into()), unreadable: Default::default() }
    }

    fn with_key(key: &[u8], status: Status) -> Self {
        let cipher = XChaCha20Poly1305::new_from_slice(key).expect("a 32-byte key");
        Self { cipher: Some(cipher), status, unreadable: Default::default() }
    }

    /// The same key, for another connection to the same database.
    pub fn share(&self) -> Self {
        Self { cipher: self.cipher.clone(), status: self.status.clone(), unreadable: Default::default() }
    }

    /// A key that lives in this process only.
    pub fn memory() -> Self {
        Self::with_key(&random::<32>(), Status::Memory)
    }

    /// The database's key from the OS keyring, made on first use. `account`
    /// tells databases apart. Should the key go missing, a new one is made;
    /// values sealed with the old one then read back empty, and are counted
    /// in `unreadable`.
    pub fn keyring(account: &str) -> Self {
        let entry = match keyring::Entry::new(SERVICE, account) {
            Ok(e) => e,
            Err(e) => return Self::plain(format!("the system keyring isn't available ({e})")),
        };
        match entry.get_password() {
            Ok(text) => match B64.decode(text.trim()) {
                Ok(key) if key.len() == 32 => Self::with_key(&key, Status::Keyring),
                _ => Self::plain("the key in the system keyring is damaged"),
            },
            Err(keyring::Error::NoEntry) => {
                let key = random::<32>();
                match entry.set_password(&B64.encode(key)) {
                    Ok(()) => Self::with_key(&key, Status::Keyring),
                    Err(e) => Self::plain(format!("the system keyring refused a new key ({e})")),
                }
            }
            Err(e) => Self::plain(format!("the system keyring isn't available ({e})")),
        }
    }

    pub fn encrypts(&self) -> bool {
        self.cipher.is_some()
    }

    fn seal(&self, plain: &str) -> Option<String> {
        let cipher = self.cipher.as_ref()?;
        let nonce = random::<24>();
        let sealed = cipher.encrypt(&XNonce::from(nonce), plain.as_bytes()).ok()?;
        let mut bytes = nonce.to_vec();
        bytes.extend(sealed);
        Some(format!("{PREFIX}{}", B64.encode(bytes)))
    }

    fn open(&self, sealed: &str) -> Option<String> {
        let bytes = B64.decode(sealed.strip_prefix(PREFIX)?).ok()?;
        let (nonce, body) = bytes.split_at_checked(24)?;
        let nonce: [u8; 24] = nonce.try_into().ok()?;
        let plain = self.cipher.as_ref()?.decrypt(&XNonce::from(nonce), body).ok()?;
        String::from_utf8(plain).ok()
    }

    /// Encrypts the secrets in a document about to be stored.
    pub fn seal_doc(&self, doc: &mut Value) {
        if self.encrypts() {
            visit(doc, false, &mut |s| {
                if let Some(sealed) = self.seal(s) {
                    *s = sealed;
                }
            });
        }
    }

    /// Decrypts what [`seal_doc`](Self::seal_doc) encrypted. A value that
    /// can't be opened comes back empty, and is counted.
    pub fn open_doc(&self, doc: &mut Value) {
        open_all(doc, &mut |s| {
            *s = match self.open(s) {
                Some(plain) => plain,
                None => {
                    self.unreadable.set(self.unreadable.get() + 1);
                    String::new()
                }
            }
        });
    }
}

/// Whether stored text holds any encrypted value.
pub fn has_sealed(body: &str) -> bool {
    body.contains("\\u0001reqlo-sealed:")
}

fn random<const N: usize>() -> [u8; N] {
    let mut out = [0; N];
    getrandom::fill(&mut out).expect("the OS random source");
    out
}

/// Auth fields that hold credentials.
const AUTH_SECRETS: [&str; 8] =
    ["password", "token", "value", "clientSecret", "accessToken", "refreshToken", "secretKey", "sessionToken"];

/// A value that only names a variable holds nothing worth hiding.
fn only_a_reference(s: &str) -> bool {
    let t = s.trim();
    t.is_empty() || (t.starts_with("{{") && t.ends_with("}}") && t[2..t.len() - 2].find("}}").is_none())
}

/// Calls `f` on every secret string in a document: the value of a variable
/// marked secret, and the credential fields of an auth (anywhere under an
/// `auth` key).
fn visit(v: &mut Value, in_auth: bool, f: &mut impl FnMut(&mut String)) {
    match v {
        Value::Object(map) => {
            let secret_kv = map.get("secret").and_then(Value::as_bool) == Some(true) && map.contains_key("key");
            for (k, child) in map.iter_mut() {
                match child {
                    Value::String(s) if !s.starts_with(PREFIX) && !only_a_reference(s) => {
                        if (secret_kv && k == "value") || (in_auth && AUTH_SECRETS.contains(&k.as_str())) {
                            f(s);
                        }
                    }
                    _ => visit(child, in_auth || k == "auth", f),
                }
            }
        }
        Value::Array(list) => list.iter_mut().for_each(|x| visit(x, in_auth, f)),
        _ => {}
    }
}

fn open_all(v: &mut Value, f: &mut impl FnMut(&mut String)) {
    match v {
        Value::String(s) if s.starts_with(PREFIX) => f(s),
        Value::Object(map) => map.values_mut().for_each(|x| open_all(x, f)),
        Value::Array(list) => list.iter_mut().for_each(|x| open_all(x, f)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn seals_only_secrets() {
        let vault = Vault::memory();
        let doc = json!({
            "variables": [
                {"id": "1", "key": "token", "value": "s3cret", "secret": true},
                {"id": "2", "key": "base", "value": "http://x", "enabled": true},
                {"id": "3", "key": "ref", "value": "{{other}}", "secret": true}
            ],
            "auth": {"type": "basic", "username": "ann", "password": "pw",
                     "oauth2": {"clientId": "c", "clientSecret": "cs", "cachedToken": {"accessToken": "at"}}},
            "headers": [{"key": "token", "value": "plain"}]
        });
        let mut sealed = doc.clone();
        vault.seal_doc(&mut sealed);
        let text = sealed.to_string();
        for hidden in ["s3cret", "\"pw\"", "\"cs\"", "\"at\""] {
            assert!(!text.contains(hidden), "{hidden} in {text}");
        }
        for kept in ["http://x", "{{other}}", "\"ann\"", "\"plain\"", "\"c\""] {
            assert!(text.contains(kept), "{kept} missing from {text}");
        }
        assert!(has_sealed(&text));
        // Sealing twice changes nothing.
        let mut again = sealed.clone();
        vault.seal_doc(&mut again);
        assert_eq!(again, sealed);
        vault.open_doc(&mut sealed);
        assert_eq!(sealed, doc);

        // Another key can't open them: they come back empty, counted.
        let other = Vault::memory();
        let mut lost: Value = serde_json::from_str(&text).unwrap();
        other.open_doc(&mut lost);
        assert_eq!(lost["auth"]["password"], "");
        assert_eq!(other.unreadable.get(), 4);
        assert!(!Vault::plain("off").encrypts());
    }
}
