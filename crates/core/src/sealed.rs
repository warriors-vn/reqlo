//! Password-protected exports: the whole file encrypted (AES-256-GCM) with
//! a key drawn from a password (PBKDF2-HMAC-SHA256), so it can carry the
//! secrets a plain export leaves out. The file is JSON saying how it was
//! sealed, so it can be told apart and opened.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;

const KIND: &str = "reqlo-sealed-export";
/// OWASP's count for PBKDF2-HMAC-SHA256.
pub const ITERATIONS: u32 = 600_000;

#[derive(Serialize, Deserialize)]
struct Envelope {
    kind: String,
    version: u32,
    kdf: String,
    iterations: u32,
    salt: String,
    nonce: String,
    data: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum OpenError {
    WrongPassword,
    Malformed(String),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::WrongPassword => f.write_str("wrong password, or the file was changed"),
            OpenError::Malformed(e) => write!(f, "not a sealed export: {e}"),
        }
    }
}

fn key(password: &str, salt: &[u8], iterations: u32) -> Result<LessSafeKey, OpenError> {
    let rounds = NonZeroU32::new(iterations).ok_or_else(|| OpenError::Malformed("no iterations".into()))?;
    let mut bytes = [0u8; 32];
    ring::pbkdf2::derive(ring::pbkdf2::PBKDF2_HMAC_SHA256, rounds, salt, password.as_bytes(), &mut bytes);
    let unbound = UnboundKey::new(&AES_256_GCM, &bytes).map_err(|_| OpenError::Malformed("key".into()))?;
    Ok(LessSafeKey::new(unbound))
}

/// Whether `text` is a sealed export.
pub fn is_sealed(text: &str) -> bool {
    let head = text.trim_start();
    head.starts_with('{')
        && serde_json::from_str::<serde_json::Value>(text)
            .ok()
            .is_some_and(|v| v.get("kind").and_then(|k| k.as_str()) == Some(KIND))
}

pub fn seal(plain: &str, password: &str) -> String {
    seal_with(plain, password, ITERATIONS)
}

fn seal_with(plain: &str, password: &str, iterations: u32) -> String {
    let rng = SystemRandom::new();
    let (mut salt, mut nonce) = ([0u8; 16], [0u8; 12]);
    rng.fill(&mut salt).expect("system randomness");
    rng.fill(&mut nonce).expect("system randomness");
    let key = key(password, &salt, iterations).expect("a valid key");
    let mut data = plain.as_bytes().to_vec();
    key.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(KIND), &mut data)
        .expect("sealing never fails for this size");
    let envelope = Envelope {
        kind: KIND.into(),
        version: 1,
        kdf: "pbkdf2-sha256".into(),
        iterations,
        salt: B64.encode(salt),
        nonce: B64.encode(nonce),
        data: B64.encode(data),
    };
    serde_json::to_string_pretty(&envelope).expect("an envelope serializes")
}

pub fn open(text: &str, password: &str) -> Result<String, OpenError> {
    let bad = |e: &dyn std::fmt::Display| OpenError::Malformed(e.to_string());
    let envelope: Envelope = serde_json::from_str(text).map_err(|e| bad(&e))?;
    if envelope.kind != KIND || envelope.version != 1 || envelope.kdf != "pbkdf2-sha256" {
        return Err(OpenError::Malformed("an unknown kind or version".into()));
    }
    let salt = B64.decode(&envelope.salt).map_err(|e| bad(&e))?;
    let nonce: [u8; 12] =
        B64.decode(&envelope.nonce).map_err(|e| bad(&e))?.try_into().map_err(|_| bad(&"a bad nonce"))?;
    let mut data = B64.decode(&envelope.data).map_err(|e| bad(&e))?;
    let key = key(password, &salt, envelope.iterations)?;
    let plain = key
        .open_in_place(Nonce::assume_unique_for_key(nonce), Aad::from(KIND), &mut data)
        .map_err(|_| OpenError::WrongPassword)?;
    String::from_utf8(plain.to_vec()).map_err(|e| bad(&e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_with_the_right_password_only() {
        let text = seal_with("{\"secret\":\"s3cr3t\"}", "correct horse", 1000);
        assert!(is_sealed(&text));
        assert!(!text.contains("s3cr3t"));
        assert_eq!(open(&text, "correct horse").unwrap(), "{\"secret\":\"s3cr3t\"}");
        assert_eq!(open(&text, "wrong"), Err(OpenError::WrongPassword));
        let tampered = text.replace("\"iterations\": 1000", "\"iterations\": 1001");
        assert_eq!(open(&tampered, "correct horse"), Err(OpenError::WrongPassword));
        assert!(!is_sealed("{\"workspace\":{}}"));
        assert!(matches!(open("{}", "x"), Err(OpenError::Malformed(_))));
    }
}
