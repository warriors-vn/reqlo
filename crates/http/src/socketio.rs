//! Socket.IO over a WebSocket: the Engine.IO v4 handshake and heartbeat,
//! joining a namespace, and turning events into readable lines and back.
//!
//! The console speaks in lines like `chat {"text":"hi"}`: the event name,
//! then its data as JSON (or plain text, sent as a string).

use serde_json::Value;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use crate::ws::{self, WsCommand, WsEvent, WsTarget};

/// The server path Socket.IO listens on unless told otherwise.
pub const DEFAULT_PATH: &str = "/socket.io/";

#[derive(Debug, Clone, Default)]
pub struct SioOptions {
    /// The server's Socket.IO path; empty means `/socket.io/`.
    pub path: String,
    /// JSON sent with the namespace connect, e.g. `{"token":"…"}`.
    pub auth: String,
    /// Events to show; empty shows every event.
    pub listen: Vec<String>,
}

/// Splits a URL as the JavaScript client reads it: the path names the
/// namespace, and the engine lives at `path` on the same host. Returns the
/// URL to open and the namespace.
pub fn engine_url(url: &str, path: &str) -> (String, String) {
    let (scheme, rest) = url.split_once("://").unwrap_or(("ws", url));
    let (before_query, query) = rest.split_once('?').map_or((rest, ""), |(a, q)| (a, q));
    let (authority, ns) = before_query.find('/').map_or((before_query, "/"), |i| before_query.split_at(i));
    let ns = ns.trim_end_matches('/');
    let ns = if ns.is_empty() { "/".to_owned() } else { ns.to_owned() };
    let mut path = if path.trim().is_empty() { DEFAULT_PATH.to_owned() } else { path.trim().to_owned() };
    if !path.starts_with('/') {
        path.insert(0, '/');
    }
    if !path.ends_with('/') {
        path.push('/');
    }
    let mut query: Vec<&str> =
        query.split('&').filter(|p| !p.is_empty() && !p.starts_with("EIO=") && !p.starts_with("transport=")).collect();
    query.extend(["EIO=4", "transport=websocket"]);
    (format!("{scheme}://{authority}{path}?{}", query.join("&")), ns)
}

/// A Socket.IO packet, after the Engine.IO `4` that carries it.
#[derive(Debug, Clone, PartialEq)]
pub struct Packet {
    /// 0 connect, 1 disconnect, 2 event, 3 ack, 4 connect error, 5 binary
    /// event, 6 binary ack.
    pub kind: u8,
    pub namespace: String,
    pub ack: Option<u64>,
    pub data: Option<Value>,
}

pub fn parse(text: &str) -> Option<Packet> {
    let mut rest = text;
    let kind = rest.chars().next()?.to_digit(10)? as u8;
    rest = &rest[1..];
    if matches!(kind, 5 | 6)
        && let Some(i) = rest.find('-')
    {
        rest = &rest[i + 1..];
    }
    let mut namespace = "/".to_owned();
    if rest.starts_with('/') {
        let end = rest.find(',').unwrap_or(rest.len());
        namespace = rest[..end].to_owned();
        rest = rest.get(end + 1..).unwrap_or("");
    }
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    let ack = (digits > 0).then(|| rest[..digits].parse().ok()).flatten();
    rest = &rest[digits..];
    let data = (!rest.is_empty()).then(|| serde_json::from_str(rest).ok()).flatten();
    Some(Packet { kind, namespace, ack, data })
}

fn prefix(namespace: &str) -> String {
    if namespace == "/" { String::new() } else { format!("{namespace},") }
}

/// `chat {"a":1}` → `42["chat",{"a":1}]`; data that isn't JSON goes as a
/// string. A line with nothing after the event name sends no data.
pub fn encode_event(namespace: &str, line: &str) -> Result<String, String> {
    let line = line.trim();
    let (event, data) = line.split_once(char::is_whitespace).map_or((line, ""), |(e, d)| (e, d.trim()));
    if event.is_empty() {
        return Err("Start the message with the event name, e.g. chat {\"text\":\"hi\"}.".into());
    }
    let mut args = vec![Value::String(event.to_owned())];
    if !data.is_empty() {
        args.push(serde_json::from_str(data).unwrap_or_else(|_| Value::String(data.to_owned())));
    }
    Ok(format!("42{}{}", prefix(namespace), Value::Array(args)))
}

/// How an event reads in the log: `chat {"a":1}`, with several arguments
/// as a JSON array.
fn describe(args: &[Value]) -> String {
    match args {
        [] => String::new(),
        [one] => one.to_string(),
        many => Value::Array(many.to_vec()).to_string(),
    }
}

fn connect_packet(namespace: &str, auth: &str) -> Result<String, String> {
    let auth = auth.trim();
    if auth.is_empty() {
        return Ok(format!("40{}", prefix(namespace).trim_end_matches(',')));
    }
    let value: Value = serde_json::from_str(auth).map_err(|e| format!("The auth payload isn't valid JSON: {e}"))?;
    if !value.is_object() {
        return Err("The auth payload has to be a JSON object.".into());
    }
    Ok(format!("40{}{value}", prefix(namespace)))
}

/// Connects, joins the URL's namespace, answers the server's pings, and
/// relays events both ways until the connection closes.
pub async fn run(
    mut target: WsTarget,
    options: SioOptions,
    mut commands: UnboundedReceiver<WsCommand>,
    mut emit: impl FnMut(WsEvent),
) {
    let (url, namespace) = engine_url(&target.url, &options.path);
    let connect = match connect_packet(&namespace, &options.auth) {
        Ok(p) => p,
        Err(e) => {
            emit(WsEvent::Error(e));
            emit(WsEvent::Closed { code: None, reason: String::new() });
            return;
        }
    };
    target.url = url;
    let (out, out_rx) = unbounded_channel();
    let (in_tx, mut incoming) = unbounded_channel();
    let socket = ws::run(target, out_rx, move |e| {
        let _ = in_tx.send(e);
    });
    tokio::pin!(socket);
    let mut socket_done = false;
    let mut joined = false;
    loop {
        tokio::select! {
            () = &mut socket, if !socket_done => socket_done = true,
            command = commands.recv(), if joined => match command {
                Some(WsCommand::Text(line)) => match encode_event(&namespace, &line) {
                    Ok(packet) => { let _ = out.send(WsCommand::Text(packet)); }
                    Err(e) => emit(WsEvent::Error(e)),
                },
                Some(WsCommand::Close) | None => {
                    let _ = out.send(WsCommand::Text(format!("41{}", prefix(&namespace).trim_end_matches(','))));
                    let _ = out.send(WsCommand::Close);
                    joined = false;
                }
            },
            event = incoming.recv() => match event {
                // Waits for the engine's open packet before joining.
                Some(WsEvent::Open { .. }) => {}
                Some(WsEvent::Text(text)) => {
                    let (kind, body) = text.split_at(text.len().min(1));
                    match kind {
                        "0" => { let _ = out.send(WsCommand::Text(connect.clone())); }
                        "2" => { let _ = out.send(WsCommand::Text(format!("3{body}"))); }
                        "1" => { let _ = out.send(WsCommand::Close); }
                        "4" => match parse(body).filter(|p| p.namespace == namespace) {
                            Some(p) => match p.kind {
                                0 => {
                                    joined = true;
                                    let sid = p.data.as_ref().and_then(|d| d.get("sid")).and_then(Value::as_str);
                                    let ns = if namespace == "/" { String::new() } else { format!(" {namespace}") };
                                    let sid = sid.map(|s| format!(", sid {s}")).unwrap_or_default();
                                    emit(WsEvent::Open { protocol: Some(format!("Socket.IO{ns}{sid}")) });
                                }
                                1 => {
                                    emit(WsEvent::Error("The server disconnected this namespace.".into()));
                                    let _ = out.send(WsCommand::Close);
                                }
                                4 => {
                                    let why = p.data.as_ref().and_then(|d| d.get("message")).and_then(Value::as_str);
                                    emit(WsEvent::Error(format!(
                                        "The server refused to join {namespace}: {}",
                                        why.unwrap_or("no reason given")
                                    )));
                                    let _ = out.send(WsCommand::Close);
                                }
                                2 | 5 => {
                                    let args = p.data.as_ref().and_then(Value::as_array).cloned().unwrap_or_default();
                                    let event = args.first().and_then(Value::as_str).unwrap_or("").to_owned();
                                    if options.listen.is_empty() || options.listen.iter().any(|l| l == &event) {
                                        let data = describe(&args[1.min(args.len())..]);
                                        let line = if data.is_empty() { event } else { format!("{event} {data}") };
                                        emit(WsEvent::Text(line));
                                    }
                                }
                                _ => {
                                    let args = p.data.as_ref().and_then(Value::as_array).cloned().unwrap_or_default();
                                    let id = p.ack.map(|a| format!(" {a}")).unwrap_or_default();
                                    emit(WsEvent::Text(format!("ack{id} {}", describe(&args)).trim_end().to_owned()));
                                }
                            },
                            None if parse(body).is_none() => emit(WsEvent::Text(text)),
                            None => {}
                        },
                        // Pongs, upgrades and no-ops.
                        "3" | "5" | "6" => {}
                        _ => emit(WsEvent::Text(text)),
                    }
                }
                Some(other) => {
                    let closed = matches!(other, WsEvent::Closed { .. });
                    emit(other);
                    if closed {
                        return;
                    }
                }
                None => return,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::Message;

    #[test]
    fn reads_the_namespace_from_the_path() {
        assert_eq!(
            engine_url("ws://h:3000", ""),
            ("ws://h:3000/socket.io/?EIO=4&transport=websocket".into(), "/".into())
        );
        assert_eq!(
            engine_url("wss://h/chat/?token=1", "/io"),
            ("wss://h/io/?token=1&EIO=4&transport=websocket".into(), "/chat".into())
        );
    }

    #[test]
    fn parses_and_encodes_packets() {
        let p = parse("2/chat,12[\"msg\",{\"a\":1}]").unwrap();
        assert_eq!((p.kind, p.namespace.as_str(), p.ack), (2, "/chat", Some(12)));
        assert_eq!(p.data.unwrap()[1]["a"], 1);
        assert_eq!(parse("0{\"sid\":\"x\"}").unwrap().namespace, "/");
        assert_eq!(encode_event("/", "chat {\"a\":1}").unwrap(), "42[\"chat\",{\"a\":1}]");
        assert_eq!(encode_event("/n", "hi there").unwrap(), "42/n,[\"hi\",\"there\"]");
        assert_eq!(encode_event("/", "ping").unwrap(), "42[\"ping\"]");
        assert_eq!(connect_packet("/n", "{\"t\":1}").unwrap(), "40/n,{\"t\":1}");
        assert_eq!(connect_packet("/", "").unwrap(), "40");
        assert!(connect_packet("/", "[1]").is_err());
    }

    /// A tiny Socket.IO server: opens, pings once, accepts the namespace
    /// connect and echoes each event back as `echo`.
    #[tokio::test]
    async fn joins_answers_pings_and_relays_events() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            ws.send(Message::text("0{\"sid\":\"e1\",\"pingInterval\":25000}")).await.unwrap();
            ws.send(Message::text("2")).await.unwrap();
            let mut seen = Vec::new();
            while let Some(Ok(Message::Text(t))) = ws.next().await {
                let t = t.to_string();
                seen.push(t.clone());
                if t.starts_with("40") {
                    ws.send(Message::text("40/chat,{\"sid\":\"s1\"}")).await.unwrap();
                    ws.send(Message::text("42/chat,[\"hidden\",1]")).await.unwrap();
                } else if let Some(body) = t.strip_prefix("42/chat,") {
                    let args: Value = serde_json::from_str(body).unwrap();
                    ws.send(Message::text(format!("42/chat,[\"echo\",{}]", args[1]))).await.unwrap();
                } else if t.starts_with("41") {
                    break;
                }
            }
            seen
        });
        let (tx, rx) = unbounded_channel();
        let (etx, mut erx) = unbounded_channel();
        let target = WsTarget { url: format!("ws://{addr}/chat"), ..WsTarget::default() };
        let options =
            SioOptions { auth: "{\"token\":\"t\"}".into(), listen: vec!["echo".into()], ..Default::default() };
        let client = tokio::spawn(run(target, options, rx, move |e| etx.send(e).unwrap()));
        assert_eq!(erx.recv().await, Some(WsEvent::Open { protocol: Some("Socket.IO /chat, sid s1".into()) }));
        tx.send(WsCommand::Text("say {\"text\":\"hi\"}".into())).unwrap();
        assert_eq!(erx.recv().await, Some(WsEvent::Text("echo {\"text\":\"hi\"}".into())));
        tx.send(WsCommand::Close).unwrap();
        let seen = server.await.unwrap();
        assert_eq!(seen[0], "40/chat,{\"token\":\"t\"}");
        assert_eq!(seen[1], "3");
        assert_eq!(seen[2], "42/chat,[\"say\",{\"text\":\"hi\"}]");
        drop(tx);
        let _ = client.await;
    }
}
