//! Calls caught by the recording proxy, turned into a collection: each
//! origin a folder, each call a request named by its method and path, with
//! the response it got as a mock example. The same call caught twice is
//! kept once, the last time.

use serde_json::{Value, json};

use crate::export::Export;

/// One call that went through the proxy.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Exchange {
    pub at: i64,
    pub method: String,
    /// Absolute: `http://host:port/path?query`.
    pub url: String,
    pub request_headers: Vec<(String, String)>,
    pub request_body: Option<String>,
    /// 0 when the server couldn't be reached.
    pub status: u16,
    pub response_headers: Vec<(String, String)>,
    /// The body when it's text, unencoded.
    pub response_body: Option<String>,
    pub duration_ms: u64,
}

/// Headers about the hop rather than the call, which a request sent again
/// sets for itself.
const HOP: &[&str] = &[
    "host",
    "connection",
    "keep-alive",
    "proxy-connection",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "content-length",
    "accept-encoding",
];

pub fn is_hop_header(name: &str) -> bool {
    HOP.iter().any(|h| h.eq_ignore_ascii_case(name))
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

/// The calls as a HAR 1.2 log, the shape [`crate::har`] reads.
pub fn har(exchanges: &[Exchange]) -> Value {
    let pairs = |list: &[(String, String)]| -> Vec<Value> {
        list.iter().filter(|(k, _)| !is_hop_header(k)).map(|(k, v)| json!({"name": k, "value": v})).collect()
    };
    let mut kept: Vec<&Exchange> = Vec::new();
    for e in exchanges {
        kept.retain(|k| !(k.method.eq_ignore_ascii_case(&e.method) && k.url == e.url));
        kept.push(e);
    }
    let entries: Vec<Value> = kept
        .iter()
        .map(|e| {
            let mut request = json!({
                "method": e.method, "url": e.url, "headers": pairs(&e.request_headers),
            });
            if let Some(body) = e.request_body.as_ref().filter(|b| !b.is_empty()) {
                let mime = header(&e.request_headers, "content-type").unwrap_or("text/plain");
                let mut post = json!({"mimeType": mime, "text": body});
                if mime.starts_with("application/x-www-form-urlencoded") {
                    let params: Vec<Value> = url::form_urlencoded::parse(body.as_bytes())
                        .map(|(k, v)| json!({"name": k, "value": v}))
                        .collect();
                    post["params"] = Value::Array(params);
                }
                request["postData"] = post;
            }
            let mut entry = json!({"request": request});
            if let (true, Some(body)) = (e.status > 0, &e.response_body) {
                let mime = header(&e.response_headers, "content-type").unwrap_or("");
                entry["response"] = json!({"status": e.status, "content": {"mimeType": mime, "text": body}});
            }
            entry
        })
        .collect();
    json!({"log": {"version": "1.2", "creator": {"name": "Reqlo"}, "entries": entries}})
}

/// The calls as a collection called `name`.
pub fn collection(name: &str, exchanges: &[Exchange]) -> (Export, Vec<String>) {
    let (mut export, mut warnings) = crate::har::parse(&har(exchanges));
    if let Export::Collection(c) = &mut export {
        c.collection.name = name.to_owned();
    }
    // HAR's note about browser captures: the one saving says it instead.
    warnings.retain(|w| !w.starts_with("HAR files"));
    (export, warnings)
}

/// One call as a request outside any folder, its response a mock example:
/// how a mock server keeps what it fetched from the real API.
pub fn request(exchange: &Exchange) -> Option<crate::model::ApiRequest> {
    let (export, _) = collection("", std::slice::from_ref(exchange));
    let Export::Collection(c) = export else { return None };
    let mut request = c.requests.into_iter().next()?;
    request.folder_id = None;
    Some(request)
}

/// `body` as text, when it is: decoded from chunks first, and `None` for
/// a compressed or binary one.
pub fn body_text(headers: &[(String, String)], body: &[u8]) -> Option<String> {
    if header(headers, "content-encoding").is_some_and(|v| !v.eq_ignore_ascii_case("identity")) {
        return None;
    }
    let chunked = header(headers, "transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    let bytes = if chunked { dechunk(body)? } else { body.to_vec() };
    String::from_utf8(bytes).ok()
}

/// A chunked body put back together.
pub fn dechunk(mut body: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let line_end = body.windows(2).position(|w| w == b"\r\n")?;
        let size_text = std::str::from_utf8(&body[..line_end]).ok()?;
        let size = usize::from_str_radix(size_text.split(';').next()?.trim(), 16).ok()?;
        body = &body[line_end + 2..];
        if size == 0 {
            return Some(out);
        }
        out.extend_from_slice(body.get(..size)?);
        body = body.get(size + 2..)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{BodyType, HttpMethod};

    fn call(method: &str, url: &str, status: u16, body: &str) -> Exchange {
        Exchange {
            method: method.into(),
            url: url.into(),
            request_headers: vec![
                ("Host".into(), "api.shop".into()),
                ("Authorization".into(), "Bearer t".into()),
                ("Proxy-Connection".into(), "keep-alive".into()),
            ],
            status,
            response_headers: vec![("Content-Type".into(), "application/json".into())],
            response_body: Some(body.into()),
            ..Exchange::default()
        }
    }

    #[test]
    fn calls_become_a_collection() {
        let mut post = call("POST", "http://api.shop/users", 201, r#"{"id":8}"#);
        post.request_headers.push(("Content-Type".into(), "application/json".into()));
        post.request_body = Some(r#"{"name":"a"}"#.into());
        let calls = [
            call("GET", "http://api.shop/users/7?full=1", 200, r#"{"old":1}"#),
            post,
            call("GET", "http://localhost:3000/health", 0, ""),
            call("GET", "http://api.shop/users/7?full=1", 200, r#"{"id":7}"#),
        ];
        let (Export::Collection(c), warnings) = collection("Recorded", &calls) else { panic!() };
        assert_eq!(c.collection.name, "Recorded");
        let folders: Vec<_> = c.folders.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(folders, ["http://api.shop", "http://localhost:3000"]);
        let names: Vec<_> = c.requests.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["POST /users", "GET /health", "GET /users/7"], "the repeat kept once, last");
        let get = &c.requests[2];
        assert_eq!(get.query_params[0].key, "full");
        let headers: Vec<_> = get.headers.iter().map(|h| h.key.as_str()).collect();
        assert_eq!(headers, ["Authorization"], "hop headers left out");
        assert_eq!(get.mock.examples[0].body, r#"{"id":7}"#);
        assert_eq!(c.requests[0].method, HttpMethod::Post);
        assert_eq!(c.requests[0].body_type, BodyType::Json);
        assert!(c.requests[1].mock.examples.is_empty(), "no answer, no example");
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn bodies_are_read_as_text() {
        let chunked = vec![("Transfer-Encoding".into(), "chunked".into())];
        assert_eq!(body_text(&chunked, b"4\r\nWiki\r\n5;x=1\r\npedia\r\n0\r\n\r\n").as_deref(), Some("Wikipedia"));
        assert_eq!(body_text(&[("Content-Encoding".into(), "gzip".into())], b"x"), None);
        assert_eq!(body_text(&[], &[0xff, 0xfe]), None);
        assert_eq!(body_text(&[], b"plain").as_deref(), Some("plain"));
    }

    #[test]
    fn one_call_becomes_a_mocked_request() {
        let call = Exchange {
            method: "GET".into(),
            url: "https://api.test/users/1?x=2".into(),
            status: 200,
            response_headers: vec![("Content-Type".into(), "application/json".into())],
            response_body: Some(r#"{"id":1}"#.into()),
            ..Exchange::default()
        };
        let r = request(&call).unwrap();
        assert_eq!((r.folder_id.as_deref(), r.name.as_str()), (None, "GET /users/1"));
        assert_eq!(crate::mock_server::path_of(&r.url), "/users/1");
        assert_eq!(r.mock.examples[0].body, r#"{"id":1}"#);
        assert!(crate::mock_server::has_mock(&r));
    }
}
