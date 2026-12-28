//! HTTP Digest authentication (RFC 7616): answering a server's
//! `WWW-Authenticate: Digest …` challenge with an `Authorization` header.

use md5::Md5;
use sha2::{Digest as _, Sha256};

/// The parameters of a Digest challenge this client can answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Challenge {
    pub realm: String,
    pub nonce: String,
    pub opaque: Option<String>,
    pub algorithm: Algorithm,
    /// `None` for an RFC 2069 server, which sends no `qop`.
    pub qop: Option<Qop>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Algorithm {
    Md5,
    Md5Sess,
    Sha256,
    Sha256Sess,
}

impl Algorithm {
    fn name(self) -> &'static str {
        match self {
            Self::Md5 => "MD5",
            Self::Md5Sess => "MD5-sess",
            Self::Sha256 => "SHA-256",
            Self::Sha256Sess => "SHA-256-sess",
        }
    }

    fn hash(self, data: &str) -> String {
        match self {
            Self::Md5 | Self::Md5Sess => hex(&Md5::digest(data.as_bytes())),
            Self::Sha256 | Self::Sha256Sess => hex(&Sha256::digest(data.as_bytes())),
        }
    }

    fn hash_bytes(self, data: &[u8]) -> String {
        match self {
            Self::Md5 | Self::Md5Sess => hex(&Md5::digest(data)),
            Self::Sha256 | Self::Sha256Sess => hex(&Sha256::digest(data)),
        }
    }

    fn session(self) -> bool {
        matches!(self, Self::Md5Sess | Self::Sha256Sess)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Qop {
    Auth,
    /// The body is hashed into the answer too.
    AuthInt,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The Digest challenge with the strongest algorithm this client knows among
/// the `WWW-Authenticate` values, or `None` when there's none to answer.
pub fn pick(values: &[&str]) -> Option<Challenge> {
    values.iter().flat_map(|v| challenges(v)).filter_map(|params| challenge(&params)).max_by_key(|c| {
        match c.algorithm {
            Algorithm::Sha256 | Algorithm::Sha256Sess => 1,
            Algorithm::Md5 | Algorithm::Md5Sess => 0,
        }
    })
}

fn challenge(params: &[(String, String)]) -> Option<Challenge> {
    let get = |name: &str| params.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone());
    let algorithm = match get("algorithm").as_deref().map(str::to_ascii_uppercase).as_deref() {
        None | Some("MD5") => Algorithm::Md5,
        Some("MD5-SESS") => Algorithm::Md5Sess,
        Some("SHA-256") => Algorithm::Sha256,
        Some("SHA-256-SESS") => Algorithm::Sha256Sess,
        Some(_) => return None,
    };
    let qop = match get("qop") {
        None => None,
        Some(list) => {
            let offered: Vec<String> = list.split(',').map(|q| q.trim().to_ascii_lowercase()).collect();
            if offered.iter().any(|q| q == "auth") {
                Some(Qop::Auth)
            } else if offered.iter().any(|q| q == "auth-int") {
                Some(Qop::AuthInt)
            } else {
                return None;
            }
        }
    };
    Some(Challenge {
        realm: get("realm").unwrap_or_default(),
        nonce: get("nonce")?,
        opaque: get("opaque"),
        algorithm,
        qop,
    })
}

/// Every Digest challenge in one header value, as its parameters. A value
/// may hold several challenges (`Basic realm="a", Digest realm="b", …`).
fn challenges(value: &str) -> Vec<Vec<(String, String)>> {
    let mut out: Vec<Vec<(String, String)>> = Vec::new();
    let mut digest = false;
    let mut rest = value.trim();
    while !rest.is_empty() {
        rest = rest.trim_start_matches([',', ' ', '\t']);
        let token_end = rest.find(|c: char| c == '=' || c == ',' || c.is_whitespace()).unwrap_or(rest.len());
        let token = &rest[..token_end];
        let after = rest[token_end..].trim_start();
        if let Some(value_start) = after.strip_prefix('=') {
            // A parameter of the current challenge.
            let value_start = value_start.trim_start();
            let (value, remaining) = if let Some(quoted) = value_start.strip_prefix('"') {
                let mut value = String::new();
                let mut chars = quoted.char_indices();
                let mut end = quoted.len();
                while let Some((i, c)) = chars.next() {
                    match c {
                        '\\' => {
                            if let Some((_, escaped)) = chars.next() {
                                value.push(escaped);
                            }
                        }
                        '"' => {
                            end = i + 1;
                            break;
                        }
                        c => value.push(c),
                    }
                }
                (value, &quoted[end..])
            } else {
                let end = value_start.find(',').unwrap_or(value_start.len());
                (value_start[..end].trim().to_owned(), &value_start[end..])
            };
            if digest && let Some(params) = out.last_mut() {
                params.push((token.to_owned(), value));
            }
            rest = remaining;
        } else if token.is_empty() {
            break;
        } else {
            // A new scheme.
            digest = token.eq_ignore_ascii_case("digest");
            if digest {
                out.push(Vec::new());
            }
            rest = after;
        }
    }
    out
}

/// The `Authorization` value answering `challenge` for one request.
/// `uri` is the request target (path and query); `body` counts only for
/// `auth-int`.
pub fn authorization(
    challenge: &Challenge,
    user: &str,
    password: &str,
    method: &str,
    uri: &str,
    body: &[u8],
    cnonce: &str,
) -> String {
    let alg = challenge.algorithm;
    let nc = "00000001";
    let mut ha1 = alg.hash(&format!("{user}:{}:{password}", challenge.realm));
    if alg.session() {
        ha1 = alg.hash(&format!("{ha1}:{}:{cnonce}", challenge.nonce));
    }
    let ha2 = match challenge.qop {
        Some(Qop::AuthInt) => alg.hash(&format!("{method}:{uri}:{}", alg.hash_bytes(body))),
        _ => alg.hash(&format!("{method}:{uri}")),
    };
    let response = match challenge.qop {
        Some(qop) => {
            let qop = if qop == Qop::Auth { "auth" } else { "auth-int" };
            alg.hash(&format!("{ha1}:{}:{nc}:{cnonce}:{qop}:{ha2}", challenge.nonce))
        }
        None => alg.hash(&format!("{ha1}:{}:{ha2}", challenge.nonce)),
    };

    let quote = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
    let mut parts = vec![
        format!("username={}", quote(user)),
        format!("realm={}", quote(&challenge.realm)),
        format!("nonce={}", quote(&challenge.nonce)),
        format!("uri={}", quote(uri)),
        format!("algorithm={}", alg.name()),
        format!("response=\"{response}\""),
    ];
    if let Some(qop) = challenge.qop {
        parts.push(format!("qop={}", if qop == Qop::Auth { "auth" } else { "auth-int" }));
        parts.push(format!("nc={nc}"));
        parts.push(format!("cnonce={}", quote(cnonce)));
    }
    if let Some(opaque) = &challenge.opaque {
        parts.push(format!("opaque={}", quote(opaque)));
    }
    format!("Digest {}", parts.join(", "))
}

/// A fresh client nonce.
pub fn cnonce() -> String {
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        bytes = nanos.to_le_bytes();
    }
    hex(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rfc_2617_example_gets_its_answer() {
        let c = pick(&[r#"Digest realm="testrealm@host.com", qop="auth,auth-int", nonce="dcd98b7102dd2f0e8b11d0f600bfb0c093", opaque="5ccc069c403ebaf9f0171e9517f40e41""#]).unwrap();
        assert_eq!(c.qop, Some(Qop::Auth));
        let auth = authorization(&c, "Mufasa", "Circle Of Life", "GET", "/dir/index.html", b"", "0a4f113b");
        assert!(auth.contains(r#"response="6629fae49393a05397450978507c4ef1""#), "{auth}");
        assert!(auth.contains("nc=00000001") && auth.contains(r#"opaque="5ccc069c403ebaf9f0171e9517f40e41""#));
    }

    #[test]
    fn the_rfc_7616_sha_256_example_gets_its_answer() {
        let header = r#"Digest realm="http-auth@example.org", qop="auth, auth-int", algorithm=SHA-256, nonce="7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v", opaque="FQhe/qaU925kfnzjCev0ciny7QMkPqMAFRtzCUYo5tdS""#;
        let md5 = r#"Digest realm="http-auth@example.org", qop="auth, auth-int", algorithm=MD5, nonce="7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v", opaque="FQhe/qaU925kfnzjCev0ciny7QMkPqMAFRtzCUYo5tdS""#;
        // Offered both, the stronger is taken.
        let c = pick(&[md5, header]).unwrap();
        assert_eq!(c.algorithm, Algorithm::Sha256);
        let auth = authorization(
            &c,
            "Mufasa",
            "Circle of Life",
            "GET",
            "/dir/index.html",
            b"",
            "f2/wE4q74E6zIJEtWaHKaf5wv/H5QzzpXusqGemxURZJ",
        );
        assert!(
            auth.contains(r#"response="753927fa0e85d155564e2e272a28d1802ca10daf4496794697cf8db5856cb6c1""#),
            "{auth}"
        );
    }

    #[test]
    fn a_challenge_is_found_among_others() {
        let c = pick(&[r#"Basic realm="x", Digest realm="a b, c", nonce="n\"1", stale=FALSE"#]).unwrap();
        assert_eq!((c.realm.as_str(), c.nonce.as_str(), c.qop), ("a b, c", "n\"1", None));
        assert!(pick(&[r#"Basic realm="x""#]).is_none());
        assert!(pick(&[r#"Digest realm="x", nonce="n", algorithm=SHA-512-256"#]).is_none());
        assert!(pick(&[r#"Digest realm="x", nonce="n", qop="something""#]).is_none());
        // RFC 2069: no qop, no cnonce.
        let auth = authorization(&c, "u", "p", "GET", "/", b"", "x");
        assert!(!auth.contains("cnonce") && !auth.contains("qop"), "{auth}");
        assert_ne!(cnonce(), cnonce());
    }
}
