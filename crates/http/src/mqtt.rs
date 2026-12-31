//! A small MQTT 3.1.1 client: connect to a broker over TCP (`mqtt://`) or
//! TLS (`mqtts://`), subscribe to topics, publish, and see what arrives.
//! It speaks through the same commands and events as a WebSocket, so the
//! same console shows it: a message is a `topic payload` line.

use std::time::Duration;

use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::ws::{WsCommand, WsEvent};

#[derive(Debug, Clone, Default)]
pub struct MqttOptions {
    /// `mqtt://host:1883` or `mqtts://host:8883`; `tcp://` and `ssl://` too.
    pub url: String,
    /// Empty: one is made up.
    pub client_id: String,
    pub username: Option<String>,
    pub password: Option<String>,
    /// Subscribed to once connected, each at its QoS.
    pub topics: Vec<(String, u8)>,
    /// What messages are published with.
    pub qos: u8,
    pub retain: bool,
}

/// Where to connect, from the URL.
#[derive(Debug, Clone, PartialEq)]
struct Broker {
    host: String,
    port: u16,
    tls: bool,
    username: Option<String>,
    password: Option<String>,
}

fn broker(url: &str) -> Result<Broker, String> {
    let url = url.trim();
    let (scheme, rest) =
        url.split_once("://").ok_or_else(|| format!("{url} isn't a broker address: write mqtt://host:1883."))?;
    let tls = match scheme.to_ascii_lowercase().as_str() {
        "mqtt" | "tcp" => false,
        "mqtts" | "ssl" | "tls" => true,
        other => return Err(format!("A broker address starts with mqtt:// or mqtts://, not {other}://.")),
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((u, h)) => (Some(u), h),
        None => (None, authority),
    };
    let (username, password) = match userinfo {
        Some(u) => match u.split_once(':') {
            Some((name, pass)) => (Some(decode(name)), Some(decode(pass))),
            None => (Some(decode(u)), None),
        },
        None => (None, None),
    };
    let (host, port) = if let Some(v6) = hostport.strip_prefix('[') {
        let (host, after) = v6.split_once(']').ok_or("The broker's IPv6 address is missing its ].")?;
        (host.to_owned(), after.strip_prefix(':'))
    } else {
        match hostport.rsplit_once(':') {
            Some((h, p)) => (h.to_owned(), Some(p)),
            None => (hostport.to_owned(), None),
        }
    };
    if host.is_empty() {
        return Err(format!("{url} has no broker host."));
    }
    let port = match port {
        Some(p) => p.parse().map_err(|_| format!("{p} isn't a port."))?,
        None if tls => 8883,
        None => 1883,
    };
    Ok(Broker { host, port, tls, username, password })
}

fn decode(s: &str) -> String {
    percent_encoding::percent_decode_str(s).decode_utf8_lossy().into_owned()
}

// ---- packets ----

fn put_str(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&(s.len() as u16).to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}

/// A packet: its first byte, its remaining length, then `body`.
fn packet(first: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![first];
    let mut len = body.len();
    loop {
        let mut byte = (len % 128) as u8;
        len /= 128;
        if len > 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if len == 0 {
            break;
        }
    }
    out.extend_from_slice(body);
    out
}

fn connect_packet(client_id: &str, username: Option<&str>, password: Option<&str>, keep_alive: u16) -> Vec<u8> {
    let mut body = Vec::new();
    put_str(&mut body, "MQTT");
    body.push(4);
    let mut flags = 0x02; // clean session
    if username.is_some() {
        flags |= 0x80;
    }
    if password.is_some() {
        flags |= 0x40;
    }
    body.push(flags);
    body.extend_from_slice(&keep_alive.to_be_bytes());
    put_str(&mut body, client_id);
    if let Some(u) = username {
        put_str(&mut body, u);
    }
    if let Some(p) = password {
        put_str(&mut body, p);
    }
    packet(0x10, &body)
}

fn subscribe_packet(id: u16, topics: &[(String, u8)]) -> Vec<u8> {
    let mut body = id.to_be_bytes().to_vec();
    for (topic, qos) in topics {
        put_str(&mut body, topic);
        body.push(*qos);
    }
    packet(0x82, &body)
}

fn publish_packet(topic: &str, payload: &[u8], qos: u8, retain: bool, id: u16) -> Vec<u8> {
    let mut body = Vec::new();
    put_str(&mut body, topic);
    if qos > 0 {
        body.extend_from_slice(&id.to_be_bytes());
    }
    body.extend_from_slice(payload);
    packet(0x30 | (qos << 1) | u8::from(retain), &body)
}

fn ack(kind: u8, id: u16) -> Vec<u8> {
    packet(kind, &id.to_be_bytes())
}

/// One whole packet off the front of `buf`: its first byte and body.
fn take_packet(buf: &mut Vec<u8>) -> Result<Option<(u8, Vec<u8>)>, String> {
    let mut len = 0usize;
    let mut shift = 0;
    let mut at = 1;
    loop {
        let Some(&byte) = buf.get(at) else { return Ok(None) };
        len |= ((byte & 0x7f) as usize) << shift;
        at += 1;
        if byte & 0x80 == 0 {
            break;
        }
        shift += 7;
        if shift > 21 {
            return Err("The broker sent a malformed packet.".into());
        }
    }
    if buf.len() < at + len {
        return Ok(None);
    }
    let first = buf[0];
    let body = buf[at..at + len].to_vec();
    buf.drain(..at + len);
    Ok(Some((first, body)))
}

fn id_of(body: &[u8]) -> u16 {
    u16::from_be_bytes([body.first().copied().unwrap_or(0), body.get(1).copied().unwrap_or(0)])
}

/// A received PUBLISH: topic, packet id (0 at QoS 0), payload.
fn read_publish(first: u8, body: &[u8]) -> Option<(String, u16, Vec<u8>)> {
    let len = id_of(body) as usize;
    let topic = String::from_utf8_lossy(body.get(2..2 + len)?).into_owned();
    let mut at = 2 + len;
    let id = if (first >> 1) & 3 > 0 {
        at += 2;
        id_of(body.get(at - 2..)?)
    } else {
        0
    };
    Some((topic, id, body.get(at..)?.to_vec()))
}

fn refused(code: u8) -> String {
    let why = match code {
        1 => "it doesn't speak MQTT 3.1.1",
        2 => "it doesn't accept this client id",
        3 => "the service is unavailable",
        4 => "the username or password is wrong",
        5 => "this client isn't allowed to connect",
        _ => "no reason given",
    };
    format!("The broker refused the connection: {why} (code {code}).")
}

/// `topic payload`, split at the first space or line break.
pub fn split_message(line: &str) -> Result<(&str, &str), String> {
    let line = line.trim_start();
    let (topic, payload) = match line.find([' ', '\n', '\t']) {
        Some(at) => (&line[..at], line[at + 1..].trim_start_matches([' ', '\t'])),
        None => (line, ""),
    };
    if topic.is_empty() || topic.contains(['+', '#']) {
        return Err("Write the topic, then the message: sensors/kitchen 21.5".into());
    }
    Ok((topic, payload))
}

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

async fn open(broker: &Broker) -> Result<Box<dyn Stream>, String> {
    let tcp = tokio::time::timeout(Duration::from_secs(15), TcpStream::connect((broker.host.as_str(), broker.port)))
        .await
        .map_err(|_| format!("{}:{} didn't answer in 15 seconds.", broker.host, broker.port))?
        .map_err(|e| format!("Couldn't reach {}:{}: {e}", broker.host, broker.port))?;
    let _ = tcp.set_nodelay(true);
    if !broker.tls {
        return Ok(Box::new(tcp));
    }
    let name = ServerName::try_from(broker.host.clone()).map_err(|e| format!("{}: {e}", broker.host))?;
    let tls = tokio_rustls::TlsConnector::from(crate::ws::tls_config()?)
        .connect(name, tcp)
        .await
        .map_err(|e| format!("The TLS handshake with {} failed: {e}", broker.host))?;
    Ok(Box::new(tls))
}

const KEEP_ALIVE: u16 = 30;

/// Connects and subscribes, then publishes each `topic payload` line sent
/// and emits each message as one, until closed.
pub async fn run(options: MqttOptions, mut commands: UnboundedReceiver<WsCommand>, mut emit: impl FnMut(WsEvent)) {
    let closed = |emit: &mut dyn FnMut(WsEvent), error: Option<String>| {
        if let Some(e) = error {
            emit(WsEvent::Error(e));
        }
        emit(WsEvent::Closed { code: None, reason: String::new() });
    };
    let broker = match broker(&options.url) {
        Ok(b) => b,
        Err(e) => return closed(&mut emit, Some(e)),
    };
    let stream = match open(&broker).await {
        Ok(s) => s,
        Err(e) => return closed(&mut emit, Some(e)),
    };
    let (mut reader, mut writer) = tokio::io::split(stream);
    let client_id = if options.client_id.trim().is_empty() {
        let mut bytes = [0u8; 4];
        let _ = getrandom::fill(&mut bytes);
        format!("reqlo-{}", u32::from_be_bytes(bytes))
    } else {
        options.client_id.trim().to_owned()
    };
    let username = options.username.clone().or(broker.username.clone());
    let password = options.password.clone().or(broker.password.clone());
    let hello = connect_packet(&client_id, username.as_deref(), password.as_deref(), KEEP_ALIVE);
    if let Err(e) = writer.write_all(&hello).await {
        return closed(&mut emit, Some(format!("Couldn't send CONNECT: {e}")));
    }

    let mut buf = Vec::new();
    let mut chunk = vec![0u8; 16 * 1024];
    let mut next_id: u16 = 0;
    let mut new_id = move || {
        next_id = next_id.wrapping_add(1).max(1);
        next_id
    };
    let mut connected = false;
    let mut error = None;
    let mut ping = tokio::time::interval(Duration::from_secs(u64::from(KEEP_ALIVE)));
    ping.tick().await;
    let qos = options.qos.min(2);
    'run: loop {
        tokio::select! {
            command = commands.recv(), if connected => {
                let out = match command {
                    Some(WsCommand::Text(line)) => match split_message(&line) {
                        Ok((topic, payload)) => publish_packet(topic, payload.as_bytes(), qos, options.retain, new_id()),
                        Err(e) => { emit(WsEvent::Error(e)); continue; }
                    },
                    Some(WsCommand::Close) | None => {
                        let _ = writer.write_all(&packet(0xe0, &[])).await;
                        let _ = writer.shutdown().await;
                        break 'run;
                    }
                };
                if let Err(e) = writer.write_all(&out).await {
                    error = Some(format!("Couldn't publish: {e}"));
                    break 'run;
                }
            }
            _ = ping.tick(), if connected => {
                if writer.write_all(&packet(0xc0, &[])).await.is_err() {
                    break 'run;
                }
            }
            read = reader.read(&mut chunk) => {
                let n = match read {
                    Ok(0) => {
                        if !connected {
                            error = Some("The broker closed the connection before accepting it.".into());
                        }
                        break 'run;
                    }
                    Ok(n) => n,
                    Err(e) => { error = Some(format!("The connection to the broker broke: {e}")); break 'run; }
                };
                buf.extend_from_slice(&chunk[..n]);
                loop {
                    let (first, body) = match take_packet(&mut buf) {
                        Ok(Some(p)) => p,
                        Ok(None) => break,
                        Err(e) => { error = Some(e); break 'run; }
                    };
                    let reply = match first >> 4 {
                        2 => {
                            let code = body.get(1).copied().unwrap_or(0xff);
                            if code != 0 {
                                error = Some(refused(code));
                                break 'run;
                            }
                            connected = true;
                            if options.topics.is_empty() {
                                emit(WsEvent::Open { protocol: Some(format!("MQTT 3.1.1, client {client_id}")) });
                                None
                            } else {
                                Some(subscribe_packet(new_id(), &options.topics))
                            }
                        }
                        9 => {
                            let codes = body.get(2..).unwrap_or_default();
                            let (ok, failed): (Vec<_>, Vec<_>) = options
                                .topics
                                .iter()
                                .zip(codes)
                                .partition(|(_, code)| **code != 0x80);
                            let names = |list: &[(&(String, u8), &u8)]| {
                                list.iter().map(|((t, _), _)| t.as_str()).collect::<Vec<_>>().join(", ")
                            };
                            if !failed.is_empty() {
                                emit(WsEvent::Error(format!("The broker refused to subscribe to {}.", names(&failed))));
                            }
                            let to = if ok.is_empty() { String::new() } else { format!(", subscribed to {}", names(&ok)) };
                            emit(WsEvent::Open { protocol: Some(format!("MQTT 3.1.1, client {client_id}{to}")) });
                            None
                        }
                        3 => match read_publish(first, &body) {
                            Some((topic, id, payload)) => {
                                let text = String::from_utf8_lossy(&payload);
                                let retained = if first & 1 == 1 { " (retained)" } else { "" };
                                emit(WsEvent::Text(format!("{topic}{retained} {text}").trim_end().to_owned()));
                                match (first >> 1) & 3 {
                                    1 => Some(ack(0x40, id)),
                                    2 => Some(ack(0x50, id)),
                                    _ => None,
                                }
                            }
                            None => None,
                        },
                        // PUBREC: our QoS 2 publish arrived; release it.
                        5 => Some(ack(0x62, id_of(&body))),
                        // PUBREL: theirs; complete it.
                        6 => Some(ack(0x70, id_of(&body))),
                        // PUBACK, PUBCOMP, UNSUBACK, PINGRESP.
                        _ => None,
                    };
                    if let Some(reply) = reply
                        && writer.write_all(&reply).await.is_err()
                    {
                        break 'run;
                    }
                }
            }
        }
    }
    closed(&mut emit, error);
}

/// `sensors/#, alerts:1` → each topic with its QoS (`default` when none).
pub fn parse_topics(list: &[String], default: u8) -> Vec<(String, u8)> {
    list.iter()
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
        .map(|t| match t.rsplit_once(':') {
            Some((topic, q)) if matches!(q.trim(), "0" | "1" | "2") => {
                (topic.trim().to_owned(), q.trim().parse().unwrap_or(default))
            }
            _ => (t.to_owned(), default),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_broker_addresses() {
        let b = broker("mqtt://u%40x:p@broker.local").unwrap();
        assert_eq!((b.host.as_str(), b.port, b.tls), ("broker.local", 1883, false));
        assert_eq!((b.username.as_deref(), b.password.as_deref()), (Some("u@x"), Some("p")));
        let b = broker("mqtts://[::1]:9000/x").unwrap();
        assert_eq!((b.host.as_str(), b.port, b.tls), ("::1", 9000, true));
        assert_eq!(broker("ssl://h").unwrap().port, 8883);
        assert!(broker("http://h").is_err());
    }

    #[test]
    fn frames_packets() {
        let big = vec![b'x'; 200];
        let mut p = publish_packet("a/b", &big, 1, true, 7);
        assert_eq!(p[0], 0x33);
        assert_eq!(&p[1..3], &[0xcf, 0x01]); // 2+3+2+200 = 207
        let (first, body) = take_packet(&mut p).unwrap().unwrap();
        assert!(p.is_empty());
        assert_eq!(read_publish(first, &body), Some(("a/b".into(), 7, big)));
        let mut half = connect_packet("c", Some("u"), None, 30);
        half.truncate(5);
        assert_eq!(take_packet(&mut half).unwrap(), None);
        assert_eq!(split_message("  a/b  hello world").unwrap(), ("a/b", "hello world"));
        assert_eq!(split_message("a/b\n{\"x\":1}").unwrap(), ("a/b", "{\"x\":1}"));
        assert!(split_message("a/# x").is_err());
        assert_eq!(
            parse_topics(&["s/#".into(), " alerts:2 ".into(), "".into()], 1),
            vec![("s/#".into(), 1), ("alerts".into(), 2)]
        );
    }

    /// A broker on a local socket: accepts, acknowledges the subscription,
    /// and sends back what is published to it.
    #[tokio::test]
    async fn talks_to_a_broker() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = s.read(&mut chunk).await.unwrap();
                if n == 0 {
                    return;
                }
                buf.extend_from_slice(&chunk[..n]);
                while let Some((first, body)) = take_packet(&mut buf).unwrap() {
                    let reply = match first >> 4 {
                        1 => packet(0x20, &[0, 0]),
                        8 => packet(0x90, &[body[0], body[1], 1]),
                        3 => {
                            let (topic, _, payload) = read_publish(first, &body).unwrap();
                            let mut out = ack(0x40, id_of(&body[2 + topic.len()..]));
                            out.extend(publish_packet(&topic, &payload, 0, false, 0));
                            out
                        }
                        14 => return,
                        _ => continue,
                    };
                    s.write_all(&reply).await.unwrap();
                }
            }
        });
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let options = MqttOptions {
            url: format!("mqtt://127.0.0.1:{port}"),
            client_id: "t".into(),
            topics: vec![("a/#".into(), 1)],
            qos: 1,
            ..Default::default()
        };
        let (etx, mut erx) = tokio::sync::mpsc::unbounded_channel();
        let run = tokio::spawn(run(options, rx, move |e| {
            let _ = etx.send(e);
        }));
        assert_eq!(
            erx.recv().await,
            Some(WsEvent::Open { protocol: Some("MQTT 3.1.1, client t, subscribed to a/#".into()) })
        );
        tx.send(WsCommand::Text("a/b hi there".into())).unwrap();
        assert_eq!(erx.recv().await, Some(WsEvent::Text("a/b hi there".into())));
        tx.send(WsCommand::Close).unwrap();
        assert_eq!(erx.recv().await, Some(WsEvent::Closed { code: None, reason: String::new() }));
        run.await.unwrap();
    }
}
