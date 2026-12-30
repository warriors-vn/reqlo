//! A forward HTTP proxy on 127.0.0.1 that records the calls going through
//! it. Plain `http://` calls are passed on and recorded whole; `https://`
//! ones arrive as `CONNECT` tunnels, which are passed on but can't be read,
//! so only their host is noted. One call per connection (`Connection:
//! close` both ways) keeps it simple.

use std::time::{Duration, Instant};

use reqlo_core::model::now_ms;
use reqlo_core::record::{Exchange, body_text, is_hop_header};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

/// What went through.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Call(Exchange),
    /// An https tunnel to this host:port, passed on unread.
    Tunnel(String),
}

const MAX_HEAD: usize = 64 * 1024;
/// Bodies past this are passed on but not kept.
const KEEP_BODY: usize = 4 * 1024 * 1024;
const IDLE: Duration = Duration::from_secs(60);

/// Binds `port` on 127.0.0.1, or the next free one of the ten after it.
pub async fn bind(port: u16) -> Result<TcpListener, String> {
    for p in (0..10).map_while(|i| port.checked_add(i)) {
        match TcpListener::bind(("127.0.0.1", p)).await {
            Ok(l) => return Ok(l),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && port != 0 => continue,
            Err(e) => return Err(format!("Couldn't start the recording proxy: {e}")),
        }
    }
    Err(format!("Ports {port} to {} are all in use, so the recording proxy couldn't start.", port.saturating_add(9)))
}

pub async fn serve(listener: TcpListener, on_event: impl Fn(Event) + Send + Sync + 'static) {
    let on_event = std::sync::Arc::new(on_event);
    loop {
        let Ok((stream, _)) = listener.accept().await else { continue };
        let on_event = on_event.clone();
        tokio::spawn(async move {
            if let Some(event) = handle(stream).await {
                on_event(event);
            }
        });
    }
}

/// Reads up to the end of the head; gives the head and what came after it.
async fn read_head(stream: &mut TcpStream) -> Option<(String, Vec<u8>)> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 8192];
    loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = buf.split_off(i + 4);
            return Some((String::from_utf8_lossy(&buf).into_owned(), rest));
        }
        if buf.len() > MAX_HEAD {
            return None;
        }
        match tokio::time::timeout(IDLE, stream.read(&mut chunk)).await {
            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => return None,
            Ok(Ok(n)) => buf.extend_from_slice(&chunk[..n]),
        }
    }
}

fn headers_of(head: &str) -> Vec<(String, String)> {
    head.lines()
        .skip(1)
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .collect()
}

fn find<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

async fn reply(stream: &mut TcpStream, status: u16, text: &str) {
    let reason = reqlo_core::model::http_reason(status);
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: \
         close\r\n\r\n",
        text.len()
    );
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(text.as_bytes()).await;
    let _ = stream.shutdown().await;
}

async fn handle(mut client: TcpStream) -> Option<Event> {
    let (head, mut body) = read_head(&mut client).await?;
    let mut request_line = head.lines().next()?.split_whitespace();
    let (method, target) = (request_line.next()?.to_owned(), request_line.next()?.to_owned());
    let headers = headers_of(&head);

    if method.eq_ignore_ascii_case("CONNECT") {
        let Ok(mut upstream) = TcpStream::connect(target.as_str()).await else {
            reply(&mut client, 502, &format!("Couldn't reach {target}.")).await;
            return Some(Event::Tunnel(target));
        };
        client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").await.ok()?;
        if !body.is_empty() {
            upstream.write_all(&body).await.ok()?;
        }
        let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
        return Some(Event::Tunnel(target));
    }

    let Ok(url) =
        url::Url::parse(&target).map_err(|_| ()).and_then(|u| if u.scheme() == "http" { Ok(u) } else { Err(()) })
    else {
        reply(
            &mut client,
            400,
            "This is Reqlo's recording proxy: send it absolute http:// URLs, as a proxy gets them.",
        )
        .await;
        return None;
    };
    // The rest of the body, by its length; chunked bodies to their end.
    let chunked = find(&headers, "transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    let length = find(&headers, "content-length").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
    let mut chunk = [0u8; 8192];
    while if chunked { !body.ends_with(b"0\r\n\r\n") } else { body.len() < length } {
        match tokio::time::timeout(IDLE, client.read(&mut chunk)).await {
            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => break,
            Ok(Ok(n)) => body.extend_from_slice(&chunk[..n]),
        }
    }

    let started = Instant::now();
    let host = url.host_str()?.to_owned();
    let port = url.port_or_known_default().unwrap_or(80);
    let path = match url.query() {
        Some(q) => format!("{}?{q}", url.path()),
        None => url.path().to_owned(),
    };
    let mut exchange = Exchange {
        at: now_ms(),
        method: method.clone(),
        url: url.to_string(),
        request_headers: headers.clone(),
        request_body: body_text(&headers, &body).filter(|b| b.len() <= KEEP_BODY),
        ..Exchange::default()
    };
    let Ok(mut upstream) = TcpStream::connect((host.as_str(), port)).await else {
        reply(&mut client, 502, &format!("Couldn't reach {host}:{port}.")).await;
        return Some(Event::Call(exchange));
    };
    // Plain bodies come back, so the recording can read them.
    let mut out = format!("{method} {path} HTTP/1.1\r\n");
    for (k, v) in &headers {
        if !is_hop_header(k)
            || k.eq_ignore_ascii_case("host")
            || k.eq_ignore_ascii_case("content-length")
            || k.eq_ignore_ascii_case("transfer-encoding")
        {
            out.push_str(&format!("{k}: {v}\r\n"));
        }
    }
    out.push_str("Connection: close\r\n\r\n");
    upstream.write_all(out.as_bytes()).await.ok()?;
    upstream.write_all(&body).await.ok()?;

    let mut response = Vec::new();
    loop {
        match tokio::time::timeout(IDLE, upstream.read(&mut chunk)).await {
            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => break,
            Ok(Ok(n)) => {
                client.write_all(&chunk[..n]).await.ok()?;
                if response.len() <= KEEP_BODY + MAX_HEAD {
                    response.extend_from_slice(&chunk[..n]);
                }
            }
        }
    }
    let _ = client.shutdown().await;
    exchange.duration_ms = started.elapsed().as_millis() as u64;
    if let Some(i) = response.windows(4).position(|w| w == b"\r\n\r\n") {
        let head = String::from_utf8_lossy(&response[..i + 4]).into_owned();
        exchange.status = head.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
        exchange.response_headers = headers_of(&head);
        let body = &response[i + 4..];
        if body.len() <= KEEP_BODY {
            exchange.response_body = body_text(&exchange.response_headers, body);
        }
    }
    Some(Event::Call(exchange))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// A server that answers every request with its own request line, chunked.
    async fn origin() -> u16 {
        let l = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let (mut s, _) = l.accept().await.unwrap();
                tokio::spawn(async move {
                    let (head, _) = read_head(&mut s).await.unwrap();
                    let line = head.lines().next().unwrap().to_owned();
                    let gzip = head.to_ascii_lowercase().contains("accept-encoding");
                    let body = format!("{{\"saw\":\"{line}\",\"gzip\":{gzip}}}");
                    let out = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n",
                        body.len()
                    );
                    s.write_all(out.as_bytes()).await.unwrap();
                    s.shutdown().await.unwrap();
                });
            }
        });
        port
    }

    async fn send(port: u16, raw: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s.write_all(raw.as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        out
    }

    #[tokio::test]
    async fn passes_calls_on_and_records_them() {
        let origin = origin().await;
        let listener = bind(0).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let events = Arc::new(Mutex::new(Vec::new()));
        let seen = events.clone();
        let task = tokio::spawn(serve(listener, move |e| seen.lock().unwrap().push(e)));

        let out = send(
            port,
            &format!(
                "POST http://127.0.0.1:{origin}/users?x=1 HTTP/1.1\r\nHost: 127.0.0.1:{origin}\r\nAccept-Encoding: gzip\r\n\
                 Proxy-Connection: keep-alive\r\nContent-Type: application/json\r\nContent-Length: 7\r\n\r\n{{\"a\":1}}"
            ),
        )
        .await;
        assert!(out.starts_with("HTTP/1.1 200 OK"), "{out}");
        assert!(out.contains(r#""saw":"POST /users?x=1 HTTP/1.1""#) && out.contains(r#""gzip":false"#), "{out}");
        let out = send(port, "GET /not-a-proxy-call HTTP/1.1\r\n\r\n").await;
        assert!(out.starts_with("HTTP/1.1 400"), "{out}");

        tokio::time::sleep(Duration::from_millis(50)).await;
        let events = events.lock().unwrap().clone();
        let [Event::Call(call)] = events.as_slice() else { panic!("{events:?}") };
        assert_eq!((call.method.as_str(), call.status), ("POST", 200));
        assert_eq!(call.url, format!("http://127.0.0.1:{origin}/users?x=1"));
        assert_eq!(call.request_body.as_deref(), Some(r#"{"a":1}"#));
        assert_eq!(call.response_body.as_deref(), Some(r#"{"saw":"POST /users?x=1 HTTP/1.1","gzip":false}"#));
        task.abort();
    }
}
