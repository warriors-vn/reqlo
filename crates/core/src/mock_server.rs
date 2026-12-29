//! What a local mock server answers: each request of a collection that has
//! a mock becomes a route, matched by method and path. A path's variables
//! (`{{id}}`, `:id`) match any one segment, and the value it matched fills
//! `{{id}}` in the mock's body.

use crate::model::{ApiRequest, MockConfig, Protocol};

#[derive(Debug, Clone, PartialEq)]
enum Segment {
    Literal(String),
    /// A variable: matches one segment, named for the body to use.
    Any(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Route {
    pub request_id: String,
    pub name: String,
    pub method: String,
    /// The path as written, for listing (`/users/{{id}}`).
    pub path: String,
    segments: Vec<Segment>,
    pub mock: MockConfig,
}

/// What to send back.
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub status: u16,
    pub content_type: String,
    pub body: String,
    pub delay_ms: u64,
    /// The route that answered, by request name; `None` for a miss.
    pub route: Option<String>,
}

/// Whether a request has a mock worth serving: one switched on, or saved
/// examples to pick from.
pub fn has_mock(r: &ApiRequest) -> bool {
    r.mock.enabled || !r.mock.examples.is_empty()
}

/// The routes of `requests` that have a mock, in their order.
pub fn routes<'a>(requests: impl IntoIterator<Item = &'a ApiRequest>) -> Vec<Route> {
    requests
        .into_iter()
        .filter(|r| has_mock(r) && r.protocol == Protocol::Http)
        .map(|r| {
            let path = path_of(&r.url);
            Route {
                request_id: r.id.clone(),
                name: r.name.clone(),
                method: r.method.as_str().to_owned(),
                segments: segments(&path),
                path,
                mock: r.mock.clone(),
            }
        })
        .collect()
}

/// The path part of a request's URL: no scheme and host, no leading
/// `{{baseUrl}}`, no query.
pub fn path_of(url: &str) -> String {
    let mut rest = url.trim();
    if let Some(i) = rest.find("://") {
        rest = &rest[i + 3..];
        rest = rest.find('/').map_or("", |slash| &rest[slash..]);
    } else if rest.starts_with("{{")
        && let Some(end) = rest.find("}}")
    {
        rest = &rest[end + 2..];
    } else if !rest.starts_with('/') {
        // `localhost:3000/users`, `api.example.com/users`.
        rest = rest.find('/').map_or("", |slash| &rest[slash..]);
    }
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let trimmed = rest.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".into()
    } else if trimmed.starts_with('/') {
        trimmed.into()
    } else {
        format!("/{trimmed}")
    }
}

fn segments(path: &str) -> Vec<Segment> {
    path.split('/')
        .filter(|s| !s.is_empty())
        .map(|s| {
            if let Some(name) = s.strip_prefix("{{").and_then(|n| n.strip_suffix("}}")) {
                Segment::Any(name.trim().to_owned())
            } else if let Some(name) = s.strip_prefix(':') {
                Segment::Any(name.to_owned())
            } else {
                Segment::Literal(s.to_owned())
            }
        })
        .collect()
}

/// The variables a route captured from `path`, or `None` when it doesn't
/// match.
fn capture(route: &Route, path: &[&str]) -> Option<Vec<(String, String)>> {
    if route.segments.len() != path.len() {
        return None;
    }
    let mut vars = Vec::new();
    for (seg, part) in route.segments.iter().zip(path) {
        match seg {
            Segment::Literal(l) if l == part => {}
            Segment::Literal(_) => return None,
            Segment::Any(name) => vars.push((name.clone(), percent_decode(part))),
        }
    }
    Some(vars)
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(b) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("zz"), 16)
        {
            out.push(b);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Answers `method` and `target` (path and query). `example` names a saved
/// example to answer with instead of the mock (the `X-Reqlo-Example`
/// header). Of several matching routes, the one with the most literal
/// segments wins, then the first.
pub fn answer(routes: &[Route], method: &str, target: &str, example: Option<&str>) -> Reply {
    let path = target.split(['?', '#']).next().unwrap_or("");
    let parts: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let method = method.to_ascii_uppercase();
    let candidates: Vec<(&Route, Vec<(String, String)>)> =
        routes.iter().filter_map(|r| capture(r, &parts).map(|vars| (r, vars))).collect();
    let same_method = |r: &Route| r.method == method || (method == "HEAD" && r.method == "GET");
    let best = candidates.iter().filter(|(r, _)| same_method(r)).max_by_key(|(r, _)| {
        // max_by_key keeps the last of equals; rank earlier routes higher.
        let literal = r.segments.iter().filter(|s| matches!(s, Segment::Literal(_))).count();
        let index = routes.iter().position(|x| std::ptr::eq(x, *r)).unwrap_or(0);
        (literal, usize::MAX - index)
    });
    let Some((route, vars)) = best else {
        if !candidates.is_empty() {
            let mut allowed: Vec<&str> = candidates.iter().map(|(r, _)| r.method.as_str()).collect();
            allowed.dedup();
            return miss(405, format!("No mock for {method} {path}. This path answers {}.", allowed.join(", ")));
        }
        return miss(404, format!("No mock for {method} {path}."));
    };
    let mock = &route.mock;
    let chosen = example.and_then(|name| {
        mock.examples.iter().find(|e| e.name.eq_ignore_ascii_case(name.trim()) || e.id == name.trim())
    });
    let (status, content_type, body) = match chosen {
        Some(e) => (e.status, e.content_type.clone(), e.body.clone()),
        None if !mock.enabled && !mock.examples.is_empty() => {
            // Examples only: the first one stands in for the mock.
            let e = &mock.examples[0];
            (e.status, e.content_type.clone(), e.body.clone())
        }
        None => (mock.status, mock.content_type.clone(), mock.body.clone()),
    };
    let mut body = body;
    for (name, value) in vars {
        body = body.replace(&format!("{{{{{name}}}}}"), value);
    }
    Reply {
        status,
        content_type,
        body: if method == "HEAD" { String::new() } else { body },
        delay_ms: mock.delay_ms,
        route: Some(route.name.clone()),
    }
}

fn miss(status: u16, message: String) -> Reply {
    let body = format!("{{\"error\": {}}}", serde_json::Value::String(message));
    Reply { status, content_type: "application/json".into(), body, delay_ms: 0, route: None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{HttpMethod, MockExample};

    fn request(name: &str, method: HttpMethod, url: &str, body: &str) -> ApiRequest {
        ApiRequest {
            name: name.into(),
            method,
            url: url.into(),
            mock: MockConfig { enabled: true, body: body.into(), ..MockConfig::default() },
            ..ApiRequest::default()
        }
    }

    #[test]
    fn finds_the_path() {
        assert_eq!(path_of("{{base}}/users/{{id}}?x=1"), "/users/{{id}}");
        assert_eq!(path_of("https://api.example.com/v1/users/"), "/v1/users");
        assert_eq!(path_of("localhost:3000/a"), "/a");
        assert_eq!(path_of("https://api.example.com"), "/");
        assert_eq!(path_of("/:id"), "/:id");
    }

    #[test]
    fn answers_by_method_and_path() {
        let mut ex = request("Examples", HttpMethod::Get, "{{base}}/orders", "");
        ex.mock.enabled = false;
        ex.mock.examples = vec![
            MockExample { name: "Some".into(), status: 200, body: "[1]".into(), ..MockExample::default() },
            MockExample { name: "Empty".into(), status: 200, body: "[]".into(), ..MockExample::default() },
        ];
        let mut off = request("No mock", HttpMethod::Get, "/off", "x");
        off.mock.enabled = false;
        let requests = [
            request("One user", HttpMethod::Get, "{{base}}/users/{{id}}", r#"{"id": "{{id}}"}"#),
            request("Me", HttpMethod::Get, "https://x.test/users/me", r#"{"me": true}"#),
            request("Create", HttpMethod::Post, "{{base}}/users", "{}"),
            ex,
            off,
        ];
        let routes = routes(&requests);
        assert_eq!(routes.len(), 4);
        let a = answer(&routes, "GET", "/users/a%20b?x=1", None);
        assert_eq!((a.status, a.body.as_str()), (200, r#"{"id": "a b"}"#));
        assert_eq!(a.route.as_deref(), Some("One user"));
        // The literal route beats the variable one.
        assert_eq!(answer(&routes, "get", "/users/me", None).route.as_deref(), Some("Me"));
        assert_eq!(answer(&routes, "DELETE", "/users", None).status, 405);
        assert!(answer(&routes, "DELETE", "/users", None).body.contains("POST"));
        assert_eq!(answer(&routes, "GET", "/nope", None).status, 404);
        assert_eq!(answer(&routes, "GET", "/off", None).status, 404);
        assert_eq!(answer(&routes, "GET", "/orders", None).body, "[1]");
        assert_eq!(answer(&routes, "GET", "/orders/", Some("empty")).body, "[]");
        assert_eq!(answer(&routes, "HEAD", "/users/me", None).body, "");
    }
}
