//! The app's HTTP transport. The request leaves the machine exactly as the
//! user wrote it: no CORS, no forbidden headers, and nothing to deploy.
//!
//! Kept free of the UI so it builds and tests on its own (`cargo test -p
//! reqlo-http`).

use std::error::Error as StdError;
use std::fmt;
use std::io;
use std::sync::{Arc, OnceLock};

use bytes::Bytes;
use futures_util::StreamExt;
use reqwest::header::{ACCEPT, HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, Url, redirect};
use serde::{Deserialize, Serialize};

/// Matches what browsers allow before giving up on a redirect loop.
pub const MAX_REDIRECTS: usize = 20;

/// Where the client keeps and finds cookies. A request that sets its own
/// Cookie header is sent with that one instead.
pub use reqwest::cookie::CookieStore;
pub use reqwest::header::HeaderValue as CookieHeader;

/// One request, as the UI built it.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutgoingRequest {
    pub url: String,
    pub method: String,
    /// In order, repeats allowed.
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(skip)]
    pub body: Option<Vec<u8>>,
    /// `false` hands a 3xx back as it is, for someone testing the redirect.
    #[serde(default = "default_true")]
    pub follow_redirects: bool,
    /// `false` accepts any server certificate: self-signed, expired or for
    /// another host.
    #[serde(default = "default_true")]
    pub verify_tls: bool,
}

fn default_true() -> bool {
    true
}

/// Where requests go out through.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProxyMode {
    /// What the system says: `HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY` and
    /// `NO_PROXY`.
    #[default]
    System,
    /// Straight to the server, whatever the system says.
    Off,
    /// Through `url`, except for the hosts in `bypass`.
    Manual,
}

/// The app-wide proxy choice.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProxySettings {
    pub mode: ProxyMode,
    /// `http://`, `https://`, `socks5://` or `socks5h://`, with
    /// `user:password@` when the proxy wants a login.
    pub url: String,
    /// Hosts sent straight, comma separated: `localhost, .internal, 10.0.0.0/8`.
    pub bypass: String,
}

/// What the bypass list starts as, so a local server isn't sent to the proxy.
pub const DEFAULT_BYPASS: &str = "localhost, 127.0.0.1, ::1";

impl ProxySettings {
    /// Why `url` can't be used as a proxy, in a sentence.
    pub fn check(&self) -> Result<(), String> {
        if self.mode != ProxyMode::Manual {
            return Ok(());
        }
        let url = self.url.trim();
        if url.is_empty() {
            return Err("Enter the proxy's address, like http://proxy.example.com:8080.".into());
        }
        let parsed = Url::parse(url).map_err(|_| format!("“{url}” isn't a proxy address, like http://host:8080."))?;
        if !matches!(parsed.scheme(), "http" | "https" | "socks5" | "socks5h") {
            return Err(format!(
                "A proxy address starts with http://, https://, socks5:// or socks5h:// (got {}:).",
                parsed.scheme()
            ));
        }
        if parsed.host_str().is_none_or(str::is_empty) {
            return Err(format!("“{url}” has no host."));
        }
        Ok(())
    }
}

/// reqwest wants a sized store; the app's is shared by every client.
struct Shared(Arc<dyn CookieStore>);

impl CookieStore for Shared {
    fn set_cookies(&self, headers: &mut dyn Iterator<Item = &CookieHeader>, url: &Url) {
        self.0.set_cookies(headers, url);
    }

    fn cookies(&self, url: &Url) -> Option<CookieHeader> {
        self.0.cookies(url)
    }
}

fn build(
    user_agent: &str,
    follow_redirects: bool,
    verify_tls: bool,
    cookies: Option<Arc<dyn CookieStore>>,
    proxy: &ProxySettings,
) -> Result<reqwest::Client, SendError> {
    let mut defaults = HeaderMap::new();
    defaults.insert(ACCEPT, HeaderValue::from_static("*/*"));
    // reqwest's own following does what a browser does: 303 (and 301/302
    // after a POST) become a GET without the body, and Authorization/Cookie
    // are dropped when the redirect leaves the original host.
    let policy = if follow_redirects { redirect::Policy::limited(MAX_REDIRECTS) } else { redirect::Policy::none() };
    let mut builder = reqwest::Client::builder();
    if let Some(cookies) = cookies {
        builder = builder.cookie_provider(Arc::new(Shared(cookies)));
    }
    match proxy.mode {
        ProxyMode::System => {}
        ProxyMode::Off => builder = builder.no_proxy(),
        ProxyMode::Manual => {
            proxy.check().map_err(SendError::Other)?;
            let through = reqwest::Proxy::all(proxy.url.trim())
                .map_err(|e| SendError::Other(format!("The proxy address can't be used: {e}")))?
                .no_proxy(reqwest::NoProxy::from_string(&proxy.bypass));
            builder = builder.proxy(through);
        }
    }
    builder
        .user_agent(user_agent)
        .default_headers(defaults)
        .redirect(policy)
        .tls_danger_accept_invalid_certs(!verify_tls)
        .build()
        .map_err(|e| SendError::Other(format!("Couldn't start the HTTP client: {e}")))
}

/// Status line and headers, sent before any of the body.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResponseHead {
    pub status: u16,
    pub status_text: String,
    /// As the server sent them, repeats (each `set-cookie`) kept apart. The
    /// body is decompressed, so `content-encoding` and `content-length` are
    /// gone.
    pub headers: Vec<(String, String)>,
    /// Where the response actually came from, after any redirects.
    pub url: String,
}

/// Why a send failed. `Display` is the sentence the UI shows.
#[derive(Debug)]
pub enum SendError {
    InvalidUrl(String),
    UnsupportedScheme(String),
    InvalidMethod(String),
    InvalidHeader(String),
    Connect {
        host: String,
        reason: String,
    },
    TooManyRedirects,
    /// The connection dropped or the body couldn't be decoded after the
    /// head had already arrived.
    Body(String),
    Other(String),
}

impl fmt::Display for SendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl(url) => write!(f, "Invalid URL: {url}"),
            Self::UnsupportedScheme(scheme) => {
                write!(f, "Only http and https URLs can be sent (got {scheme}:).")
            }
            Self::InvalidMethod(method) => write!(f, "Invalid HTTP method: {method}"),
            Self::InvalidHeader(name) => write!(f, "Invalid header: {name}"),
            Self::Connect { host, reason } => write!(f, "Couldn't connect to {host}: {reason}."),
            Self::TooManyRedirects => {
                write!(f, "Too many redirects (stopped after {MAX_REDIRECTS}).")
            }
            Self::Body(detail) => write!(f, "The response body couldn't be read: {detail}"),
            Self::Other(detail) => f.write_str(detail),
        }
    }
}

impl StdError for SendError {}

/// Pooled clients, one per redirect mode and certificate check: reqwest fixes
/// both per client, and building a client per send would throw the
/// connection pool away every time. The unchecked pair is built on first use.
#[derive(Clone)]
pub struct HttpClient {
    following: reqwest::Client,
    manual: reqwest::Client,
    unchecked: Arc<OnceLock<Result<[reqwest::Client; 2], String>>>,
    user_agent: String,
    cookies: Option<Arc<dyn CookieStore>>,
    proxy: ProxySettings,
}

impl HttpClient {
    /// `user_agent` is sent unless the request sets its own.
    pub fn new(user_agent: &str) -> Result<Self, SendError> {
        Self::with_cookies(user_agent, None)
    }

    /// Cookies the responses set go into `cookies`, and come back out on
    /// later requests, redirects included.
    pub fn with_cookies(user_agent: &str, cookies: Option<Arc<dyn CookieStore>>) -> Result<Self, SendError> {
        Self::configured(user_agent, cookies, ProxySettings::default())
    }

    /// As `with_cookies`, sending through `proxy`.
    pub fn configured(
        user_agent: &str,
        cookies: Option<Arc<dyn CookieStore>>,
        proxy: ProxySettings,
    ) -> Result<Self, SendError> {
        Ok(Self {
            following: build(user_agent, true, true, cookies.clone(), &proxy)?,
            manual: build(user_agent, false, true, cookies.clone(), &proxy)?,
            unchecked: Arc::default(),
            user_agent: user_agent.to_owned(),
            cookies,
            proxy,
        })
    }

    fn client(&self, follow_redirects: bool, verify_tls: bool) -> Result<&reqwest::Client, SendError> {
        if verify_tls {
            return Ok(if follow_redirects { &self.following } else { &self.manual });
        }
        let pair = self.unchecked.get_or_init(|| {
            let build = |follow| {
                build(&self.user_agent, follow, false, self.cookies.clone(), &self.proxy).map_err(|e| e.to_string())
            };
            Ok([build(true)?, build(false)?])
        });
        match pair {
            Ok([following, manual]) => Ok(if follow_redirects { following } else { manual }),
            Err(e) => Err(SendError::Other(e.clone())),
        }
    }

    /// Sends `request`, calling `on_head` once the status and headers are in
    /// and `on_chunk` for each piece of the body as it arrives, so a stream
    /// (SSE, long-poll) shows up live. Dropping the future cancels the send.
    pub async fn send(
        &self,
        request: OutgoingRequest,
        on_head: impl FnOnce(ResponseHead),
        mut on_chunk: impl FnMut(Bytes),
    ) -> Result<(), SendError> {
        let url = Url::parse(&request.url).map_err(|_| SendError::InvalidUrl(request.url.clone()))?;
        if url.scheme() != "http" && url.scheme() != "https" {
            return Err(SendError::UnsupportedScheme(url.scheme().to_owned()));
        }
        let method = Method::from_bytes(request.method.trim().as_bytes())
            .map_err(|_| SendError::InvalidMethod(request.method.clone()))?;

        let mut headers = HeaderMap::new();
        for (name, value) in &request.headers {
            let header_name =
                HeaderName::from_bytes(name.trim().as_bytes()).map_err(|_| SendError::InvalidHeader(name.clone()))?;
            let header_value =
                HeaderValue::from_bytes(value.as_bytes()).map_err(|_| SendError::InvalidHeader(name.clone()))?;
            headers.append(header_name, header_value);
        }

        let client = self.client(request.follow_redirects, request.verify_tls)?;
        let mut builder = client.request(method, url.clone()).headers(headers);
        if let Some(body) = request.body {
            builder = builder.body(body);
        }

        let response = builder.send().await.map_err(|e| describe(&e, &url))?;

        let mut head_headers = Vec::with_capacity(response.headers().len());
        for (name, value) in response.headers() {
            head_headers.push((name.as_str().to_owned(), String::from_utf8_lossy(value.as_bytes()).into_owned()));
        }
        on_head(ResponseHead {
            status: response.status().as_u16(),
            status_text: response.status().canonical_reason().unwrap_or("").to_owned(),
            headers: head_headers,
            url: response.url().to_string(),
        });

        let mut body = response.bytes_stream();
        while let Some(chunk) = body.next().await {
            let chunk = chunk.map_err(|e| SendError::Body(chain_text(&e)))?;
            if !chunk.is_empty() {
                on_chunk(chunk);
            }
        }
        Ok(())
    }
}

/// Every message in an error's source chain, joined. reqwest's own message is
/// usually just "error sending request"; the reason is further down.
fn chain_text(error: &(dyn StdError + 'static)) -> String {
    let mut parts = vec![error.to_string()];
    let mut source = error.source();
    while let Some(inner) = source {
        let text = inner.to_string();
        if !parts.iter().any(|p| p.contains(&text)) {
            parts.push(text);
        }
        source = inner.source();
    }
    parts.join(": ")
}

fn io_kind(error: &(dyn StdError + 'static)) -> Option<io::ErrorKind> {
    let mut source: Option<&(dyn StdError + 'static)> = Some(error);
    while let Some(inner) = source {
        if let Some(io) = inner.downcast_ref::<io::Error>() {
            return Some(io.kind());
        }
        source = inner.source();
    }
    None
}

/// The failure in words, with a stable code for each kind.
fn describe(error: &reqwest::Error, url: &Url) -> SendError {
    if error.is_redirect() {
        return SendError::TooManyRedirects;
    }
    let host = match (url.host_str(), url.port()) {
        (Some(h), Some(p)) => format!("{h}:{p}"),
        (Some(h), None) => h.to_owned(),
        _ => url.as_str().to_owned(),
    };
    let text = chain_text(error);
    let lower = text.to_lowercase();

    let reason = match io_kind(error) {
        Some(io::ErrorKind::ConnectionRefused) => {
            Some("the connection was refused — nothing is listening on that host and port (ECONNREFUSED)")
        }
        Some(io::ErrorKind::ConnectionReset) => Some("the connection was reset by the other side (ECONNRESET)"),
        Some(io::ErrorKind::TimedOut) => Some("the connection timed out (ETIMEDOUT)"),
        Some(io::ErrorKind::HostUnreachable) => Some("the host is unreachable (EHOSTUNREACH)"),
        Some(io::ErrorKind::NetworkUnreachable) => Some("the network is unreachable (ENETUNREACH)"),
        _ => None,
    };
    if let Some(reason) = reason {
        return SendError::Connect { host, reason: reason.to_owned() };
    }
    if lower.contains("dns error") || lower.contains("failed to lookup address") {
        return SendError::Connect {
            host,
            reason: "the host name couldn't be resolved (DNS lookup failed) (ENOTFOUND)".to_owned(),
        };
    }
    if lower.contains("certificate") || lower.contains("tls") || lower.contains("handshake") {
        let reason = if lower.contains("certificate") {
            format!(
                "TLS problem — {text}. If the server uses a self-signed certificate, turn off the certificate \
                 check for this request"
            )
        } else {
            format!("TLS problem — {text}")
        };
        return SendError::Connect { host, reason };
    }
    if error.is_connect() || error.is_request() {
        return SendError::Connect { host, reason: text };
    }
    SendError::Other(text)
}

pub mod loopback;
pub mod tunnel;
pub mod ws;

#[cfg(test)]
mod tests;
