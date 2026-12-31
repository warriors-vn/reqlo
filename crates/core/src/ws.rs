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
    /// Set when the request talks to an MQTT broker, with variables filled
    /// in; the URL is then the broker's, as written.
    pub mqtt: Option<MqttPrepared>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct MqttPrepared {
    pub client_id: String,
    pub topics: Vec<String>,
    pub qos: u8,
    pub retain: bool,
    /// From Basic auth (the request's or an inherited one).
    pub username: Option<String>,
    pub password: Option<String>,
}

/// The user and password a `Basic` Authorization header carries.
fn basic_credentials(headers: &[(String, String)]) -> Option<(String, String)> {
    use base64::Engine as _;
    let (_, value) = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("authorization"))?;
    let encoded = value.trim().strip_prefix("Basic ").or_else(|| value.trim().strip_prefix("basic "))?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(encoded.trim()).ok()?;
    let text = String::from_utf8(bytes).ok()?;
    let (user, pass) = text.split_once(':').unwrap_or((&text, ""));
    Some((user.to_owned(), pass.to_owned()))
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
    let m = &request.websocket.mqtt;
    let mqtt = m.enabled.then(|| {
        let credentials = basic_credentials(&parts.headers);
        MqttPrepared {
            client_id: resolve(m.client_id.trim(), vars, &mut misses),
            topics: m.topics.iter().map(|t| resolve(t.trim(), vars, &mut misses)).filter(|t| !t.is_empty()).collect(),
            qos: m.qos.min(2),
            retain: m.retain,
            username: credentials.as_ref().map(|c| c.0.clone()).filter(|u| !u.is_empty()),
            password: credentials.map(|c| c.1).filter(|p| !p.is_empty()),
        }
    });
    // A handshake has no body to describe.
    let headers = parts.headers.into_iter().filter(|(k, _)| !k.eq_ignore_ascii_case("content-type")).collect();
    let url = if mqtt.is_some() { parts.url.clone() } else { websocket_url(&parts.url)? };
    Ok(WsPrepared {
        url,
        headers,
        protocols,
        unresolved: misses.into_iter().collect(),
        missing_host: parts.missing_host,
        socket_io,
        mqtt,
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

    #[test]
    fn keeps_a_broker_address_and_basic_credentials() {
        let vars = var_map([&[Kv::new("room", "kitchen")][..]]);
        let request = ApiRequest {
            protocol: Protocol::Websocket,
            url: "mqtt://127.0.0.1:1883".into(),
            auth: Auth {
                kind: AuthType::Basic,
                username: Some("ana".into()),
                password: Some("p:w".into()),
                ..Auth::default()
            },
            websocket: crate::model::WebSocketConfig {
                mqtt: crate::model::MqttConfig {
                    enabled: true,
                    topics: vec!["home/{{room}}/#".into(), " ".into()],
                    qos: 7,
                    ..Default::default()
                },
                ..Default::default()
            },
            ..ApiRequest::default()
        };
        let ws = prepare(&request, &Ancestors::default(), &vars, 0).unwrap();
        assert_eq!(ws.url, "mqtt://127.0.0.1:1883");
        let m = ws.mqtt.unwrap();
        assert_eq!(m.topics, vec!["home/kitchen/#".to_owned()]);
        assert_eq!((m.qos, m.username.as_deref(), m.password.as_deref()), (2, Some("ana"), Some("p:w")));
    }
}
