//! GraphQL subscriptions over WebSocket: telling a subscription from a
//! query, and the messages of the two protocols servers speak,
//! `graphql-transport-ws` (graphql-ws) and the older `graphql-ws`
//! (subscriptions-transport-ws).

use serde_json::{Value, json};

/// Offered in this order: the server picks one.
pub const PROTOCOLS: [&str; 2] = ["graphql-transport-ws", "graphql-ws"];
/// The one subscription a send starts.
pub const ID: &str = "1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    /// `graphql-transport-ws`: subscribe / next / complete, ping / pong.
    Modern,
    /// `graphql-ws`: start / data / stop, ka.
    Legacy,
}

impl Protocol {
    /// From the subprotocol the server picked; none means it didn't say,
    /// and the modern one is tried.
    pub fn picked(protocol: Option<&str>) -> Self {
        match protocol {
            Some(p) if p.trim().eq_ignore_ascii_case("graphql-ws") => Protocol::Legacy,
            _ => Protocol::Modern,
        }
    }
}

/// Whether sending `query` starts a subscription: the operation named
/// `operation`, or the only operation when no name is given.
pub fn is_subscription(query: &str, operation: &str) -> bool {
    let ops = operations(query);
    let operation = operation.trim();
    match ops.iter().find(|(_, name)| !operation.is_empty() && name.as_deref() == Some(operation)) {
        Some((kind, _)) => kind == "subscription",
        None => ops.len() == 1 && ops[0].0 == "subscription",
    }
}

/// Each operation's kind and name, in order. Fragments aren't operations; a
/// bare `{ … }` is a query.
fn operations(query: &str) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut words: Vec<String> = Vec::new();
    let mut chars = query.chars().peekable();
    let mut word = String::new();
    let flush = |word: &mut String, words: &mut Vec<String>, depth: usize| {
        if !word.is_empty() && depth == 0 {
            words.push(std::mem::take(word));
        }
        word.clear();
    };
    while let Some(c) = chars.next() {
        match c {
            '#' => {
                flush(&mut word, &mut words, depth);
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            '"' => {
                flush(&mut word, &mut words, depth);
                let mut escaped = false;
                for c in chars.by_ref() {
                    match (escaped, c) {
                        (false, '\\') => escaped = true,
                        (false, '"') => break,
                        _ => escaped = false,
                    }
                }
            }
            '{' => {
                flush(&mut word, &mut words, depth);
                if depth == 0 {
                    // The words since the last operation say what this one is.
                    let kind = words
                        .iter()
                        .position(|w| matches!(w.as_str(), "query" | "mutation" | "subscription" | "fragment"));
                    match kind {
                        Some(at) if words[at] == "fragment" => {}
                        Some(at) => out.push((words[at].clone(), words.get(at + 1).cloned())),
                        None => out.push(("query".into(), None)),
                    }
                    words.clear();
                }
                depth += 1;
            }
            '}' => {
                flush(&mut word, &mut words, depth);
                depth = depth.saturating_sub(1);
            }
            '(' => {
                flush(&mut word, &mut words, depth);
                // Variable definitions: skip to the matching ')'.
                if depth == 0 {
                    let mut nested = 1;
                    for c in chars.by_ref() {
                        match c {
                            '(' => nested += 1,
                            ')' => {
                                nested -= 1;
                                if nested == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            c if c.is_alphanumeric() || c == '_' => word.push(c),
            _ => flush(&mut word, &mut words, depth),
        }
    }
    out
}

/// The first message: `payload` carries what a server reads auth from.
pub fn init(headers: &[(String, String)]) -> String {
    let mut map = serde_json::Map::new();
    let mut all = serde_json::Map::new();
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("content-type") || k.eq_ignore_ascii_case("content-length") {
            continue;
        }
        all.insert(k.clone(), Value::String(v.clone()));
        // Apollo-style servers read connection params at the top level.
        if k.eq_ignore_ascii_case("authorization") {
            map.insert(k.clone(), Value::String(v.clone()));
        }
    }
    if !all.is_empty() {
        map.insert("headers".into(), Value::Object(all));
    }
    let mut message = json!({ "type": "connection_init" });
    if !map.is_empty() {
        message["payload"] = Value::Object(map);
    }
    message.to_string()
}

/// Starts the subscription; `payload` is the body a GraphQL POST would send.
pub fn subscribe(protocol: Protocol, payload: &Value) -> String {
    let kind = match protocol {
        Protocol::Modern => "subscribe",
        Protocol::Legacy => "start",
    };
    json!({ "id": ID, "type": kind, "payload": payload }).to_string()
}

/// Ends the subscription.
pub fn complete(protocol: Protocol) -> String {
    let kind = match protocol {
        Protocol::Modern => "complete",
        Protocol::Legacy => "stop",
    };
    json!({ "id": ID, "type": kind }).to_string()
}

pub fn pong() -> String {
    json!({ "type": "pong" }).to_string()
}

#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    /// The server took `connection_init`: subscribe now.
    Ack,
    /// A result, as `{ data, errors }`.
    Next(Value),
    /// The subscription or the connection failed.
    Error(Value),
    /// The server ended the subscription.
    Complete,
    /// Answer with `pong`.
    Ping,
    /// Keep-alive or anything else: nothing to do.
    Other,
}

pub fn read(text: &str) -> Incoming {
    let Ok(message) = serde_json::from_str::<Value>(text) else { return Incoming::Other };
    let payload = message.get("payload").cloned().unwrap_or(Value::Null);
    match message.get("type").and_then(Value::as_str).unwrap_or_default() {
        "connection_ack" => Incoming::Ack,
        "next" | "data" => Incoming::Next(payload),
        "error" | "connection_error" => Incoming::Error(payload),
        "complete" => Incoming::Complete,
        "ping" => Incoming::Ping,
        _ => Incoming::Other,
    }
}

/// One event as `text/event-stream` writes it, so a subscription shows in
/// the same Events list as server-sent events.
pub fn event(kind: &str, data: &Value) -> String {
    format!("event: {kind}\ndata: {data}\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_subscriptions_from_queries() {
        assert!(is_subscription("subscription OnPost($id: ID!) { postAdded(id: $id) { id } }", ""));
        assert!(is_subscription("# a note\nsubscription { tick }", ""));
        assert!(!is_subscription("{ posts { id } }", ""));
        assert!(!is_subscription("query Q { subscription }", ""));
        let both = "query A { a } subscription B { b(x: \"{ subscription\") }";
        assert!(!is_subscription(both, ""));
        assert!(is_subscription(both, "B"));
        assert!(!is_subscription(both, "A"));
        assert!(is_subscription("fragment F on Post { id } subscription S { p { ...F } }", ""));
    }

    #[test]
    fn speaks_both_protocols() {
        assert_eq!(Protocol::picked(Some("graphql-ws")), Protocol::Legacy);
        assert_eq!(Protocol::picked(None), Protocol::Modern);
        let init: Value = serde_json::from_str(&init(&[
            ("Authorization".into(), "Bearer t".into()),
            ("Content-Type".into(), "x".into()),
        ]))
        .unwrap();
        assert_eq!(init["payload"]["Authorization"], "Bearer t");
        assert_eq!(init["payload"]["headers"], json!({"Authorization": "Bearer t"}));
        assert_eq!(super::init(&[]), r#"{"type":"connection_init"}"#);
        let start: Value = serde_json::from_str(&subscribe(Protocol::Legacy, &json!({"query": "q"}))).unwrap();
        assert_eq!(start, json!({"id": "1", "type": "start", "payload": {"query": "q"}}));
        assert_eq!(
            read(r#"{"type":"next","id":"1","payload":{"data":{"n":1}}}"#),
            Incoming::Next(json!({"data":{"n":1}}))
        );
        assert_eq!(read(r#"{"type":"ka"}"#), Incoming::Other);
        assert_eq!(read(r#"{"type":"ping"}"#), Incoming::Ping);
        assert_eq!(event("next", &json!({"n": 1})), "event: next\ndata: {\"n\":1}\n\n");
    }
}
