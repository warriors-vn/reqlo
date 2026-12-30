//! A WebSocket request, ready to connect: the URL with its query and
//! variables filled in, and the handshake's headers and subprotocols.

use std::collections::BTreeSet;

use crate::inherit::Ancestors;
use crate::model::ApiRequest;
use crate::resolve::resolve_parts;
use crate::template::{VarMap, resolve};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct WsPrepared {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub protocols: Vec<String>,
    pub unresolved: Vec<String>,
    pub missing_host: Vec<String>,
    /// Set when the request speaks Socket.IO, with variables filled in.
    pub socket_io: Option<crate::model::SocketIoConfig>,
}

/// Fills in the request as for HTTP (inherited headers, auth, query params,
/// variables), then turns an `http(s)://` URL into `ws(s)://`.
pub fn prepare(request: &ApiRequest, ancestors: &Ancestors, vars: &VarMap, now: i64) -> Result<WsPrepared, String> {
    let parts = resolve_parts(request, ancestors, vars, now);
    let mut misses: BTreeSet<String> = parts.unresolved.iter().cloned().collect();
    let protocols = request
        .websocket
        .subprotocols
        .iter()
        .map(|p| resolve(p.trim(), vars, &mut misses))
        .filter(|p| !p.is_empty())
        .collect();
    let sio = &request.websocket.socket_io;
    let socket_io = sio.enabled.then(|| crate::model::SocketIoConfig {
        enabled: true,
        path: resolve(sio.path.trim(), vars, &mut misses),
        auth: resolve(sio.auth.trim(), vars, &mut misses),
        listen: sio.listen.iter().map(|e| e.trim().to_owned()).filter(|e| !e.is_empty()).collect(),
    });
    // A handshake has no body to describe.
    let headers = parts.headers.into_iter().filter(|(k, _)| !k.eq_ignore_ascii_case("content-type")).collect();
    Ok(WsPrepared {
        url: websocket_url(&parts.url)?,
        headers,
        protocols,
        unresolved: misses.into_iter().collect(),
        missing_host: parts.missing_host,
        socket_io,
    })
}

/// `ws://` and `wss://` stay; `http://` and `https://` become them. A URL
/// with no host yet (a missing variable) is left for the caller to report.
pub fn websocket_url(url: &str) -> Result<String, String> {
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("ws://") || lower.starts_with("wss://") || !lower.contains("://") {
        return Ok(url.to_owned());
    }
    if let Some(rest) = lower.starts_with("https://").then(|| &url[8..]) {
        return Ok(format!("wss://{rest}"));
    }
    if let Some(rest) = lower.starts_with("http://").then(|| &url[7..]) {
        return Ok(format!("ws://{rest}"));
    }
    let scheme = url.split("://").next().unwrap_or("");
    Err(format!("A WebSocket URL starts with ws:// or wss://, not {scheme}://."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Auth, AuthType, Kv, Protocol};
    use crate::template::var_map;

    #[test]
    fn maps_schemes() {
        assert_eq!(websocket_url("wss://a.io/s").unwrap(), "wss://a.io/s");
        assert_eq!(websocket_url("https://a.io/s").unwrap(), "wss://a.io/s");
        assert_eq!(websocket_url("HTTP://localhost:1/s").unwrap(), "ws://localhost:1/s");
        assert!(websocket_url("ftp://a.io").unwrap_err().contains("ftp://"));
    }

    #[test]
    fn fills_url_headers_auth_and_protocols() {
        let vars = var_map([&[Kv::new("host", "localhost:9000"), Kv::new("proto", "graphql-ws")][..]]);
        let request = ApiRequest {
            protocol: Protocol::Websocket,
            url: "{{host}}/live".into(),
            query_params: vec![Kv::new("room", "1")],
            headers: vec![Kv::new("Content-Type", "application/json"), Kv::new("X-App", "reqlo")],
            auth: Auth { kind: AuthType::Bearer, token: Some("t".into()), ..Auth::default() },
            websocket: crate::model::WebSocketConfig {
                subprotocols: vec!["{{proto}}".into(), " ".into()],
                ..Default::default()
            },
            ..ApiRequest::default()
        };
        let ws = prepare(&request, &Ancestors::default(), &vars, 0).unwrap();
        assert_eq!(ws.url, "ws://localhost:9000/live?room=1");
        assert_eq!(ws.headers, vec![("X-App".into(), "reqlo".into()), ("Authorization".into(), "Bearer t".into())]);
        assert_eq!(ws.protocols, vec!["graphql-ws".to_owned()]);
        assert!(ws.unresolved.is_empty() && ws.missing_host.is_empty());
    }
}
