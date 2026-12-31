//! The app's HTTP transport. The request leaves the machine exactly as the
//! user wrote it: no CORS, no forbidden headers, and nothing to deploy.
//!
//! Kept free of the UI so it builds and tests on its own (`cargo test -p
//! reqlo-http`).

use std::collections::HashMap;
use std::error::Error as StdError;
use std::fmt;
use std::io;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use bytes::Bytes;
use futures_util::StreamExt;
use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderName, HeaderValue, WWW_AUTHENTICATE};
use reqwest::{Method, Url, redirect};
use serde::{Deserialize, Serialize};

mod timing;
use timing::Recorder;
pub use timing::Timing;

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
    /// A login for HTTP Digest auth, sent only in answer to the server's
    /// challenge: the request goes once without it, and again with the
    /// answer if the server replies 401 with a Digest challenge.
    #[serde(skip)]
    pub digest: Option<(String, String)>,
    /// Which HTTP to speak.
    #[serde(default)]
    pub http_version: HttpVersion,
}

/// Which HTTP a request speaks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HttpVersion {
    /// HTTP/2 when the server offers it over TLS, HTTP/1.1 otherwise.
    #[default]
    Auto,
    /// HTTP/1.1 only, even when the server offers HTTP/2.
    Http1,
    /// HTTP/2 only: negotiated over TLS, and without the upgrade dance
    /// (prior knowledge) over plain http.
    Http2,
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

/// A certificate the client shows the servers that ask for one (mutual
/// TLS), read from PEM files.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ClientCert {
    /// `api.example.com`, `*.example.com` for its subdomains, either with
    /// `:port` to narrow it to one port.
    pub host: String,
    /// The certificate (and its chain), in PEM.
    pub cert: String,
    /// The private key, in PEM; empty when it's in the certificate's file.
    pub key: String,
}

impl ClientCert {
    /// Whether a request to `url` shows this certificate.
    pub fn matches(&self, url: &Url) -> bool {
        let pattern = self.host.trim().to_ascii_lowercase();
        // `name:port`, `[v6]:port`, or no port; a bare v6 address has colons
        // of its own.
        let (name, port) = match pattern.rsplit_once(':') {
            Some((name, port)) if !name.contains(':') || name.ends_with(']') => match port.parse::<u16>() {
                Ok(port) => (name.to_owned(), Some(port)),
                Err(_) => return false,
            },
            _ => (pattern.clone(), None),
        };
        let Some(host) = url.host_str().map(|h| h.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase())
        else {
            return false;
        };
        let name = name.trim_start_matches('[').trim_end_matches(']');
        let host_ok = match name.strip_prefix("*.") {
            Some(parent) => host.ends_with(&format!(".{parent}")),
            None => !name.is_empty() && host == name,
        };
        host_ok && port.is_none_or(|p| url.port_or_known_default() == Some(p))
    }

    /// Reads and parses the files, saying in a sentence what's wrong.
    pub fn identity(&self) -> Result<reqwest::Identity, String> {
        let pem = self.pem()?;
        reqwest::Identity::from_pem(&pem)
            .map_err(|e| format!("The certificate and key can't be used together: {}", chain_text(&e)))
    }

    /// The chain and key, for the TLS setup.
    fn tls_identity(
        &self,
    ) -> Result<(Vec<rustls::pki_types::CertificateDer<'static>>, rustls::pki_types::PrivateKeyDer<'static>), String>
    {
        use rustls::pki_types::pem::PemObject;
        self.identity()?;
        let pem = self.pem()?;
        let chain = rustls::pki_types::CertificateDer::pem_slice_iter(&pem)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("The certificate can't be read: {e}"))?;
        let key = rustls::pki_types::PrivateKeyDer::from_pem_slice(&pem)
            .map_err(|e| format!("The private key can't be read: {e}"))?;
        Ok((chain, key))
    }

    /// The certificate's file, and the key's after it, checked to be PEM.
    fn pem(&self) -> Result<Vec<u8>, String> {
        let read = |path: &str, what: &str| {
            std::fs::read(path.trim()).map_err(|e| format!("Couldn't read the client {what} {}: {e}", path.trim()))
        };
        if self.cert.trim().is_empty() {
            return Err("Choose the client certificate's file.".into());
        }
        let mut pem = read(&self.cert, "certificate")?;
        if !self.key.trim().is_empty() {
            pem.push(b'\n');
            pem.extend(read(&self.key, "key")?);
        }
        let text = String::from_utf8_lossy(&pem);
        if !text.contains("-----BEGIN CERTIFICATE-----") {
            return Err("The certificate file isn't PEM (-----BEGIN CERTIFICATE-----). Convert a .p12 or .pfx with \
                        openssl pkcs12 -nodes."
                .into());
        }
        if text.contains("ENCRYPTED PRIVATE KEY") || text.contains("Proc-Type: 4,ENCRYPTED") {
            return Err("The private key has a passphrase; Reqlo needs it without one (openssl pkey).".into());
        }
        if !text.contains("PRIVATE KEY-----") {
            return Err("No private key found. Choose the key's file, or one with both in it.".into());
        }
        Ok(pem)
    }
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

/// `HTTP/1.1`, `HTTP/2`: as people write them.
fn version_name(version: reqwest::Version) -> String {
    match version {
        reqwest::Version::HTTP_2 => "HTTP/2".into(),
        reqwest::Version::HTTP_3 => "HTTP/3".into(),
        other => format!("{other:?}"),
    }
}

#[allow(clippy::too_many_arguments)]
fn build(
    user_agent: &str,
    follow_redirects: bool,
    verify_tls: bool,
    cookies: Option<Arc<dyn CookieStore>>,
    proxy: &ProxySettings,
    identity: Option<(Vec<rustls::pki_types::CertificateDer<'static>>, rustls::pki_types::PrivateKeyDer<'static>)>,
    recorder: &Arc<Recorder>,
    version: HttpVersion,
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
    let mut tls = timing::tls_config(verify_tls, identity, recorder.clone())
        .map_err(|e| SendError::Other(format!("Couldn't set up TLS: {e}")))?;
    match version {
        HttpVersion::Auto => {}
        HttpVersion::Http1 => {
            tls.alpn_protocols = vec![b"http/1.1".to_vec()];
            builder = builder.http1_only();
        }
        HttpVersion::Http2 => {
            tls.alpn_protocols = vec![b"h2".to_vec()];
            builder = builder.http2_prior_knowledge();
        }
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
        .use_preconfigured_tls(tls)
        .dns_resolver(Arc::new(timing::TimedResolver(recorder.clone())))
        .connector_layer(timing::TimedConnect(recorder.clone()))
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
    /// `HTTP/1.1`, `HTTP/2`…
    pub version: String,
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

/// A certificate's place in the list (if one is shown), the redirect mode,
/// the certificate check and the HTTP version.
type ClientKey = (Option<usize>, bool, bool, HttpVersion);

/// Pooled clients, one per redirect mode and certificate check: reqwest fixes
/// both per client, and building a client per send would throw the
/// connection pool away every time. The unchecked pair is built on first use.
/// A slower network than the real one, to see how a client copes: each
/// send waits `latency_ms` first, then its body goes up and its answer
/// comes down no faster than the given bytes a second (0: no limit).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Throttle {
    pub latency_ms: u64,
    pub down_bytes_per_sec: u64,
    pub up_bytes_per_sec: u64,
    /// No connection at all: every send fails at once.
    pub offline: bool,
}

#[derive(Clone)]
pub struct HttpClient {
    following: reqwest::Client,
    manual: reqwest::Client,
    unchecked: Arc<OnceLock<Result<[reqwest::Client; 2], String>>>,
    user_agent: String,
    cookies: Option<Arc<dyn CookieStore>>,
    proxy: ProxySettings,
    certs: Arc<[ClientCert]>,
    /// Clients that show a certificate or speak one HTTP version only, built
    /// on first use.
    others: Arc<Mutex<HashMap<ClientKey, reqwest::Client>>>,
    /// How every client's connections were made, for `Timing`.
    recorder: Arc<Recorder>,
    throttle: Option<Throttle>,
}

impl HttpClient {
    /// `user_agent` is sent unless the request sets its own.
    pub fn new(user_agent: &str) -> Result<Self, SendError> {
        Self::with_cookies(user_agent, None)
    }

    /// Cookies the responses set go into `cookies`, and come back out on
    /// later requests, redirects included.
    pub fn with_cookies(user_agent: &str, cookies: Option<Arc<dyn CookieStore>>) -> Result<Self, SendError> {
        Self::configured(user_agent, cookies, ProxySettings::default(), Vec::new())
    }

    /// As `with_cookies`, sending through `proxy` and showing the first of
    /// `certs` that matches the host to a server that asks for one.
    pub fn configured(
        user_agent: &str,
        cookies: Option<Arc<dyn CookieStore>>,
        proxy: ProxySettings,
        certs: Vec<ClientCert>,
    ) -> Result<Self, SendError> {
        let recorder = Arc::new(Recorder::default());
        Ok(Self {
            following: build(user_agent, true, true, cookies.clone(), &proxy, None, &recorder, HttpVersion::Auto)?,
            manual: build(user_agent, false, true, cookies.clone(), &proxy, None, &recorder, HttpVersion::Auto)?,
            unchecked: Arc::default(),
            user_agent: user_agent.to_owned(),
            cookies,
            proxy,
            certs: certs.into(),
            others: Arc::default(),
            recorder,
            throttle: None,
        })
    }

    /// The same client, its sends slowed by `throttle` (`None`: as fast as
    /// the network goes).
    pub fn throttled(mut self, throttle: Option<Throttle>) -> Self {
        self.throttle = throttle.filter(|t| *t != Throttle::default());
        self
    }

    fn client(
        &self,
        url: &Url,
        follow_redirects: bool,
        verify_tls: bool,
        version: HttpVersion,
    ) -> Result<reqwest::Client, SendError> {
        let cert = if url.scheme() == "https" { self.certs.iter().position(|c| c.matches(url)) } else { None };
        if cert.is_some() || version != HttpVersion::Auto {
            let key = (cert, follow_redirects, verify_tls, version);
            let mut built = self.others.lock().unwrap();
            if let Some(client) = built.get(&key) {
                return Ok(client.clone());
            }
            let identity = match cert {
                Some(ix) => {
                    let cert = &self.certs[ix];
                    Some(cert.tls_identity().map_err(|e| {
                        SendError::Other(format!("The client certificate for {} can't be used. {e}", cert.host))
                    })?)
                }
                None => None,
            };
            let client = build(
                &self.user_agent,
                follow_redirects,
                verify_tls,
                self.cookies.clone(),
                &self.proxy,
                identity,
                &self.recorder,
                version,
            )?;
            built.insert(key, client.clone());
            return Ok(client);
        }
        if verify_tls {
            return Ok(if follow_redirects { self.following.clone() } else { self.manual.clone() });
        }
        let pair = self.unchecked.get_or_init(|| {
            let build = |follow| {
                build(
                    &self.user_agent,
                    follow,
                    false,
                    self.cookies.clone(),
                    &self.proxy,
                    None,
                    &self.recorder,
                    HttpVersion::Auto,
                )
                .map_err(|e| e.to_string())
            };
            Ok([build(true)?, build(false)?])
        });
        match pair {
            Ok([following, manual]) => Ok(if follow_redirects { following.clone() } else { manual.clone() }),
            Err(e) => Err(SendError::Other(e.clone())),
        }
    }

    /// Sends `request`, calling `on_head` once the status and headers are in
    /// and `on_chunk` for each piece of the body as it arrives, so a stream
    /// (SSE, long-poll) shows up live. Dropping the future cancels the send.
    /// Says where the time went.
    pub async fn send(
        &self,
        request: OutgoingRequest,
        on_head: impl FnOnce(ResponseHead),
        mut on_chunk: impl FnMut(Bytes),
    ) -> Result<Timing, SendError> {
        let start = std::time::Instant::now();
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

        if let Some(t) = self.throttle {
            if t.offline {
                return Err(SendError::Connect {
                    host: url.host_str().unwrap_or_default().to_owned(),
                    reason: "the network is off (simulated: Settings → Network)".to_owned(),
                });
            }
            let up = request.body.as_ref().map_or(0, |b| b.len() as u64);
            tokio::time::sleep(Duration::from_millis(t.latency_ms) + per_rate(up, t.up_bytes_per_sec)).await;
        }
        let client = self.client(&url, request.follow_redirects, request.verify_tls, request.http_version)?;
        // Kept for a second go only when one may be needed.
        let again = request.digest.as_ref().map(|_| (headers.clone(), request.body.clone()));
        let mut builder = client.request(method.clone(), url.clone()).headers(headers);
        if let Some(body) = request.body {
            builder = builder.body(body);
        }
        let mut response = builder.send().await.map_err(|e| describe(&e, &url))?;

        if let (Some((user, password)), Some((mut headers, body))) = (&request.digest, again)
            && response.status() == reqwest::StatusCode::UNAUTHORIZED
        {
            let offered: Vec<String> = response
                .headers()
                .get_all(WWW_AUTHENTICATE)
                .iter()
                .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
                .collect();
            if let Some(challenge) = digest::pick(&offered.iter().map(String::as_str).collect::<Vec<_>>()) {
                let uri = match url.query() {
                    Some(q) => format!("{}?{q}", url.path()),
                    None => url.path().to_owned(),
                };
                let answer = digest::authorization(
                    &challenge,
                    user,
                    password,
                    method.as_str(),
                    &uri,
                    body.as_deref().unwrap_or_default(),
                    &digest::cnonce(),
                );
                let value =
                    HeaderValue::from_str(&answer).map_err(|_| SendError::InvalidHeader("Authorization".into()))?;
                headers.insert(AUTHORIZATION, value);
                let mut builder = client.request(method, url.clone()).headers(headers);
                if let Some(body) = body {
                    builder = builder.body(body);
                }
                response = builder.send().await.map_err(|e| describe(&e, &url))?;
            }
        }

        let head_at = std::time::Instant::now();
        let mut head_headers = Vec::with_capacity(response.headers().len());
        for (name, value) in response.headers() {
            head_headers.push((name.as_str().to_owned(), String::from_utf8_lossy(value.as_bytes()).into_owned()));
        }
        on_head(ResponseHead {
            status: response.status().as_u16(),
            status_text: response.status().canonical_reason().unwrap_or("").to_owned(),
            headers: head_headers,
            url: response.url().to_string(),
            version: version_name(response.version()),
        });

        let mut body = response.bytes_stream();
        while let Some(chunk) = body.next().await {
            let chunk = chunk.map_err(|e| SendError::Body(chain_text(&e)))?;
            match self.throttle.map_or(0, |t| t.down_bytes_per_sec) {
                _ if chunk.is_empty() => {}
                0 => on_chunk(chunk),
                rate => {
                    // A tenth of a second's worth at a time, so it trickles in.
                    let piece = (rate / 10).max(1) as usize;
                    let mut rest = chunk;
                    while !rest.is_empty() {
                        let part = rest.split_to(piece.min(rest.len()));
                        tokio::time::sleep(per_rate(part.len() as u64, rate)).await;
                        on_chunk(part);
                    }
                }
            }
        }
        Ok(self.recorder.timing(url.host_str().unwrap_or_default(), start, head_at, std::time::Instant::now()))
    }
}

/// How long `bytes` take at `rate` bytes a second; none without a rate.
fn per_rate(bytes: u64, rate: u64) -> Duration {
    if rate == 0 { Duration::ZERO } else { Duration::from_secs_f64(bytes as f64 / rate as f64) }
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

pub mod digest;
pub mod grpc;
pub mod loopback;
pub mod mqtt;
pub mod socketio;
pub mod tunnel;
pub mod ws;

#[cfg(test)]
mod tests;
