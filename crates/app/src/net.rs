//! Runs requests on a tokio runtime beside GPUI's executor: reqwest needs
//! tokio, GPUI awaits the result through a oneshot channel.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_channel::oneshot;
use reqlo_core::cookies::Jar;
use reqlo_core::{MockConfig, Prepared, now_ms, oauth2};
use reqlo_http::ws::{WsCommand, WsEvent, WsTarget};
use reqlo_http::{ClientCert, CookieHeader, CookieStore, HttpClient, OutgoingRequest, ProxySettings, loopback};
use url::Url;

/// The most body kept in memory for display; the rest is counted, not kept.
pub const MAX_BODY: usize = 128 * 1024 * 1024;

/// How long a browser sign-in may take.
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, Default)]
pub struct Response {
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<(String, String)>,
    pub url: String,
    pub body: Vec<u8>,
    pub size: usize,
    pub truncated: bool,
    pub duration: Duration,
    pub error: Option<String>,
    /// The request's saved mock answered, not the network.
    pub mocked: bool,
    /// Where the time went, for a send that finished.
    pub timing: Option<reqlo_http::Timing>,
    /// `HTTP/1.1`, `HTTP/2`…; empty before the head arrives.
    pub version: String,
    /// What the post-response script made of it, for Visualize.
    pub visual: Option<reqlo_core::visual::Visual>,
}

fn http_version(version: reqlo_core::model::HttpVersion) -> reqlo_http::HttpVersion {
    use reqlo_core::model::HttpVersion as V;
    match version {
        V::Auto => reqlo_http::HttpVersion::Auto,
        V::Http1 => reqlo_http::HttpVersion::Http1,
        V::Http2 => reqlo_http::HttpVersion::Http2,
    }
}

impl Response {
    pub fn content_type(&self) -> &str {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-type")).map(|(_, v)| v.as_str()).unwrap_or("")
    }

    pub fn is_ok(&self) -> bool {
        self.error.is_none() && (self.status == 101 || (200..400).contains(&self.status))
    }
}

pub struct Net {
    runtime: tokio::runtime::Runtime,
    client: HttpClient,
    proxy: ProxySettings,
    certs: Vec<ClientCert>,
    throttle: Option<reqlo_http::Throttle>,
    /// The open workspace's cookies, which every HTTP send uses.
    pub cookies: Arc<CookieJar>,
}

/// A GET's body, when it answers 2xx within `timeout`.
pub(crate) async fn fetch(url: String, accept: &str, timeout: Duration) -> Option<Vec<u8>> {
    let client = HttpClient::new(&user_agent()).ok()?;
    let request = OutgoingRequest {
        url,
        method: "GET".into(),
        headers: vec![("Accept".into(), accept.into())],
        body: None,
        follow_redirects: true,
        verify_tls: true,
        digest: None,
        http_version: reqlo_http::HttpVersion::Auto,
    };
    let mut status = 0;
    let mut body = Vec::new();
    let send = client.send(request, |h| status = h.status, |chunk| body.extend_from_slice(&chunk));
    tokio::time::timeout(timeout, send).await.ok()?.ok()?;
    (200..300).contains(&status).then_some(body)
}

fn user_agent() -> String {
    format!("Reqlo/{}", env!("CARGO_PKG_VERSION"))
}

/// The jar the HTTP client fills from responses and reads for requests,
/// with which workspace it belongs to and whether it changed since saved.
#[derive(Default)]
pub struct CookieJar {
    state: Mutex<(String, Jar)>,
    changed: AtomicBool,
}

impl CookieJar {
    /// Swaps in a workspace's saved jar.
    pub fn load(&self, workspace_id: &str, mut jar: Jar) {
        jar.purge(now_ms());
        *self.state.lock().unwrap() = (workspace_id.to_owned(), jar);
        self.changed.store(false, Ordering::SeqCst);
    }

    pub fn jar(&self) -> Jar {
        self.state.lock().unwrap().1.clone()
    }

    /// Changes the jar from the UI; it is saved like any other change.
    pub fn update(&self, change: impl FnOnce(&mut Jar)) {
        change(&mut self.state.lock().unwrap().1);
        self.changed.store(true, Ordering::SeqCst);
    }

    /// The workspace and jar to save, if anything changed since the last
    /// call.
    pub fn take_changed(&self) -> Option<(String, Jar)> {
        if !self.changed.swap(false, Ordering::SeqCst) {
            return None;
        }
        let mut state = self.state.lock().unwrap();
        state.1.purge(now_ms());
        Some(state.clone())
    }
}

impl CookieStore for CookieJar {
    fn set_cookies(&self, headers: &mut dyn Iterator<Item = &CookieHeader>, url: &Url) {
        let now = now_ms();
        let mut state = self.state.lock().unwrap();
        for header in headers {
            if let Ok(text) = header.to_str() {
                state.1.store(text, url, now);
                self.changed.store(true, Ordering::SeqCst);
            }
        }
    }

    fn cookies(&self, url: &Url) -> Option<CookieHeader> {
        let header = self.state.lock().unwrap().1.header_for(url, now_ms())?;
        CookieHeader::from_str(&header).ok()
    }
}

pub struct InFlight {
    abort: tokio::task::AbortHandle,
    /// What a send has received so far, for showing a stream as it arrives.
    pub live: Option<Arc<Mutex<Live>>>,
}

/// The response so far, while its body is still arriving.
#[derive(Default)]
pub struct Live {
    pub status: u16,
    pub status_text: String,
    pub content_type: String,
    /// The body kept so far (up to `MAX_LIVE`), and all of its size.
    pub body: Vec<u8>,
    pub size: usize,
    /// Bumped on every chunk, so a reader can tell nothing changed.
    pub version: u64,
}

/// The most of a body shown while it arrives; the whole of it still comes
/// with the finished response.
pub const MAX_LIVE: usize = 1024 * 1024;

impl InFlight {
    pub fn cancel(&self) {
        self.abort.abort();
    }

    /// What a stream had brought when it was stopped, kept as its response;
    /// `None` when nothing had arrived yet.
    pub fn received(&self) -> Option<Response> {
        let live = self.live.as_ref()?.lock().unwrap();
        (live.size > 0).then(|| Response {
            status: live.status,
            status_text: live.status_text.clone(),
            headers: vec![("Content-Type".into(), live.content_type.clone())],
            body: live.body.clone(),
            size: live.size,
            truncated: live.size > live.body.len(),
            ..Response::default()
        })
    }
}

impl Net {
    pub fn new() -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("reqlo-net")
            .enable_all()
            .build()
            .expect("start the network runtime");
        let cookies = Arc::new(CookieJar::default());
        let client = HttpClient::with_cookies(&user_agent(), Some(cookies.clone())).expect("build the HTTP client");
        Self { runtime, client, proxy: ProxySettings::default(), certs: Vec::new(), throttle: None, cookies }
    }

    /// Waits here for what a send gives back, off any GPUI executor.
    pub fn wait<T>(&self, receiver: oneshot::Receiver<T>) -> Option<T> {
        self.runtime.block_on(receiver).ok()
    }

    pub fn proxy(&self) -> &ProxySettings {
        &self.proxy
    }

    /// Sends from now on through `proxy`; a send already going keeps the
    /// route it started on.
    pub fn set_proxy(&mut self, proxy: ProxySettings) -> Result<(), String> {
        self.configure(proxy, self.certs.clone())
    }

    pub fn certs(&self) -> &[ClientCert] {
        &self.certs
    }

    /// Shows these certificates from now on, to the hosts they're for.
    pub fn set_certs(&mut self, certs: Vec<ClientCert>) -> Result<(), String> {
        self.configure(self.proxy.clone(), certs)
    }

    fn configure(&mut self, proxy: ProxySettings, certs: Vec<ClientCert>) -> Result<(), String> {
        self.client = HttpClient::configured(&user_agent(), Some(self.cookies.clone()), proxy.clone(), certs.clone())
            .map_err(|e| e.to_string())?
            .throttled(self.throttle);
        self.proxy = proxy;
        self.certs = certs;
        Ok(())
    }

    /// Slows every HTTP send from now on (`None`: full speed).
    pub fn set_throttle(&mut self, throttle: Option<reqlo_http::Throttle>) {
        self.throttle = throttle;
        self.client = self.client.clone().throttled(throttle);
    }

    /// Starts the request; the receiver yields its response (or is dropped if
    /// the request is cancelled).
    pub fn send(&self, prepared: Prepared) -> (InFlight, oneshot::Receiver<Response>) {
        let (tx, rx) = oneshot::channel();
        let client = self.client.clone();
        let live = Arc::new(Mutex::new(Live::default()));
        let live_writer = live.clone();
        let task = self.runtime.spawn(async move {
            let started = Instant::now();
            let mut response = Response::default();
            let request = OutgoingRequest {
                url: prepared.url,
                method: prepared.method.as_str().to_owned(),
                headers: prepared.headers,
                body: prepared.body,
                follow_redirects: prepared.follow_redirects,
                verify_tls: prepared.verify_tls,
                digest: prepared.digest,
                http_version: http_version(prepared.http_version),
            };
            let mut head = None;
            let mut body = Vec::new();
            let mut size = 0usize;
            let send = client.send(
                request,
                |h| {
                    let mut live = live_writer.lock().unwrap();
                    live.status = h.status;
                    live.status_text = h.status_text.clone();
                    if let Some((_, ct)) = h.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-type")) {
                        live.content_type = ct.clone();
                    }
                    drop(live);
                    head = Some(h);
                },
                |chunk| {
                    size += chunk.len();
                    let room = MAX_BODY.saturating_sub(body.len());
                    body.extend_from_slice(&chunk[..chunk.len().min(room)]);
                    let mut live = live_writer.lock().unwrap();
                    let room = MAX_LIVE.saturating_sub(live.body.len());
                    live.body.extend_from_slice(&chunk[..chunk.len().min(room)]);
                    live.size = size;
                    live.version += 1;
                },
            );
            let outcome = if prepared.timeout_ms > 0 {
                match tokio::time::timeout(Duration::from_millis(prepared.timeout_ms), send).await {
                    Ok(r) => r.map_err(|e| e.to_string()),
                    Err(_) => Err(format!("The request timed out after {} ms.", prepared.timeout_ms)),
                }
            } else {
                send.await.map_err(|e| e.to_string())
            };
            if let Some(h) = head {
                response.status = h.status;
                response.status_text = h.status_text;
                response.headers = h.headers;
                response.url = h.url;
                response.version = h.version;
            }
            match outcome {
                Ok(timing) => response.timing = Some(timing),
                Err(e) => response.error = Some(e),
            }
            response.truncated = size > body.len();
            response.size = size;
            response.body = body;
            response.duration = started.elapsed();
            let _ = tx.send(response);
        });
        (InFlight { abort: task.abort_handle(), live: Some(live) }, rx)
    }

    /// Starts a GraphQL subscription over a WebSocket: each result arrives
    /// as a server-sent event in the live body, until the server completes
    /// it or the send is cancelled (which tells the server to stop).
    pub fn subscribe(&self, prepared: Prepared) -> (InFlight, oneshot::Receiver<Response>) {
        use reqlo_core::graphql_ws::{self, Incoming, Protocol};
        let (tx, rx) = oneshot::channel();
        let live = Arc::new(Mutex::new(Live { content_type: "text/event-stream".into(), ..Live::default() }));
        let live_writer = live.clone();
        let proxy = self.proxy.clone();
        let runtime = self.runtime.handle().clone();
        let task = self.runtime.spawn(async move {
            let started = Instant::now();
            let mut response = Response {
                url: prepared.url.clone(),
                headers: vec![("Content-Type".into(), "text/event-stream".into())],
                ..Response::default()
            };
            let url = match reqlo_core::ws::websocket_url(&prepared.url) {
                Ok(u) => u,
                Err(e) => {
                    response.error = Some(e);
                    let _ = tx.send(response);
                    return;
                }
            };
            let payload: serde_json::Value =
                prepared.body.as_deref().and_then(|b| serde_json::from_slice(b).ok()).unwrap_or_default();
            let headers: Vec<_> = prepared
                .headers
                .iter()
                .filter(|(k, _)| !k.eq_ignore_ascii_case("content-type") && !k.eq_ignore_ascii_case("content-length"))
                .cloned()
                .collect();
            let target = WsTarget {
                url,
                headers: headers.clone(),
                protocols: graphql_ws::PROTOCOLS.iter().map(|p| p.to_string()).collect(),
                proxy,
            };
            let (commands, command_rx) = tokio::sync::mpsc::unbounded_channel();
            let (event_tx, mut events) = tokio::sync::mpsc::unbounded_channel();
            let socket = runtime.spawn(reqlo_http::ws::run(target, command_rx, move |e| {
                let _ = event_tx.send(e);
            }));
            /// Stops the subscription however this task ends, cancelled too.
            struct Stop {
                commands: tokio::sync::mpsc::UnboundedSender<WsCommand>,
                protocol: Option<Protocol>,
                socket: tokio::task::JoinHandle<()>,
                runtime: tokio::runtime::Handle,
            }
            impl Drop for Stop {
                fn drop(&mut self) {
                    if let Some(p) = self.protocol {
                        let _ = self.commands.send(WsCommand::Text(graphql_ws::complete(p)));
                    }
                    let _ = self.commands.send(WsCommand::Close);
                    // Gives the closing handshake a moment, then lets go.
                    let socket = self.socket.abort_handle();
                    self.runtime.spawn(async move {
                        tokio::time::sleep(Duration::from_secs(2)).await;
                        socket.abort();
                    });
                }
            }
            let mut stop = Stop { commands: commands.clone(), protocol: None, socket, runtime: runtime.clone() };
            let mut body = Vec::new();
            let push = |text: String, body: &mut Vec<u8>| {
                let room = MAX_BODY.saturating_sub(body.len());
                body.extend_from_slice(&text.as_bytes()[..text.len().min(room)]);
                let mut live = live_writer.lock().unwrap();
                let room = MAX_LIVE.saturating_sub(live.body.len());
                live.body.extend_from_slice(&text.as_bytes()[..text.len().min(room)]);
                live.size += text.len();
                live.version += 1;
            };
            let mut protocol = Protocol::Modern;
            let mut size = 0usize;
            while let Some(event) = events.recv().await {
                match event {
                    WsEvent::Open { protocol: picked } => {
                        protocol = Protocol::picked(picked.as_deref());
                        response.status = 101;
                        response.status_text = "Switching Protocols".into();
                        let mut live = live_writer.lock().unwrap();
                        live.status = 101;
                        live.status_text = response.status_text.clone();
                        drop(live);
                        if let Some(p) = picked {
                            response.headers.push(("Sec-WebSocket-Protocol".into(), p));
                        }
                        let _ = commands.send(WsCommand::Text(graphql_ws::init(&headers)));
                    }
                    WsEvent::Text(text) => match graphql_ws::read(&text) {
                        Incoming::Ack => {
                            stop.protocol = Some(protocol);
                            let _ = commands.send(WsCommand::Text(graphql_ws::subscribe(protocol, &payload)));
                        }
                        Incoming::Next(data) => {
                            let text = graphql_ws::event("next", &data);
                            size += text.len();
                            push(text, &mut body);
                        }
                        Incoming::Error(data) => {
                            let text = graphql_ws::event("error", &data);
                            size += text.len();
                            push(text, &mut body);
                            response.error = Some(format!("The server ended the subscription with an error: {data}"));
                            break;
                        }
                        Incoming::Complete => {
                            stop.protocol = None;
                            break;
                        }
                        Incoming::Ping => {
                            let _ = commands.send(WsCommand::Text(graphql_ws::pong()));
                        }
                        Incoming::Other => {}
                    },
                    WsEvent::Binary(_) => {}
                    WsEvent::Error(e) => {
                        response.error = Some(e);
                    }
                    WsEvent::Closed { code, reason } => {
                        stop.protocol = None;
                        let code = code.unwrap_or(1005);
                        if response.error.is_none() && (response.status == 0 || code >= 4000) {
                            response.error =
                                Some(format!("The server closed the subscription ({code}) {reason}").trim().to_owned());
                        }
                        break;
                    }
                }
            }
            drop(stop);
            response.truncated = size > body.len();
            response.size = size;
            response.body = body;
            response.duration = started.elapsed();
            let _ = tx.send(response);
        });
        (InFlight { abort: task.abort_handle(), live: Some(live) }, rx)
    }

    /// Fetches `url` as text, apart from the workspace: no cookies, proxy or
    /// certificates of its own. Gives `None` on any failure or a non-2xx.
    pub fn fetch_text(&self, url: String, accept: &'static str) -> oneshot::Receiver<Option<String>> {
        let (tx, rx) = oneshot::channel();
        self.runtime.spawn(async move {
            let body = fetch(url, accept, Duration::from_secs(15)).await;
            let _ = tx.send(body.map(|b| String::from_utf8_lossy(&b).into_owned()));
        });
        rx
    }

    /// Downloads the newer release in `release` (GitHub's release JSON),
    /// checks it and puts it in place of this program; gives the program to
    /// start next.
    pub fn install_update(&self, release: String) -> oneshot::Receiver<Result<std::path::PathBuf, String>> {
        let (tx, rx) = oneshot::channel();
        self.runtime.spawn(async move {
            let _ = tx.send(crate::self_update::install(&release).await);
        });
        rx
    }

    /// Sends one request `total` times, `concurrency` at once, reporting
    /// each send as it finishes. Dropping the run stops it.
    pub fn load(
        &self,
        prepared: Prepared,
        total: usize,
        concurrency: usize,
    ) -> (LoadRun, futures_channel::mpsc::UnboundedReceiver<reqlo_core::load::Sample>) {
        let (tx, rx) = futures_channel::mpsc::unbounded();
        let next = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let prepared = Arc::new(prepared);
        let tasks = (0..concurrency.clamp(1, total.max(1)))
            .map(|_| {
                let (client, next, prepared, tx) = (self.client.clone(), next.clone(), prepared.clone(), tx.clone());
                self.runtime
                    .spawn(async move {
                        while next.fetch_add(1, Ordering::Relaxed) < total {
                            let request = OutgoingRequest {
                                url: prepared.url.clone(),
                                method: prepared.method.as_str().to_owned(),
                                headers: prepared.headers.clone(),
                                body: prepared.body.clone(),
                                follow_redirects: prepared.follow_redirects,
                                verify_tls: prepared.verify_tls,
                                digest: prepared.digest.clone(),
                                http_version: http_version(prepared.http_version),
                            };
                            let started = Instant::now();
                            let mut status = 0;
                            let send = client.send(request, |h| status = h.status, |_| {});
                            let outcome = if prepared.timeout_ms > 0 {
                                match tokio::time::timeout(Duration::from_millis(prepared.timeout_ms), send).await {
                                    Ok(r) => r.map_err(|e| e.to_string()),
                                    Err(_) => Err(format!("Timed out after {} ms", prepared.timeout_ms)),
                                }
                            } else {
                                send.await.map_err(|e| e.to_string())
                            };
                            let sample = reqlo_core::load::Sample {
                                ms: started.elapsed().as_secs_f64() * 1000.0,
                                status,
                                error: outcome.err(),
                            };
                            if tx.unbounded_send(sample).is_err() {
                                return;
                            }
                        }
                    })
                    .abort_handle()
            })
            .collect();
        (LoadRun { tasks }, rx)
    }

    /// Makes a gRPC call, its reply shown as a response: the messages as
    /// JSON, the trailers after the headers, and a failed status as the
    /// HTTP code gRPC's gateway would give it.
    pub fn grpc(
        &self,
        prepared: reqlo_core::grpc::GrpcPrepared,
        pool: reqlo_core::grpc::DescriptorPool,
    ) -> (InFlight, oneshot::Receiver<Response>) {
        use reqlo_core::grpc;
        let (tx, rx) = oneshot::channel();
        let user_agent = user_agent();
        let task = self.runtime.spawn(async move {
            let started = Instant::now();
            let mut response = Response { url: format!("{}{}", prepared.origin, prepared.path), ..Default::default() };
            let call = reqlo_http::grpc::call(reqlo_http::grpc::GrpcCall {
                origin: prepared.origin.clone(),
                path: prepared.path.clone(),
                metadata: prepared.metadata.clone(),
                body: prepared.body.clone(),
                verify_tls: prepared.verify_tls,
                user_agent,
            });
            let outcome = if prepared.timeout_ms > 0 {
                tokio::time::timeout(Duration::from_millis(prepared.timeout_ms), call)
                    .await
                    .unwrap_or_else(|_| Err(format!("The call timed out after {} ms.", prepared.timeout_ms)))
            } else {
                call.await
            };
            match outcome {
                Err(e) => response.error = Some(e),
                Ok(reply) => {
                    let code = reply.status.unwrap_or(2);
                    response.status =
                        if reply.http_status != 200 { reply.http_status } else { grpc::http_status(code) };
                    response.status_text = format!("gRPC {}", grpc::status_name(code));
                    response.headers = reply.headers;
                    response.headers.extend(reply.trailers);
                    let messages = grpc::unframe(&reply.body).and_then(|frames| {
                        frames.iter().map(|f| grpc::decode(&pool, &prepared.path, f)).collect::<Result<Vec<_>, _>>()
                    });
                    let body = match messages {
                        Ok(m) if m.len() == 1 => m.into_iter().next().unwrap_or_default(),
                        Ok(m) if m.is_empty() => {
                            let detail = serde_json::json!({
                                "code": code,
                                "status": grpc::status_name(code),
                                "message": reply.message,
                            });
                            serde_json::to_string_pretty(&detail).unwrap_or_default()
                        }
                        Ok(m) => format!("[\n{}\n]", m.join(",\n")),
                        Err(e) => e,
                    };
                    response.size = reply.body.len();
                    response.body = body.into_bytes();
                }
            }
            response.duration = started.elapsed();
            let _ = tx.send(response);
        });
        (InFlight { abort: task.abort_handle(), live: None }, rx)
    }

    /// Answers with the request's saved mock after its delay, as a send
    /// would, so cancelling and the response view work the same way.
    pub fn mock(&self, mock: &MockConfig, url: String) -> (InFlight, oneshot::Receiver<Response>) {
        let (tx, rx) = oneshot::channel();
        let delay = Duration::from_millis(mock.delay_ms.min(reqlo_core::runner::MAX_DELAY_MS));
        let mut response = Response {
            status: mock.status,
            status_text: http_reason(mock.status).to_owned(),
            headers: Vec::new(),
            url,
            size: mock.body.len(),
            body: mock.body.clone().into_bytes(),
            mocked: true,
            ..Response::default()
        };
        if !mock.content_type.trim().is_empty() {
            response.headers.push(("content-type".into(), mock.content_type.trim().to_owned()));
        }
        let task = self.runtime.spawn(async move {
            let started = Instant::now();
            tokio::time::sleep(delay).await;
            response.duration = started.elapsed();
            let _ = tx.send(response);
        });
        (InFlight { abort: task.abort_handle(), live: None }, rx)
    }

    /// Listens on the OAuth redirect address for the provider's answer to the
    /// sign-in started with `state`. The port is taken before this returns,
    /// so the browser opens only once something is listening.
    pub fn listen_for_sign_in(
        &self,
        state: String,
    ) -> Result<(InFlight, oneshot::Receiver<Result<String, String>>), String> {
        let listener = self.runtime.block_on(loopback::bind(oauth2::REDIRECT_PORT))?;
        let (tx, rx) = oneshot::channel();
        let task = self.runtime.spawn(async move {
            let answer = loopback::wait(listener, |target| oauth2::parse_callback(target, &state).transpose());
            let outcome = tokio::time::timeout(SIGN_IN_TIMEOUT, answer).await.unwrap_or_else(|_| {
                Err("Nobody finished signing in within 5 minutes, so Reqlo stopped waiting.".into())
            });
            let _ = tx.send(outcome);
        });
        Ok((InFlight { abort: task.abort_handle(), live: None }, rx))
    }

    /// Starts a mock server on `port` (or the next free one), answering with
    /// `routes`; each answered request arrives on the receiver. Gives the
    /// port it took.
    pub fn start_mock(
        &self,
        port: u16,
        routes: crate::mock_server::Routes,
        upstream: crate::mock_server::Upstream,
    ) -> Result<(u16, InFlight, futures_channel::mpsc::UnboundedReceiver<crate::mock_server::Hit>), String> {
        let listener = self.runtime.block_on(crate::mock_server::bind(port))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let (tx, rx) = futures_channel::mpsc::unbounded();
        let task = self.runtime.spawn(crate::mock_server::serve(listener, routes, upstream, move |hit| {
            let _ = tx.unbounded_send(hit);
        }));
        Ok((port, InFlight { abort: task.abort_handle(), live: None }, rx))
    }

    /// Starts the recording proxy on `port` or the next free one.
    pub fn start_recorder(
        &self,
        port: u16,
    ) -> Result<(u16, InFlight, futures_channel::mpsc::UnboundedReceiver<crate::record_proxy::Event>), String> {
        let listener = self.runtime.block_on(crate::record_proxy::bind(port))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let (tx, rx) = futures_channel::mpsc::unbounded();
        let task = self.runtime.spawn(crate::record_proxy::serve(listener, move |event| {
            let _ = tx.unbounded_send(event);
        }));
        Ok((port, InFlight { abort: task.abort_handle(), live: None }, rx))
    }

    /// Opens a WebSocket; its events arrive on the connection's receiver
    /// until `Closed`.
    /// Opens a WebSocket; with Socket.IO options, speaks Socket.IO over it.
    pub fn connect_ws(
        &self,
        mut target: WsTarget,
        socket_io: Option<reqlo_http::socketio::SioOptions>,
    ) -> WsConnection {
        target.proxy = self.proxy.clone();
        let (commands, command_rx) = tokio::sync::mpsc::unbounded_channel();
        let (event_tx, events) = futures_channel::mpsc::unbounded();
        let emit = move |event| {
            let _ = event_tx.unbounded_send(event);
        };
        let task = match socket_io {
            Some(options) => self.runtime.spawn(reqlo_http::socketio::run(target, options, command_rx, emit)),
            None => self.runtime.spawn(reqlo_http::ws::run(target, command_rx, emit)),
        };
        WsConnection { commands, events: Some(events), abort: task.abort_handle() }
    }

    /// Connects to an MQTT broker; messages come and go through the same
    /// connection as a WebSocket's, as `topic payload` lines.
    pub fn connect_mqtt(&self, options: reqlo_http::mqtt::MqttOptions) -> WsConnection {
        let (commands, command_rx) = tokio::sync::mpsc::unbounded_channel();
        let (event_tx, events) = futures_channel::mpsc::unbounded();
        let emit = move |event| {
            let _ = event_tx.unbounded_send(event);
        };
        let task = self.runtime.spawn(reqlo_http::mqtt::run(options, command_rx, emit));
        WsConnection { commands, events: Some(events), abort: task.abort_handle() }
    }
}

/// A load test going on; dropping it stops every worker.
pub struct LoadRun {
    tasks: Vec<tokio::task::AbortHandle>,
}

impl Drop for LoadRun {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
    }
}

/// An open (or opening) WebSocket. Dropping it closes the connection.
pub struct WsConnection {
    pub commands: tokio::sync::mpsc::UnboundedSender<WsCommand>,
    pub events: Option<futures_channel::mpsc::UnboundedReceiver<WsEvent>>,
    abort: tokio::task::AbortHandle,
}

impl WsConnection {
    /// Gives up at once, without a closing handshake.
    pub fn abort(&self) {
        self.abort.abort();
    }
}

pub use reqlo_core::http_reason;
