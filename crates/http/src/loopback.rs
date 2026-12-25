//! A one-shot HTTP listener on 127.0.0.1 for the browser's redirect back
//! from an OAuth sign-in.

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

const PAGE: &str = "<!doctype html><meta charset=utf-8><title>Reqlo</title>\
<body style=\"font:16px system-ui,sans-serif;margin:4em auto;max-width:28em;color:#333\">\
<h2>Back to Reqlo</h2><p>Reqlo has the sign-in answer. You can close this tab.</p>";

/// Binds the port now, so a port in use is reported before the browser opens.
pub async fn bind(port: u16) -> Result<TcpListener, String> {
    TcpListener::bind(("127.0.0.1", port)).await.map_err(|e| {
        if e.kind() == std::io::ErrorKind::AddrInUse {
            format!("Port {port} is in use, so Reqlo can't hear the sign-in answer. Is another sign-in still open?")
        } else {
            format!("Couldn't listen for the sign-in answer: {e}")
        }
    })
}

/// Answers requests until `accept` takes one: it gets each request's path and
/// query and returns what to hand back, or `None` to keep listening.
pub async fn wait<T>(listener: TcpListener, mut accept: impl FnMut(&str) -> Option<T>) -> T {
    loop {
        let Ok((mut stream, _)) = listener.accept().await else { continue };
        let mut buf = vec![0u8; 8192];
        let mut len = 0;
        // The request line is all that matters; stop at the end of the head.
        while len < buf.len() {
            match stream.read(&mut buf[len..]).await {
                Ok(0) | Err(_) => break,
                Ok(n) => len += n,
            }
            if buf[..len].windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        let head = String::from_utf8_lossy(&buf[..len]);
        let target = head.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("").to_owned();
        let outcome = accept(&target);
        let (status, body) = if outcome.is_some() { ("200 OK", PAGE) } else { ("404 Not Found", "") };
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(response.as_bytes()).await;
        let _ = stream.shutdown().await;
        if let Some(value) = outcome {
            return value;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpStream;

    async fn get(port: u16, target: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s.write_all(format!("GET {target} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        out
    }

    #[tokio::test]
    async fn hands_back_the_matching_request() {
        let listener = bind(0).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let waiting = tokio::spawn(wait(listener, |t| t.starts_with("/cb").then(|| t.to_owned())));
        assert!(get(port, "/favicon.ico").await.starts_with("HTTP/1.1 404"));
        assert!(get(port, "/cb?code=1").await.contains("You can close this tab"));
        assert_eq!(waiting.await.unwrap(), "/cb?code=1");
    }

    #[tokio::test]
    async fn reports_a_busy_port() {
        let first = bind(0).await.unwrap();
        let port = first.local_addr().unwrap().port();
        assert!(bind(port).await.unwrap_err().contains("in use"));
    }
}
