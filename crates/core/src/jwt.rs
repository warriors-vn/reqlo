//! JSON Web Tokens, signed as a request goes out: HMAC with a shared
//! secret, or RSA and ECDSA with a PEM private key.

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use hmac::{Hmac, KeyInit, Mac};
use ring::rand::SystemRandom;
use ring::signature::{self, EcdsaKeyPair, RsaKeyPair};
use rustls_pki_types::PrivateKeyDer;
use rustls_pki_types::pem::PemObject as _;
use serde_json::{Map, Value};

use crate::model::{JwtAlgorithm, JwtAuth};

/// The token for `jwt`, whose fields already have their variables filled in.
/// `now` is in seconds.
pub fn sign(jwt: &JwtAuth, now: i64) -> Result<String, String> {
    let mut header = Map::new();
    header.insert("alg".into(), jwt.algorithm.as_str().into());
    header.insert("typ".into(), "JWT".into());
    for (k, v) in object(&jwt.header, "header")? {
        header.insert(k, v);
    }
    // What the token claims is up to the payload, apart from the algorithm.
    header.insert("alg".into(), jwt.algorithm.as_str().into());

    let mut claims = object(&jwt.payload, "payload")?;
    if jwt.issued_at {
        claims.entry("iat").or_insert(now.into());
    }
    if jwt.expires_in > 0 {
        claims.entry("exp").or_insert((now + jwt.expires_in as i64).into());
    }

    let input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(Value::Object(header).to_string()),
        URL_SAFE_NO_PAD.encode(Value::Object(claims).to_string())
    );
    let signature = signature(jwt, input.as_bytes())?;
    Ok(format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature)))
}

/// A JSON object from text; empty text is an empty object.
fn object(text: &str, what: &str) -> Result<Map<String, Value>, String> {
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_str(text) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => Err(format!("The JWT {what} must be a JSON object, like {{\"sub\": \"me\"}}.")),
        Err(e) => Err(format!("The JWT {what} isn't valid JSON: {e}")),
    }
}

fn signature(jwt: &JwtAuth, input: &[u8]) -> Result<Vec<u8>, String> {
    fn mac<M: Mac + KeyInit>(key: &[u8], input: &[u8]) -> Vec<u8> {
        let mut mac = <M as KeyInit>::new_from_slice(key).expect("HMAC takes a key of any length");
        mac.update(input);
        mac.finalize().into_bytes().to_vec()
    }
    let algorithm = jwt.algorithm;
    if algorithm.is_hmac() {
        let key = if jwt.secret_base64 {
            STANDARD
                .decode(jwt.secret.trim())
                .or_else(|_| URL_SAFE_NO_PAD.decode(jwt.secret.trim().trim_end_matches('=')))
                .map_err(|_| "The JWT secret is marked as Base64 but isn't.".to_owned())?
        } else {
            jwt.secret.as_bytes().to_vec()
        };
        if key.is_empty() {
            return Err("The JWT needs a secret to sign with.".into());
        }
        return Ok(match algorithm {
            JwtAlgorithm::HS256 => mac::<Hmac<sha2::Sha256>>(&key, input),
            JwtAlgorithm::HS384 => mac::<Hmac<sha2::Sha384>>(&key, input),
            _ => mac::<Hmac<sha2::Sha512>>(&key, input),
        });
    }

    if jwt.secret.trim().is_empty() {
        return Err(format!("{} signs with a private key: paste one in PEM form.", algorithm.as_str()));
    }
    let key = PrivateKeyDer::from_pem_slice(jwt.secret.trim().as_bytes())
        .map_err(|_| "The JWT key isn't a PEM private key (-----BEGIN PRIVATE KEY-----).".to_owned())?;
    let rng = SystemRandom::new();
    match algorithm {
        JwtAlgorithm::RS256 | JwtAlgorithm::RS384 | JwtAlgorithm::RS512 => {
            let pair = match &key {
                PrivateKeyDer::Pkcs8(der) => RsaKeyPair::from_pkcs8(der.secret_pkcs8_der()),
                PrivateKeyDer::Pkcs1(der) => RsaKeyPair::from_der(der.secret_pkcs1_der()),
                _ => return Err("RS* needs an RSA private key.".into()),
            }
            .map_err(|e| format!("The JWT key isn't a usable RSA private key: {e}"))?;
            let padding: &dyn signature::RsaEncoding = match algorithm {
                JwtAlgorithm::RS256 => &signature::RSA_PKCS1_SHA256,
                JwtAlgorithm::RS384 => &signature::RSA_PKCS1_SHA384,
                _ => &signature::RSA_PKCS1_SHA512,
            };
            let mut out = vec![0; pair.public().modulus_len()];
            pair.sign(padding, &rng, input, &mut out).map_err(|_| "Couldn't sign the JWT.".to_owned())?;
            Ok(out)
        }
        _ => {
            let PrivateKeyDer::Pkcs8(der) = &key else {
                return Err("ES* needs a PKCS#8 key (-----BEGIN PRIVATE KEY-----); convert one with \
                            `openssl pkcs8 -topk8 -nocrypt -in key.pem`."
                    .into());
            };
            let (curve, name) = if algorithm == JwtAlgorithm::ES256 {
                (&signature::ECDSA_P256_SHA256_FIXED_SIGNING, "P-256")
            } else {
                (&signature::ECDSA_P384_SHA384_FIXED_SIGNING, "P-384")
            };
            let pair = EcdsaKeyPair::from_pkcs8(curve, der.secret_pkcs8_der(), &rng)
                .map_err(|e| format!("The JWT key isn't a {name} private key: {e}"))?;
            let signed = pair.sign(&rng, input).map_err(|_| "Couldn't sign the JWT.".to_owned())?;
            Ok(signed.as_ref().to_vec())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::KeyPair as _;

    const RSA_PKCS8: &str = include_str!("../testdata/jwt-test-rsa-pkcs8.pem");
    const RSA_PKCS1: &str = include_str!("../testdata/jwt-test-rsa-pkcs1.pem");
    const P256: &str = include_str!("../testdata/jwt-test-p256.pem");

    fn parts(token: &str) -> (Value, Value, Vec<u8>, String) {
        let pieces: Vec<_> = token.split('.').collect();
        assert_eq!(pieces.len(), 3, "{token}");
        let json = |p: &str| serde_json::from_slice(&URL_SAFE_NO_PAD.decode(p).unwrap()).unwrap();
        (
            json(pieces[0]),
            json(pieces[1]),
            URL_SAFE_NO_PAD.decode(pieces[2]).unwrap(),
            format!("{}.{}", pieces[0], pieces[1]),
        )
    }

    #[test]
    fn hs256_matches_the_well_known_example() {
        let jwt = JwtAuth {
            secret: "your-256-bit-secret".into(),
            payload: r#"{"sub":"1234567890","name":"John Doe","iat":1516239022}"#.into(),
            ..JwtAuth::default()
        };
        assert_eq!(
            sign(&jwt, 1_700_000_000).unwrap(),
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.\
             eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4gRG9lIiwiaWF0IjoxNTE2MjM5MDIyfQ.\
             SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c"
        );
    }

    #[test]
    fn times_and_header_fields_are_added() {
        let jwt = JwtAuth {
            algorithm: JwtAlgorithm::HS512,
            secret: STANDARD.encode("s3cret"),
            secret_base64: true,
            payload: r#"{"sub":"ann"}"#.into(),
            header: r#"{"kid":"k1","alg":"none"}"#.into(),
            expires_in: 600,
            ..JwtAuth::default()
        };
        let (header, claims, sig, input) = parts(&sign(&jwt, 1000).unwrap());
        assert_eq!(header, serde_json::json!({"alg": "HS512", "typ": "JWT", "kid": "k1"}));
        assert_eq!(claims, serde_json::json!({"sub": "ann", "iat": 1000, "exp": 1600}));
        let mut mac = <Hmac<sha2::Sha512> as KeyInit>::new_from_slice(b"s3cret").unwrap();
        mac.update(input.as_bytes());
        assert_eq!(sig, mac.finalize().into_bytes().to_vec());
    }

    #[test]
    fn rsa_keys_in_either_pem_form_sign() {
        for pem in [RSA_PKCS8, RSA_PKCS1] {
            let jwt = JwtAuth { algorithm: JwtAlgorithm::RS256, secret: pem.into(), ..JwtAuth::default() };
            let (_, _, sig, input) = parts(&sign(&jwt, 5).unwrap());
            let key = match PrivateKeyDer::from_pem_slice(pem.as_bytes()).unwrap() {
                PrivateKeyDer::Pkcs8(d) => RsaKeyPair::from_pkcs8(d.secret_pkcs8_der()).unwrap(),
                PrivateKeyDer::Pkcs1(d) => RsaKeyPair::from_der(d.secret_pkcs1_der()).unwrap(),
                _ => unreachable!(),
            };
            signature::UnparsedPublicKey::new(&signature::RSA_PKCS1_2048_8192_SHA256, key.public_key().as_ref())
                .verify(input.as_bytes(), &sig)
                .expect("a valid RS256 signature");
        }
    }

    #[test]
    fn es256_signs_with_a_raw_r_and_s() {
        let jwt = JwtAuth { algorithm: JwtAlgorithm::ES256, secret: P256.into(), ..JwtAuth::default() };
        let (_, _, sig, input) = parts(&sign(&jwt, 5).unwrap());
        assert_eq!(sig.len(), 64);
        let PrivateKeyDer::Pkcs8(der) = PrivateKeyDer::from_pem_slice(P256.as_bytes()).unwrap() else { panic!() };
        let pair = EcdsaKeyPair::from_pkcs8(
            &signature::ECDSA_P256_SHA256_FIXED_SIGNING,
            der.secret_pkcs8_der(),
            &SystemRandom::new(),
        )
        .unwrap();
        signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, pair.public_key().as_ref())
            .verify(input.as_bytes(), &sig)
            .expect("a valid ES256 signature");
    }

    #[test]
    fn mistakes_are_explained() {
        let err = |jwt: JwtAuth| sign(&jwt, 0).unwrap_err();
        assert!(err(JwtAuth::default()).contains("needs a secret"));
        assert!(
            err(JwtAuth { secret: "x".into(), payload: "[1]".into(), ..JwtAuth::default() }).contains("JSON object")
        );
        assert!(
            err(JwtAuth { secret: "x".into(), payload: "{".into(), ..JwtAuth::default() }).contains("isn't valid JSON")
        );
        assert!(
            err(JwtAuth { algorithm: JwtAlgorithm::RS256, secret: "nope".into(), ..JwtAuth::default() })
                .contains("isn't a PEM private key")
        );
        assert!(
            err(JwtAuth { algorithm: JwtAlgorithm::ES384, secret: P256.into(), ..JwtAuth::default() })
                .contains("P-384")
        );
        assert!(
            err(JwtAuth { algorithm: JwtAlgorithm::RS256, secret: P256.into(), ..JwtAuth::default() }).contains("RSA")
        );
    }
}
