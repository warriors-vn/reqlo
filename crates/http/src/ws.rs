//! WebSocket connections. Unlike a browser, the desktop app can put any
//! header on the handshake, so auth and custom headers reach the server.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use rustls::ClientConfig;
use rustls_platform_verifier::BuilderVerifierExt;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue};
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_tungstenite::{Connector, connect_async_tls_with_config};

/// How long the TCP, TLS and upgrade handshakes may take together.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

/// Where to connect and what to offer.
#[derive(Debug, Clone, Default)]
pub struct WsTarget {
    /// `ws://` or `wss://`.
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// Sent as `Sec-WebSocket-Protocol`; the server picks one.
    pub protocols: Vec<String>,
}

/// What the app tells an open connection to do.
#[derive(Debug, Clone)]
pub enum WsCommand {
    Text(String),
    /// Starts the closing handshake.
    Close,
}

/// What happened on the connection, in order. `Closed` is always last.
#[derive(Debug, Clone, PartialEq)]
pub enum WsEvent {
    /// The upgrade succeeded; the subprotocol the server picked, if any.
    Open {
        protocol: Option<String>,
    },
    Text(String),
    Binary(Vec<u8>),
    /// A failure; a `Closed` follows.
    Error(String),
    Closed {
        code: Option<u16>,
        reason: String,
    },
}

fn tls_config() -> Result<Arc<ClientConfig>, String> {
    static CONFIG: OnceLock<Result<Arc<ClientConfig>, String>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
            let config = ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .and_then(|b| b.with_platform_verifier())
                .map_err(|e| format!("Couldn't set up TLS: {e}"))?
                .with_no_client_auth();
            Ok(Arc::new(config))
        })
        .clone()
}

/// Connects, then relays commands out and frames in until the connection
/// closes. Dropping the command sender closes the connection too.
pub async fn run(target: WsTarget, mut commands: UnboundedReceiver<WsCommand>, mut emit: impl FnMut(WsEvent)) {
    let socket = match connect(&target).await {
        Ok(pair) => pair,
        Err(message) => {
            emit(WsEvent::Error(message));
            emit(WsEvent::Closed { code: None, reason: String::new() });
            return;
        }
    };
    let (stream, protocol) = socket;
    emit(WsEvent::Open { protocol });
    let (mut sink, mut stream) = stream.split();
    let mut close: Option<CloseFrame> = None;
    let mut closing = false;
    loop {
        tokio::select! {
            command = commands.recv(), if !closing => {
                let result = match command {
                    Some(WsCommand::Text(text)) => sink.send(Message::text(text)).await,
                    Some(WsCommand::Close) | None => {
                        closing = true;
                        sink.send(Message::Close(None)).await
                    }
                };
                if let Err(e) = result {
                    if !matches!(e, WsError::ConnectionClosed | WsError::AlreadyClosed) {
                        emit(WsEvent::Error(describe(&e)));
                    }
                    break;
                }
            }
            frame = stream.next() => match frame {
                Some(Ok(Message::Text(text))) => emit(WsEvent::Text(text.to_string())),
                Some(Ok(Message::Binary(bytes))) => emit(WsEvent::Binary(bytes.to_vec())),
                Some(Ok(Message::Close(frame))) => close = frame,
                // tungstenite answers pings itself.
                Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {}
                Some(Err(WsError::ConnectionClosed | WsError::AlreadyClosed)) | None => break,
                Some(Err(e)) => {
                    emit(WsEvent::Error(describe(&e)));
                    break;
                }
            },
        }
    }
    let (code, reason) = close.map(|f| (Some(u16::from(f.code)), f.reason.to_string())).unwrap_or_default();
    emit(WsEvent::Closed { code, reason });
}

type Socket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect(target: &WsTarget) -> Result<(Socket, Option<String>), String> {
    let mut request =
        target.url.as_str().into_client_request().map_err(|e| format!("{} isn't a WebSocket URL: {e}", target.url))?;
    let headers = request.headers_mut();
    for (key, value) in &target.headers {
        let name = HeaderName::from_bytes(key.trim().as_bytes())
            .map_err(|_| format!("\"{key}\" isn't a valid header name."))?;
        let value =
            HeaderValue::from_str(value).map_err(|_| format!("The {key} header has a character it can't carry."))?;
        headers.append(name, value);
    }
    let protocols: Vec<&str> = target.protocols.iter().map(|p| p.trim()).filter(|p| !p.is_empty()).collect();
    if !protocols.is_empty() {
        let value = HeaderValue::from_str(&protocols.join(", "))
            .map_err(|_| "A subprotocol has a character a header can't carry.".to_owned())?;
        headers.insert("sec-websocket-protocol", value);
    }
    let connector = if target.url.starts_with("wss:") { Some(Connector::Rustls(tls_config()?)) } else { None };
    let handshake = connect_async_tls_with_config(request, None, true, connector);
    let (socket, response) = tokio::time::timeout(CONNECT_TIMEOUT, handshake)
        .await
        .map_err(|_| format!("The server didn't finish the handshake within {}s.", CONNECT_TIMEOUT.as_secs()))?
        .map_err(|e| describe(&e))?;
    let protocol = response.headers().get("sec-websocket-protocol").and_then(|v| v.to_str().ok()).map(str::to_owned);
    Ok((socket, protocol))
}

fn describe(error: &WsError) -> String {
    match error {
        WsError::Http(response) => {
            let status = response.status();
            let mut message = format!(
                "The server answered {} {} instead of upgrading to a WebSocket.",
                status.as_u16(),
                status.canonical_reason().unwrap_or("")
            )
            .replace("  ", " ");
            // The body often says why, e.g. a missing subprotocol or token.
            let body = response.body().as_deref().map(String::from_utf8_lossy).unwrap_or_default();
            let body = body.trim();
            if !body.is_empty() {
                let short: String = body.chars().take(300).collect();
                message.push_str(&format!(" It said: {short}"));
            }
            message
        }
        WsError::Io(e) => format!("Couldn't connect: {e}"),
        WsError::Tls(e) => format!("The secure connection failed: {e}"),
        WsError::Url(e) => format!("Not a usable WebSocket URL: {e}"),
        WsError::Protocol(e) => format!("The server broke the WebSocket protocol: {e}"),
        WsError::Capacity(e) => format!("A message was too large: {e}"),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;
    use tokio::sync::mpsc::unbounded_channel;
    use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

    /// Echoes text back with the auth header it saw, then closes on "bye".
    async fn server() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut auth = String::new();
            let callback = |req: &Request, mut res: Response| {
                auth = req.headers().get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
                if let Some(p) = req.headers().get("sec-websocket-protocol") {
                    let first = p.to_str().unwrap().split(',').next().unwrap().trim().to_owned();
                    res.headers_mut().insert("sec-websocket-protocol", first.parse().unwrap());
                }
                Ok(res)
            };
            let mut ws = tokio_tungstenite::accept_hdr_async(tcp, callback).await.unwrap();
            while let Some(Ok(msg)) = ws.next().await {
                if let Message::Text(t) = msg {
                    if t.as_str() == "bye" {
                        ws.close(Some(CloseFrame { code: 4000u16.into(), reason: "done".into() })).await.unwrap();
                        continue;
                    }
                    ws.send(Message::text(format!("{auth}|{t}"))).await.unwrap();
                }
            }
        });
        format!("ws://{addr}/socket")
    }

    #[tokio::test]
    async fn sends_headers_and_relays_frames() {
        let url = server().await;
        let (tx, rx) = unbounded_channel();
        let (etx, mut erx) = unbounded_channel();
        let target = WsTarget {
            url,
            headers: vec![("Authorization".into(), "Bearer t".into())],
            protocols: vec!["json".into(), "chat".into()],
        };
        let task = tokio::spawn(run(target, rx, move |e| etx.send(e).unwrap()));
        assert_eq!(erx.recv().await, Some(WsEvent::Open { protocol: Some("json".into()) }));
        tx.send(WsCommand::Text("hi".into())).unwrap();
        assert_eq!(erx.recv().await, Some(WsEvent::Text("Bearer t|hi".into())));
        tx.send(WsCommand::Text("bye".into())).unwrap();
        assert_eq!(erx.recv().await, Some(WsEvent::Closed { code: Some(4000), reason: "done".into() }));
        task.await.unwrap();
    }

    #[tokio::test]
    async fn reports_a_refused_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let (_tx, rx) = unbounded_channel();
        let mut events = Vec::new();
        run(WsTarget { url: format!("ws://{addr}"), ..WsTarget::default() }, rx, |e| events.push(e)).await;
        assert!(matches!(&events[0], WsEvent::Error(m) if m.starts_with("Couldn't connect")), "{events:?}");
        assert_eq!(events[1], WsEvent::Closed { code: None, reason: String::new() });
    }

    #[tokio::test]
    async fn closes_when_asked() {
        let url = server().await;
        let (tx, rx) = unbounded_channel();
        let (etx, mut erx) = unbounded_channel();
        let task = tokio::spawn(run(WsTarget { url, ..WsTarget::default() }, rx, move |e| etx.send(e).unwrap()));
        assert_eq!(erx.recv().await, Some(WsEvent::Open { protocol: None }));
        tx.send(WsCommand::Close).unwrap();
        assert!(matches!(erx.recv().await, Some(WsEvent::Closed { .. })));
        task.await.unwrap();
    }
}
