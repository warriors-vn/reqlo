//! A small HTTP/1.1 server on 127.0.0.1 that answers with a collection's
//! mocks. Each connection carries one request (`Connection: close`), which
//! keeps it simple and is plenty for a mock. Every answer allows any
//! origin, so a web app in development can call it from the browser.
//!
//! Given a real API, a request no mock answers goes there instead, and the
//! call comes back in its [`Hit`] for the app to keep as a new mock.

use std::sync::{Arc, RwLock};
use std::time::Duration;

use reqlo_core::mock_server::{Route, answer};
use reqlo_core::model::now_ms;
use reqlo_core::record::{self, Exchange};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

/// The routes a running server answers with; swap them to follow edits.
pub type Routes = Arc<RwLock<Vec<Route>>>;
/// The real API a miss goes to, such as `https://api.example.com`.
pub type Upstream = Arc<RwLock<Option<String>>>;

/// One request the server answered.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub at: i64,
    pub method: String,
    pub target: String,
    pub status: u16,
    /// The request that answered; `None` for a miss.
    pub route: Option<String>,
    /// A miss the real API answered.
    pub recorded: Option<Exchange>,
}

const MAX_HEAD: usize = 64 * 1024;
const MAX_BODY: usize = 16 * 1024 * 1024;

/// Binds `port` on 127.0.0.1, or the next free one of the ten after it
/// when it's taken. Port 0 asks the OS for any.
pub async fn bind(port: u16) -> Result<TcpListener, String> {
    let mut last = None;
    for p in (0..10).map_while(|i| port.checked_add(i)) {
        match TcpListener::bind(("127.0.0.1", p)).await {
            Ok(l) => return Ok(l),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && port != 0 => last = Some(e),
            Err(e) => return Err(format!("Couldn't start the mock server: {e}")),
        }
    }
    Err(format!(
        "Ports {port} to {} are all in use, so the mock server couldn't start{}.",
        port.saturating_add(9),
        last.map(|e| format!(" ({e})")).unwrap_or_default()
    ))
}

/// Serves until the task is dropped or aborted.
pub async fn serve(
    listener: TcpListener,
    routes: Routes,
    upstream: Upstream,
    on_hit: impl Fn(Hit) + Send + Sync + 'static,
) {
    let on_hit = Arc::new(on_hit);
    loop {
        let Ok((stream, _)) = listener.accept().await else { continue };
        let (routes, upstream, on_hit) = (routes.clone(), upstream.clone(), on_hit.clone());
        tokio::spawn(async move {
            if let Some(hit) = handle(stream, &routes, &upstream).await {
                on_hit(hit);
            }
        });
    }
}

async fn handle(mut stream: TcpStream, routes: &Routes, upstream: &Upstream) -> Option<Hit> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > MAX_HEAD {
            let _ = write(&mut stream, 431, "text/plain", b"Request header too large", None).await;
            return None;
        }
        match tokio::time::timeout(Duration::from_secs(30), stream.read(&mut chunk)).await {
            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => return None,
            Ok(Ok(n)) => buf.extend_from_slice(&chunk[..n]),
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.lines();
    let mut request_line = lines.next()?.split_whitespace();
    let (method, target) = (request_line.next()?.to_owned(), request_line.next()?.to_owned());
    let header = |name: &str| {
        head.lines()
            .skip(1)
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.trim().eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim().to_owned())
    };
    // The body, kept for a real API to get.
    let length = header("content-length").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0).min(MAX_BODY);
    let mut body = buf[head_end..].to_vec();
    while body.len() < length {
        match tokio::time::timeout(Duration::from_secs(30), stream.read(&mut chunk)).await {
            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => break,
            Ok(Ok(n)) => body.extend_from_slice(&chunk[..n]),
        }
    }
    body.truncate(length);
    // A browser's preflight: say yes to everything.
    if method.eq_ignore_ascii_case("OPTIONS") && header("access-control-request-method").is_some() {
        let allow_headers = header("access-control-request-headers").unwrap_or_else(|| "*".into());
        let _ = write(&mut stream, 204, "", b"", Some(&allow_headers)).await;
        return Some(Hit { at: now_ms(), method, target, status: 204, route: None, recorded: None });
    }
    let routes = routes.read().ok()?.clone();
    let reply = answer(&routes, &method, &target, header("x-reqlo-example").as_deref());
    let upstream = upstream.read().ok()?.clone();
    if let (None, Some(base)) = (&reply.route, upstream) {
        let headers: Vec<(String, String)> = head
            .lines()
            .skip(1)
            .filter_map(|l| l.split_once(':'))
            .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
            .filter(|(k, _)| !record::is_hop_header(k) && !k.eq_ignore_ascii_case("x-reqlo-example"))
            .collect();
        let call = forward(&base, &method, &target, headers, body).await;
        let content_type = call
            .response_headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
            .map(|(_, v)| v.clone())
            .unwrap_or_default();
        let (status, answer_body) = match (call.status, &call.response_body) {
            (0, _) => (502, call.response_body.clone().unwrap_or_default()),
            (status, Some(text)) => (status, text.clone()),
            (status, None) => (status, String::new()),
        };
        let _ = write(&mut stream, status, &content_type, answer_body.as_bytes(), None).await;
        let recorded = (call.status > 0 && call.response_body.is_some()).then_some(call);
        return Some(Hit { at: now_ms(), method, target, status, route: None, recorded });
    }
    if reply.delay_ms > 0 {
        tokio::time::sleep(Duration::from_millis(reply.delay_ms.min(60_000))).await;
    }
    let _ = write(&mut stream, reply.status, &reply.content_type, reply.body.as_bytes(), None).await;
    Some(Hit { at: now_ms(), method, target, status: reply.status, route: reply.route, recorded: None })
}

/// Sends a call on to the real API at `base`. A failed one has status 0
/// and the reason as its body.
async fn forward(base: &str, method: &str, target: &str, headers: Vec<(String, String)>, body: Vec<u8>) -> Exchange {
    let base = base.trim().trim_end_matches('/');
    let base = if base.contains("://") { base.to_owned() } else { format!("http://{base}") };
    let url = format!("{base}{target}");
    let mut call = Exchange {
        at: now_ms(),
        method: method.to_owned(),
        url: url.clone(),
        request_body: record::body_text(&headers, &body).filter(|b| !b.is_empty()),
        request_headers: headers.clone(),
        ..Exchange::default()
    };
    let started = std::time::Instant::now();
    let sent = async {
        let client = reqlo_http::HttpClient::new("Reqlo mock").map_err(|e| e.to_string())?;
        let request = reqlo_http::OutgoingRequest {
            url,
            method: method.to_owned(),
            headers,
            body: (!body.is_empty()).then_some(body),
            follow_redirects: true,
            verify_tls: true,
            digest: None,
            http_version: reqlo_http::HttpVersion::Auto,
        };
        let (mut head, mut got) = (None, Vec::new());
        let send = client.send(request, |h| head = Some(h), |c| got.extend_from_slice(&c));
        match tokio::time::timeout(Duration::from_secs(60), send).await {
            Err(_) => return Err("timed out".to_owned()),
            Ok(Err(e)) => return Err(e.to_string()),
            Ok(Ok(_)) => {}
        }
        Ok((head, got))
    };
    match sent.await {
        Ok((Some(head), got)) => {
            call.status = head.status;
            call.response_body = record::body_text(&head.headers, &got);
            call.response_headers = head.headers;
        }
        Ok((None, _)) => call.response_body = Some(format!("Couldn't reach {base}.")),
        Err(e) => call.response_body = Some(format!("Couldn't reach {base}: {e}")),
    }
    call.duration_ms = started.elapsed().as_millis() as u64;
    call
}

async fn write(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
    preflight_headers: Option<&str>,
) -> std::io::Result<()> {
    let reason = reqlo_core::model::http_reason(status);
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\nAccess-Control-Allow-Origin: *\r\n\
         Access-Control-Expose-Headers: *\r\nX-Powered-By: Reqlo mock\r\n",
        body.len()
    );
    if !content_type.is_empty() {
        head.push_str(&format!("Content-Type: {content_type}\r\n"));
    }
    if let Some(headers) = preflight_headers {
        head.push_str(&format!(
            "Access-Control-Allow-Methods: GET, POST, PUT, PATCH, DELETE, HEAD, OPTIONS\r\n\
             Access-Control-Allow-Headers: {headers}\r\nAccess-Control-Max-Age: 600\r\n"
        ));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.shutdown().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqlo_core::model::{ApiRequest, HttpMethod, MockConfig};
    use std::sync::Mutex;

    async fn send(port: u16, raw: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s.write_all(raw.as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        out
    }

    #[tokio::test]
    async fn serves_mocks() {
        let request = ApiRequest {
            name: "User".into(),
            method: HttpMethod::Post,
            url: "{{base}}/users/{{id}}".into(),
            mock: MockConfig {
                enabled: true,
                status: 201,
                content_type: "application/json".into(),
                body: r#"{"id":"{{id}}"}"#.into(),
                ..MockConfig::default()
            },
            ..ApiRequest::default()
        };
        let routes: Routes = Arc::new(RwLock::new(reqlo_core::mock_server::routes([&request])));
        let listener = bind(0).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(Mutex::new(Vec::new()));
        let seen = hits.clone();
        let upstream: Upstream = Arc::default();
        let task = tokio::spawn(serve(listener, routes.clone(), upstream, move |h| seen.lock().unwrap().push(h)));

        let out = send(port, "POST /users/7 HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\n\r\nhello").await;
        assert!(out.starts_with("HTTP/1.1 201 Created\r\n"), "{out}");
        assert!(out.contains("Access-Control-Allow-Origin: *") && out.ends_with(r#"{"id":"7"}"#), "{out}");
        let out = send(port, "GET /users/7 HTTP/1.1\r\n\r\n").await;
        assert!(out.starts_with("HTTP/1.1 405"), "{out}");
        let out = send(
            port,
            "OPTIONS /users/7 HTTP/1.1\r\nAccess-Control-Request-Method: POST\r\nAccess-Control-Request-Headers: x-a\r\n\r\n",
        )
        .await;
        assert!(out.starts_with("HTTP/1.1 204") && out.contains("Allow-Headers: x-a"), "{out}");
        // Edits reach a running server.
        routes.write().unwrap().clear();
        assert!(send(port, "POST /users/7 HTTP/1.1\r\n\r\n").await.starts_with("HTTP/1.1 404"));
        tokio::time::sleep(Duration::from_millis(50)).await;
        let statuses: Vec<u16> = hits.lock().unwrap().iter().map(|h| h.status).collect();
        assert_eq!(statuses, [201, 405, 204, 404]);
        assert_eq!(hits.lock().unwrap()[0].route.as_deref(), Some("User"));
        task.abort();
    }

    #[tokio::test]
    async fn a_miss_goes_to_the_real_api_and_comes_back_recorded() {
        // The "real API": answers every call with its path.
        let real = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let real_port = real.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let (mut s, _) = real.accept().await.unwrap();
                let mut buf = vec![0u8; 4096];
                let n = s.read(&mut buf).await.unwrap();
                let head = String::from_utf8_lossy(&buf[..n]).into_owned();
                let path = head.split_whitespace().nth(1).unwrap_or("").to_owned();
                let body = format!(r#"{{"path":"{path}","auth":{}}}"#, head.contains("Bearer t"));
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(reply.as_bytes()).await;
            }
        });
        let routes: Routes = Arc::default();
        let upstream: Upstream = Arc::new(RwLock::new(Some(format!("127.0.0.1:{real_port}/"))));
        let listener = bind(0).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(Mutex::new(Vec::new()));
        let seen = hits.clone();
        let task = tokio::spawn(serve(listener, routes, upstream.clone(), move |h| seen.lock().unwrap().push(h)));

        let out = send(port, "GET /users/1?x=2 HTTP/1.1\r\nAuthorization: Bearer t\r\n\r\n").await;
        assert!(out.starts_with("HTTP/1.1 200") && out.ends_with(r#"{"path":"/users/1?x=2","auth":true}"#), "{out}");
        // Without it, a miss is a miss again.
        *upstream.write().unwrap() = None;
        assert!(send(port, "GET /users/1 HTTP/1.1\r\n\r\n").await.starts_with("HTTP/1.1 404"));
        // A real API that's down: 502, nothing kept.
        *upstream.write().unwrap() = Some("http://127.0.0.1:1".into());
        assert!(send(port, "GET /x HTTP/1.1\r\n\r\n").await.starts_with("HTTP/1.1 502"));
        tokio::time::sleep(Duration::from_millis(50)).await;
        let hits = hits.lock().unwrap();
        let call = hits[0].recorded.as_ref().unwrap();
        assert_eq!(call.url, format!("http://127.0.0.1:{real_port}/users/1?x=2"));
        assert!(call.request_headers.iter().any(|(k, _)| k == "Authorization"));
        assert!(hits[1].recorded.is_none() && hits[2].recorded.is_none());
        task.abort();
    }

    #[tokio::test]
    async fn moves_past_a_taken_port() {
        let first = bind(0).await.unwrap();
        let taken = first.local_addr().unwrap().port();
        if let Ok(next) = bind(taken).await {
            assert_ne!(next.local_addr().unwrap().port(), taken);
        }
    }
}
