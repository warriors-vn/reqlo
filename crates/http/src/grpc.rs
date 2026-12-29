//! One gRPC call over HTTP/2: the framed request message out, then the
//! reply's head, its framed messages and the trailers that carry the status.

use std::sync::Arc;

use bytes::Bytes;
use http::{HeaderMap, Request};
use rustls::pki_types::ServerName;
use tokio::net::TcpStream;

use crate::timing::{Recorder, tls_config};

#[derive(Debug, Clone, Default)]
pub struct GrpcCall {
    /// `http://host:port` or `https://host:port`.
    pub origin: String,
    /// `/package.Service/Method`.
    pub path: String,
    pub metadata: Vec<(String, String)>,
    /// The framed request message.
    pub body: Vec<u8>,
    pub verify_tls: bool,
    pub user_agent: String,
}

#[derive(Debug, Clone, Default)]
pub struct GrpcReply {
    /// The HTTP status, 200 for any call the server took.
    pub http_status: u16,
    pub headers: Vec<(String, String)>,
    pub trailers: Vec<(String, String)>,
    /// The framed reply messages.
    pub body: Vec<u8>,
    /// `grpc-status`, from the trailers or, for a call that failed at once,
    /// the head.
    pub status: Option<u32>,
    /// `grpc-message`, decoded.
    pub message: String,
}

fn pairs(map: &HeaderMap) -> Vec<(String, String)> {
    map.iter().map(|(k, v)| (k.as_str().to_owned(), String::from_utf8_lossy(v.as_bytes()).into_owned())).collect()
}

fn find<'a>(pairs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    pairs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

/// Makes the call. An `Err` means it never got an answer: no connection,
/// no HTTP/2, or the stream broke.
pub async fn call(call: GrpcCall) -> Result<GrpcReply, String> {
    let (tls, authority) = match call.origin.split_once("://") {
        Some(("https", rest)) => (true, rest.to_owned()),
        Some(("http", rest)) => (false, rest.to_owned()),
        _ => return Err(format!("{} is not a server address.", call.origin)),
    };
    let tcp = TcpStream::connect(&authority).await.map_err(|e| format!("Couldn't connect to {authority}: {e}"))?;
    let _ = tcp.set_nodelay(true);
    if tls {
        let host = authority.rsplit_once(':').map(|(h, _)| h).unwrap_or(&authority);
        let host = host.trim_start_matches('[').trim_end_matches(']').to_owned();
        let mut config = tls_config(call.verify_tls, None, Arc::new(Recorder::default()))?;
        config.alpn_protocols = vec![b"h2".to_vec()];
        let name = ServerName::try_from(host).map_err(|e| e.to_string())?;
        let stream = tokio_rustls::TlsConnector::from(Arc::new(config))
            .connect(name, tcp)
            .await
            .map_err(|e| format!("The TLS handshake with {authority} failed: {e}"))?;
        exchange(stream, &call, "https", &authority).await
    } else {
        exchange(tcp, &call, "http", &authority).await
    }
}

async fn exchange<S>(io: S, call: &GrpcCall, scheme: &str, authority: &str) -> Result<GrpcReply, String>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let speaks = |e: h2::Error| format!("{authority} didn't answer as an HTTP/2 (gRPC) server: {e}");
    let (client, connection) = h2::client::handshake(io).await.map_err(speaks)?;
    let driver = tokio::spawn(async move {
        let _ = connection.await;
    });
    let mut client = client.ready().await.map_err(speaks)?;

    let mut request = Request::post(format!("{scheme}://{authority}{}", call.path))
        .version(http::Version::HTTP_2)
        .header("content-type", "application/grpc")
        .header("te", "trailers")
        .header("user-agent", &call.user_agent);
    for (k, v) in &call.metadata {
        request = request.header(k.as_str(), v.as_str());
    }
    let request = request.body(()).map_err(|e| format!("The metadata can't be sent: {e}"))?;
    let (response, mut send) = client.send_request(request, false).map_err(speaks)?;
    send.send_data(Bytes::from(call.body.clone()), true).map_err(speaks)?;

    let response = response.await.map_err(speaks)?;
    let http_status = response.status().as_u16();
    let headers = pairs(response.headers());
    let mut body = response.into_body();
    let mut data = Vec::new();
    while let Some(chunk) = body.data().await {
        let chunk = chunk.map_err(speaks)?;
        let _ = body.flow_control().release_capacity(chunk.len());
        data.extend_from_slice(&chunk);
    }
    let trailers = body.trailers().await.map_err(speaks)?.map(|t| pairs(&t)).unwrap_or_default();
    driver.abort();

    let from = |name: &str| find(&trailers, name).or_else(|| find(&headers, name));
    let status = from("grpc-status").and_then(|s| s.trim().parse().ok());
    let message = from("grpc-message")
        .map(|m| percent_encoding::percent_decode_str(m).decode_utf8_lossy().into_owned())
        .unwrap_or_default();
    Ok(GrpcReply { http_status, headers, trailers, body: data, status, message })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server that answers any call with one message and the status the
    /// test asks for, after echoing the request's metadata.
    async fn serve(status: &'static str) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut conn = h2::server::handshake(tcp).await.unwrap();
            while let Some(Ok((request, mut respond))) = conn.accept().await {
                let token = request.headers().get("x-token").cloned();
                let mut body = request.into_body();
                let mut got = Vec::new();
                while let Some(Ok(chunk)) = body.data().await {
                    got.extend_from_slice(&chunk);
                }
                let mut head = http::Response::builder().status(200).header("content-type", "application/grpc");
                if let Some(token) = token {
                    head = head.header("x-token", token);
                }
                let mut stream = respond.send_response(head.body(()).unwrap(), false).unwrap();
                // Echo the request's frame back.
                stream.send_data(Bytes::from(got), false).unwrap();
                let mut trailers = HeaderMap::new();
                trailers.insert("grpc-status", status.parse().unwrap());
                trailers.insert("grpc-message", "not%20here".parse().unwrap());
                stream.send_trailers(trailers).unwrap();
            }
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn calls_and_reads_the_status_from_the_trailers() {
        let origin = serve("5").await;
        let body = vec![0, 0, 0, 0, 2, 8, 1];
        let reply = call(GrpcCall {
            origin,
            path: "/demo.Greeter/SayHello".into(),
            metadata: vec![("x-token".into(), "abc".into())],
            body: body.clone(),
            verify_tls: true,
            user_agent: "test".into(),
        })
        .await
        .unwrap();
        assert_eq!(reply.http_status, 200);
        assert_eq!(reply.body, body);
        assert_eq!(reply.status, Some(5));
        assert_eq!(reply.message, "not here");
        assert_eq!(find(&reply.headers, "x-token"), Some("abc"));
    }

    #[tokio::test]
    async fn says_when_nothing_listens() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let err = call(GrpcCall { origin, path: "/a/b".into(), ..Default::default() }).await.unwrap_err();
        assert!(err.starts_with("Couldn't connect"), "{err}");
    }
}
