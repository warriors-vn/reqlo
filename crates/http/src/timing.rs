//! Where a send's time went: DNS lookup, TCP connect, TLS handshake,
//! waiting for the first byte, and the download.
//!
//! reqwest doesn't say, so three hooks watch the connection being made: a
//! resolver times the lookup, a connector layer times the whole connect, and
//! the TLS session store notes when the handshake starts (rustls reads it to
//! write the ClientHello, right after the TCP connect). A send then takes the
//! events for its host that came after it started; none means it went over a
//! connection already open.

use std::collections::VecDeque;
use std::fmt::Debug;
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use rustls::DigitallySignedStruct;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::{ClientSessionMemoryCache, ClientSessionStore, Tls12ClientSessionValue, Tls13ClientSessionValue};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use serde::Serialize;

/// A send's phases. The connection's are `None` when it reused one already
/// open, and DNS is `None` for an IP address too.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Timing {
    pub dns: Option<Duration>,
    pub tcp: Option<Duration>,
    pub tls: Option<Duration>,
    /// From the request going out (or the connection being ready) to the
    /// response's head.
    pub waiting: Duration,
    pub download: Duration,
    /// The send went over a connection that was already open.
    pub reused: bool,
}

#[derive(Debug, Clone)]
enum Event {
    Dns { host: String, start: Instant, end: Instant },
    Connect { host: String, start: Instant, end: Instant },
    TlsStart { host: String, at: Instant },
}

/// The connection events of one client, the latest few.
#[derive(Debug, Default)]
pub(crate) struct Recorder {
    events: Mutex<VecDeque<Event>>,
}

const KEPT: usize = 256;

impl Recorder {
    fn push(&self, event: Event) {
        let mut events = self.events.lock().unwrap();
        if events.len() == KEPT {
            events.pop_front();
        }
        events.push_back(event);
    }

    /// The phases of a send to `host` that started at `start`, got its head
    /// at `head` and finished at `end`.
    pub(crate) fn timing(&self, host: &str, start: Instant, head: Instant, end: Instant) -> Timing {
        let host = host.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
        let events = self.events.lock().unwrap();
        let connect = events.iter().find_map(|e| match e {
            Event::Connect { host: h, start: s, end } if *h == host && *s >= start && *end <= head => Some((*s, *end)),
            _ => None,
        });
        let download = end.saturating_duration_since(head);
        let Some((connect_start, connect_end)) = connect else {
            return Timing {
                waiting: head.saturating_duration_since(start),
                download,
                reused: true,
                ..Timing::default()
            };
        };
        let dns = events.iter().find_map(|e| match e {
            Event::Dns { host: h, start: s, end: e } if *h == host && *s >= connect_start && *e <= connect_end => {
                Some((*s, *e))
            }
            _ => None,
        });
        let tls_start = events.iter().find_map(|e| match e {
            Event::TlsStart { host: h, at } if *h == host && *at >= connect_start && *at <= connect_end => Some(*at),
            _ => None,
        });
        let tcp_start = dns.map_or(connect_start, |(_, end)| end);
        let tcp_end = tls_start.unwrap_or(connect_end);
        Timing {
            dns: dns.map(|(s, e)| e.saturating_duration_since(s)),
            tcp: Some(tcp_end.saturating_duration_since(tcp_start)),
            tls: tls_start.map(|at| connect_end.saturating_duration_since(at)),
            waiting: head.saturating_duration_since(connect_end),
            download,
            reused: false,
        }
    }
}

/// Looks names up as reqwest's own resolver does (getaddrinfo, off the
/// async threads), timing each.
#[derive(Clone)]
pub(crate) struct TimedResolver(pub(crate) Arc<Recorder>);

impl reqwest::dns::Resolve for TimedResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let recorder = self.0.clone();
        let host = name.as_str().to_ascii_lowercase();
        Box::pin(async move {
            let start = Instant::now();
            let found = tokio::net::lookup_host((host.as_str(), 0)).await.map(Iterator::collect::<Vec<SocketAddr>>);
            recorder.push(Event::Dns { host, start, end: Instant::now() });
            let addrs = found?;
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// Times each connection reqwest makes.
#[derive(Clone)]
pub(crate) struct TimedConnect(pub(crate) Arc<Recorder>);

impl<S> tower_layer::Layer<S> for TimedConnect {
    type Service = TimedService<S>;
    fn layer(&self, inner: S) -> Self::Service {
        TimedService { inner, recorder: self.0.clone() }
    }
}

#[derive(Clone)]
pub(crate) struct TimedService<S> {
    inner: S,
    recorder: Arc<Recorder>,
}

/// The host of reqwest's connect target, which it only shows through
/// `Debug`: `Unnameable(https://host:port/)`.
fn target_host(target: &impl Debug) -> String {
    let text = format!("{target:?}");
    let uri = text.trim_start_matches("Unnameable(").trim_end_matches(')');
    reqwest::Url::parse(uri)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase()))
        .unwrap_or_default()
}

impl<S, R> tower_service::Service<R> for TimedService<S>
where
    S: tower_service::Service<R>,
    S::Future: Send + 'static,
    R: Debug,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = Pin<Box<dyn Future<Output = Result<S::Response, S::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, target: R) -> Self::Future {
        let host = target_host(&target);
        let recorder = self.recorder.clone();
        let connecting = self.inner.call(target);
        Box::pin(async move {
            let start = Instant::now();
            let conn = connecting.await;
            if conn.is_ok() {
                recorder.push(Event::Connect { host, start, end: Instant::now() });
            }
            conn
        })
    }
}

/// rustls's session cache, noting when a handshake starts: rustls asks it
/// for a key share hint while writing the ClientHello.
#[derive(Debug)]
pub(crate) struct TimedSessions {
    inner: ClientSessionMemoryCache,
    recorder: Arc<Recorder>,
}

impl TimedSessions {
    pub(crate) fn new(recorder: Arc<Recorder>) -> Self {
        Self { inner: ClientSessionMemoryCache::new(256), recorder }
    }
}

fn name_text(name: &ServerName<'_>) -> String {
    match name {
        ServerName::DnsName(d) => d.as_ref().to_ascii_lowercase(),
        ServerName::IpAddress(ip) => std::net::IpAddr::from(*ip).to_string(),
        _ => String::new(),
    }
}

impl ClientSessionStore for TimedSessions {
    fn set_kx_hint(&self, server_name: ServerName<'static>, group: rustls::NamedGroup) {
        self.inner.set_kx_hint(server_name, group)
    }

    fn kx_hint(&self, server_name: &ServerName<'_>) -> Option<rustls::NamedGroup> {
        self.recorder.push(Event::TlsStart { host: name_text(server_name), at: Instant::now() });
        self.inner.kx_hint(server_name)
    }

    fn set_tls12_session(&self, server_name: ServerName<'static>, value: Tls12ClientSessionValue) {
        self.inner.set_tls12_session(server_name, value)
    }

    fn tls12_session(&self, server_name: &ServerName<'_>) -> Option<Tls12ClientSessionValue> {
        self.inner.tls12_session(server_name)
    }

    fn remove_tls12_session(&self, server_name: &ServerName<'static>) {
        self.inner.remove_tls12_session(server_name)
    }

    fn insert_tls13_ticket(&self, server_name: ServerName<'static>, value: Tls13ClientSessionValue) {
        self.inner.insert_tls13_ticket(server_name, value)
    }

    fn take_tls13_ticket(&self, server_name: &ServerName<'static>) -> Option<Tls13ClientSessionValue> {
        self.inner.take_tls13_ticket(server_name)
    }
}

/// The TLS reqwest would set up itself (the system's trust store, or none
/// when the check is off, and the client certificate), with the session
/// store that notes handshakes.
pub(crate) fn tls_config(
    verify: bool,
    identity: Option<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>)>,
    recorder: Arc<Recorder>,
) -> Result<rustls::ClientConfig, String> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?;
    let builder = if verify {
        let verifier = rustls_platform_verifier::Verifier::new(provider).map_err(|e| e.to_string())?;
        builder.dangerous().with_custom_certificate_verifier(Arc::new(verifier))
    } else {
        builder.dangerous().with_custom_certificate_verifier(Arc::new(AnyCert(provider)))
    };
    let mut config = match identity {
        Some((chain, key)) => builder.with_client_auth_cert(chain, key).map_err(|e| e.to_string())?,
        None => builder.with_no_client_auth(),
    };
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    config.resumption = rustls::client::Resumption::store(Arc::new(TimedSessions::new(recorder)));
    Ok(config)
}

/// Accepts whatever certificate the server shows, for a request with the
/// check turned off; the handshake's signatures still have to add up.
#[derive(Debug)]
struct AnyCert(Arc<rustls::crypto::CryptoProvider>);

impl ServerCertVerifier for AnyCert {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_a_new_connection_into_its_phases() {
        let r = Recorder::default();
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        r.push(Event::Dns { host: "api.shop".into(), start: at(1), end: at(11) });
        r.push(Event::TlsStart { host: "api.shop".into(), at: at(31) });
        r.push(Event::Connect { host: "api.shop".into(), start: at(1), end: at(61) });
        let t = r.timing("API.shop", t0, at(161), at(171));
        assert_eq!(t.dns, Some(Duration::from_millis(10)));
        assert_eq!(t.tcp, Some(Duration::from_millis(20)));
        assert_eq!(t.tls, Some(Duration::from_millis(30)));
        assert_eq!(t.waiting, Duration::from_millis(100));
        assert_eq!(t.download, Duration::from_millis(10));
        assert!(!t.reused);
    }

    #[test]
    fn a_send_without_a_new_connection_reused_one() {
        let r = Recorder::default();
        let t0 = Instant::now();
        r.push(Event::Connect { host: "api.shop".into(), start: t0, end: t0 + Duration::from_millis(5) });
        let later = t0 + Duration::from_millis(50);
        let t = r.timing("api.shop", later, later + Duration::from_millis(20), later + Duration::from_millis(25));
        assert!(t.reused);
        assert_eq!((t.dns, t.tcp, t.tls), (None, None, None));
        assert_eq!(t.waiting, Duration::from_millis(20));
    }

    #[test]
    fn reads_the_host_from_the_connect_target() {
        #[derive(Debug)]
        #[allow(dead_code)]
        struct Unnameable(String);
        // Debug of a String quotes it; reqwest's Uri doesn't.
        struct Raw;
        impl Debug for Raw {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("Unnameable(https://API.example:8443/)")
            }
        }
        assert_eq!(target_host(&Raw), "api.example");
    }
}
