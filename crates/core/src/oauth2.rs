//! OAuth 2.0 token flows, the parts that are plain data: the forms sent to a
//! token endpoint, the authorize URL, PKCE, reading the token response and
//! the redirect back. The app does the network and the browser.

use std::collections::BTreeSet;

use base64::Engine as _;
use sha2::{Digest as _, Sha256};

use crate::model::{HttpMethod, Millis, OAuth2CachedToken, OAuth2Config};
use crate::resolve::Prepared;
use crate::template::{VarMap, resolve};

/// The loopback address the provider sends the browser back to. Fixed, so it
/// can be registered once with the provider.
pub const REDIRECT_PORT: u16 = 43617;
pub const REDIRECT_PATH: &str = "/oauth/callback";

pub fn redirect_uri() -> String {
    format!("http://127.0.0.1:{REDIRECT_PORT}{REDIRECT_PATH}")
}

/// A token endpoint gets this long before the attempt is given up.
const TOKEN_TIMEOUT_MS: u64 = 30_000;

/// The config with its `{{variables}}` filled in.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Resolved {
    pub auth_url: String,
    pub token_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub scope: String,
}

pub fn resolve_config(config: &OAuth2Config, vars: &VarMap) -> Resolved {
    let mut misses = BTreeSet::new();
    let mut fill = |s: &str| resolve(s.trim(), vars, &mut misses).trim().to_owned();
    Resolved {
        auth_url: fill(config.auth_url.as_deref().unwrap_or("")),
        token_url: fill(&config.token_url),
        client_id: fill(&config.client_id),
        client_secret: fill(config.client_secret.as_deref().unwrap_or("")),
        scope: fill(config.scope.as_deref().unwrap_or("")),
    }
}

pub type Form = Vec<(String, String)>;

fn form(pairs: &[(&str, &str)]) -> Form {
    pairs.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
}

fn require(r: &Resolved) -> Result<(), String> {
    if r.token_url.is_empty() {
        return Err("Enter the token URL.".into());
    }
    if r.client_id.is_empty() {
        return Err("Enter the client ID.".into());
    }
    Ok(())
}

pub fn client_credentials_form(r: &Resolved) -> Result<Form, String> {
    require(r)?;
    Ok(form(&[
        ("grant_type", "client_credentials"),
        ("client_id", &r.client_id),
        ("client_secret", &r.client_secret),
        ("scope", &r.scope),
    ]))
}

pub fn refresh_form(r: &Resolved, refresh_token: &str) -> Result<Form, String> {
    require(r)?;
    Ok(form(&[
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("client_id", &r.client_id),
        ("client_secret", &r.client_secret),
        ("scope", &r.scope),
    ]))
}

pub fn code_form(r: &Resolved, code: &str, verifier: &str) -> Form {
    form(&[
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", &redirect_uri()),
        ("client_id", &r.client_id),
        ("client_secret", &r.client_secret),
        ("code_verifier", verifier),
    ])
}

/// What one Authorization Code sign-in needs to remember.
#[derive(Debug, Clone)]
pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
    pub state: String,
}

impl Pkce {
    pub fn new() -> Self {
        let random = || uuid::Uuid::new_v4().simple().to_string();
        // 64 hex characters from two v4 UUIDs: 244 random bits, within
        // RFC 7636's 43–128 unreserved characters.
        let verifier = format!("{}{}", random(), random());
        Self { challenge: challenge(&verifier), verifier, state: random() }
    }
}

impl Default for Pkce {
    fn default() -> Self {
        Self::new()
    }
}

fn challenge(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// The provider's sign-in page, for the browser.
pub fn authorize_url(r: &Resolved, pkce: &Pkce) -> Result<String, String> {
    if r.auth_url.is_empty() {
        return Err("Enter the auth URL; the Authorization Code grant signs in there.".into());
    }
    require(r)?;
    let mut url = url::Url::parse(&r.auth_url).map_err(|_| format!("{} isn't a usable auth URL.", r.auth_url))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!("{} isn't a usable auth URL.", r.auth_url));
    }
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("response_type", "code")
            .append_pair("client_id", &r.client_id)
            .append_pair("redirect_uri", &redirect_uri())
            .append_pair("state", &pkce.state)
            .append_pair("code_challenge", &pkce.challenge)
            .append_pair("code_challenge_method", "S256");
        if !r.scope.is_empty() {
            q.append_pair("scope", &r.scope);
        }
    }
    Ok(url.into())
}

/// The POST to a token endpoint, ready for the HTTP client.
pub fn token_request(token_url: &str, form: &Form) -> Prepared {
    let body = form_urlencoded::Serializer::new(String::new()).extend_pairs(form).finish();
    Prepared {
        method: HttpMethod::Post,
        url: token_url.to_owned(),
        headers: vec![
            ("Content-Type".into(), "application/x-www-form-urlencoded".into()),
            ("Accept".into(), "application/json".into()),
        ],
        body: Some(body.into_bytes()),
        follow_redirects: true,
        verify_tls: true,
        timeout_ms: TOKEN_TIMEOUT_MS,
        http_version: crate::model::HttpVersion::Auto,
        digest: None,
        unresolved: Vec::new(),
        missing_host: Vec::new(),
    }
}

/// Reads a token endpoint's answer.
pub fn parse_token(
    status: u16,
    body: &[u8],
    now: Millis,
    environment_id: Option<&str>,
) -> Result<OAuth2CachedToken, String> {
    let text = String::from_utf8_lossy(body);
    let json: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    let str_field = |k: &str| json.get(k).and_then(|v| v.as_str()).filter(|s| !s.is_empty());
    if !(200..300).contains(&status) {
        let why = match (str_field("error"), str_field("error_description")) {
            (_, Some(d)) => d.to_owned(),
            (Some(e), None) => e.to_owned(),
            (None, None) => text.trim().chars().take(300).collect(),
        };
        let why = if why.is_empty() { "no reason given".into() } else { why };
        return Err(format!("The token endpoint answered {status}: {why}"));
    }
    let Some(access_token) = str_field("access_token") else {
        return Err("The token endpoint's answer has no access_token.".into());
    };
    let token_type = str_field("token_type").unwrap_or("Bearer");
    let mut chars = token_type.chars();
    let token_type = match chars.next() {
        Some(first) => first.to_uppercase().chain(chars.flat_map(char::to_lowercase)).collect(),
        None => "Bearer".into(),
    };
    // Some providers send expires_in as a string.
    let expires_in = json.get("expires_in").and_then(|v| v.as_f64().or_else(|| v.as_str()?.trim().parse().ok()));
    Ok(OAuth2CachedToken {
        access_token: access_token.to_owned(),
        token_type,
        expires_at: expires_in.map(|s| now + (s * 1000.0) as Millis),
        refresh_token: str_field("refresh_token").map(str::to_owned),
        environment_id: environment_id.map(str::to_owned),
        fetched_at: now,
    })
}

/// Reads the redirect back from the provider: `target` is the request line's
/// path and query. `Ok(None)` is some other request to the listener, such as
/// a favicon.
pub fn parse_callback(target: &str, state: &str) -> Result<Option<String>, String> {
    let Ok(url) = url::Url::parse(&format!("http://127.0.0.1{target}")) else { return Ok(None) };
    if url.path() != REDIRECT_PATH {
        return Ok(None);
    }
    let get = |k: &str| url.query_pairs().find(|(name, _)| name == k).map(|(_, v)| v.into_owned());
    if let Some(error) = get("error") {
        let detail = get("error_description").map(|d| format!(": {d}")).unwrap_or_default();
        return Err(format!("The sign-in was refused ({error}{detail})."));
    }
    if get("state").as_deref() != Some(state) {
        return Err("The sign-in answer didn't match the one Reqlo started, so it was ignored.".into());
    }
    match get("code") {
        Some(code) if !code.is_empty() => Ok(Some(code)),
        _ => Err("The sign-in answer has no authorization code.".into()),
    }
}

/// Keeps the refresh token a refresh answer leaves out: many providers expect
/// the client to keep reusing it.
pub fn keep_refresh_token(mut fresh: OAuth2CachedToken, old: &OAuth2CachedToken) -> OAuth2CachedToken {
    if fresh.refresh_token.is_none() {
        fresh.refresh_token = old.refresh_token.clone();
    }
    fresh
}

#[derive(Debug, Clone, PartialEq)]
pub enum TokenState {
    Missing,
    Expired,
    /// Fetched while another environment was selected.
    OtherEnvironment,
    Valid {
        expires_at: Option<Millis>,
    },
}

pub fn token_state(token: Option<&OAuth2CachedToken>, environment_id: Option<&str>, now: Millis) -> TokenState {
    match token {
        None => TokenState::Missing,
        Some(t) if t.expires_at.is_some_and(|at| at <= now) => TokenState::Expired,
        Some(t) if t.environment_id.as_deref() != environment_id => TokenState::OtherEnvironment,
        Some(t) => TokenState::Valid { expires_at: t.expires_at },
    }
}

/// What a send does about an expired token.
#[derive(Debug, Clone, PartialEq)]
pub enum Renewal {
    /// Nothing to do: no token, or it still works.
    None,
    /// POST this to the token endpoint first.
    Fetch { token_url: String, form: Form },
    /// It expired and only a new sign-in gets another.
    SignInAgain,
}

pub fn renewal(config: &OAuth2Config, vars: &VarMap, now: Millis) -> Result<Renewal, String> {
    let Some(token) = &config.cached_token else { return Ok(Renewal::None) };
    if token.expires_at.is_none_or(|at| at > now) {
        return Ok(Renewal::None);
    }
    let r = resolve_config(config, vars);
    let form = match (config.grant_type, &token.refresh_token) {
        // Client credentials need no one at the keyboard: fetch a new one.
        (crate::model::OAuth2GrantType::ClientCredentials, _) => client_credentials_form(&r)?,
        (_, Some(refresh)) => refresh_form(&r, refresh)?,
        (_, None) => return Ok(Renewal::SignInAgain),
    };
    Ok(Renewal::Fetch { token_url: r.token_url, form })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::OAuth2GrantType;

    fn config() -> OAuth2Config {
        OAuth2Config {
            grant_type: OAuth2GrantType::AuthorizationCode,
            auth_url: Some("{{base}}/authorize?audience=api".into()),
            token_url: "{{base}}/token".into(),
            client_id: "app".into(),
            client_secret: Some("{{secret}}".into()),
            scope: Some("read write".into()),
            cached_token: None,
        }
    }

    fn vars() -> VarMap {
        VarMap::from([("base".into(), "https://id.example.com".into()), ("secret".into(), "s3".into())])
    }

    #[test]
    fn pkce_challenge_matches_rfc_7636_example() {
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let p = Pkce::new();
        assert_eq!(p.verifier.len(), 64);
        assert_ne!(Pkce::new().state, p.state);
    }

    #[test]
    fn builds_the_authorize_url_and_forms() {
        let r = resolve_config(&config(), &vars());
        let pkce = Pkce::new();
        let url = url::Url::parse(&authorize_url(&r, &pkce).unwrap()).unwrap();
        let q: VarMap = url.query_pairs().into_owned().collect();
        assert_eq!(url.path(), "/authorize");
        assert_eq!(q["audience"], "api");
        assert_eq!(q["redirect_uri"], redirect_uri());
        assert_eq!(q["code_challenge"], pkce.challenge);
        assert_eq!(q["scope"], "read write");

        let f = code_form(&r, "c0de", &pkce.verifier);
        assert!(f.contains(&("client_secret".into(), "s3".into())));
        assert!(f.contains(&("code_verifier".into(), pkce.verifier.clone())));
        let blank = Resolved { client_secret: String::new(), ..r.clone() };
        assert!(!client_credentials_form(&blank).unwrap().iter().any(|(k, _)| k == "client_secret"));
        assert_eq!(
            client_credentials_form(&Resolved { token_url: String::new(), ..r }).unwrap_err(),
            "Enter the token URL."
        );
    }

    #[test]
    fn reads_token_answers() {
        let t = parse_token(200, br#"{"access_token":"a","token_type":"bearer","expires_in":"60"}"#, 1000, Some("e"))
            .unwrap();
        assert_eq!(
            (t.token_type.as_str(), t.expires_at, t.environment_id.as_deref()),
            ("Bearer", Some(61_000), Some("e"))
        );
        let err = parse_token(400, br#"{"error":"invalid_client","error_description":"Bad secret"}"#, 0, None);
        assert_eq!(err.unwrap_err(), "The token endpoint answered 400: Bad secret");
        assert!(parse_token(200, b"{}", 0, None).unwrap_err().contains("no access_token"));
    }

    #[test]
    fn reads_the_redirect() {
        assert_eq!(parse_callback("/oauth/callback?code=x&state=s", "s"), Ok(Some("x".into())));
        assert_eq!(parse_callback("/favicon.ico", "s"), Ok(None));
        assert!(parse_callback("/oauth/callback?code=x&state=other", "s").is_err());
        assert!(parse_callback("/oauth/callback?error=access_denied", "s").unwrap_err().contains("access_denied"));
    }

    #[test]
    fn renews_expired_tokens() {
        let token = OAuth2CachedToken { access_token: "a".into(), expires_at: Some(10), ..Default::default() };
        let mut c = OAuth2Config { cached_token: Some(token.clone()), ..config() };
        assert_eq!(renewal(&c, &vars(), 5), Ok(Renewal::None));
        assert_eq!(renewal(&c, &vars(), 10), Ok(Renewal::SignInAgain));
        c.cached_token = Some(OAuth2CachedToken { refresh_token: Some("r".into()), ..token.clone() });
        let Ok(Renewal::Fetch { token_url, form }) = renewal(&c, &vars(), 10) else { panic!() };
        assert_eq!(token_url, "https://id.example.com/token");
        assert!(form.contains(&("refresh_token".into(), "r".into())));
        c.grant_type = OAuth2GrantType::ClientCredentials;
        c.cached_token = Some(token);
        let Ok(Renewal::Fetch { form, .. }) = renewal(&c, &vars(), 10) else { panic!() };
        assert!(form.contains(&("grant_type".into(), "client_credentials".into())));
    }
}
