//! Two history entries side by side: what changed in the request that was
//! sent and in the response that came back.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::model::{BodyType, FormDataKind, HistoryEntry, Kv, Millis, MockExample, RequestSnapshot};

/// Lines past this many are left out of a text diff.
const MAX_LINES: usize = 120;
/// Nesting past this depth is compared as a whole.
const MAX_DEPTH: usize = 10;

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub label: &'static str,
    pub left: String,
    pub right: String,
    pub changed: bool,
}

/// A key (header name, or a JSON path like `$.user.id`) whose value differs;
/// "—" stands for missing.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyDiff {
    pub key: String,
    pub left: String,
    pub right: String,
}

/// A line only one side has; the other side's number is None.
#[derive(Debug, Clone, PartialEq)]
pub struct LineDiff {
    pub left_line: Option<usize>,
    pub right_line: Option<usize>,
    pub left: String,
    pub right: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Body {
    Rows(Vec<Row>),
    Keys { entries: Vec<KeyDiff>, empty: String },
    Lines { entries: Vec<LineDiff>, empty: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub title: &'static str,
    pub note: Option<&'static str>,
    pub body: Body,
}

const NONE: &str = "—";

fn row(label: &'static str, left: impl Into<String>, right: impl Into<String>) -> Row {
    let (left, right) = (left.into(), right.into());
    Row { label, changed: left != right, left, right }
}

fn or_dash(s: &str) -> String {
    if s.trim().is_empty() { NONE.into() } else { s.trim().into() }
}

pub fn format_bytes(n: u64) -> String {
    match n {
        0..1024 => format!("{n} B"),
        1024..1_048_576 => format!("{:.1} KB", n as f64 / 1024.0),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0),
    }
}

fn status(e: &HistoryEntry) -> String {
    match (&e.error_message, e.status) {
        (Some(err), _) => format!("ERR · {err}"),
        (None, Some(s)) => s.to_string(),
        (None, None) => NONE.into(),
    }
}

fn enabled(kvs: &[Kv]) -> BTreeMap<String, String> {
    kvs.iter().filter(|kv| kv.enabled && !kv.key.is_empty()).map(|kv| (kv.key.clone(), kv.value.clone())).collect()
}

fn diff_maps(left: &BTreeMap<String, String>, right: &BTreeMap<String, String>) -> Vec<KeyDiff> {
    let mut keys: Vec<&String> = left.keys().chain(right.keys()).collect();
    keys.sort();
    keys.dedup();
    keys.into_iter()
        .filter(|k| left.get(*k) != right.get(*k))
        .map(|k| KeyDiff {
            key: k.clone(),
            left: left.get(k).cloned().unwrap_or_else(|| NONE.into()),
            right: right.get(k).cloned().unwrap_or_else(|| NONE.into()),
        })
        .collect()
}

/// The body a snapshot sent, as text, and whether it is JSON.
pub fn snapshot_body(s: &RequestSnapshot) -> (String, bool) {
    let d = &s.body_drafts;
    let lines = |rows: Vec<String>| rows.join("\n");
    match s.body_type {
        BodyType::None => (String::new(), false),
        BodyType::Json => (d.json.clone(), true),
        BodyType::Raw => (d.raw.clone(), false),
        BodyType::Xml => (d.xml.clone(), false),
        BodyType::UrlEncoded => (
            lines(d.url_encoded.iter().filter(|kv| kv.enabled).map(|kv| format!("{}={}", kv.key, kv.value)).collect()),
            false,
        ),
        BodyType::FormData => (
            lines(
                d.form_data
                    .iter()
                    .filter(|r| r.enabled)
                    .map(|r| match r.kind {
                        FormDataKind::Text => format!("{}: {}", r.key, r.value),
                        FormDataKind::File => {
                            let names: Vec<&str> = r.files.iter().map(|f| f.name.as_str()).collect();
                            format!("{}: [{}]", r.key, names.join(", "))
                        }
                    })
                    .collect(),
            ),
            false,
        ),
        BodyType::Binary => (d.binary.file.as_ref().map(|f| format!("[{}]", f.name)).unwrap_or_default(), false),
        BodyType::Graphql => {
            let mut text = d.graphql.query.trim().to_string();
            if !d.graphql.variables.trim().is_empty() {
                text.push_str("\n\n");
                text.push_str(d.graphql.variables.trim());
            }
            (text, false)
        }
    }
}

/// Compares the two in sections, the way the history page lays them out.
/// `when` writes an execution time.
pub fn sections(left: &HistoryEntry, right: &HistoryEntry, when: impl Fn(Millis) -> String) -> Vec<Section> {
    let name = |e: &HistoryEntry| if e.request_name.trim().is_empty() { e.url.clone() } else { e.request_name.clone() };
    let url = |e: &HistoryEntry| e.resolved_url.clone().unwrap_or_else(|| e.url.clone());
    let env = |e: &HistoryEntry| e.environment_name.clone().unwrap_or_else(|| NONE.into());
    let (ls, rs) = (&left.snapshot, &right.snapshot);
    let (l_body, l_json) = snapshot_body(ls);
    let (r_body, r_json) = snapshot_body(rs);
    let json_response = |e: &HistoryEntry| e.response_kind == "json" || e.response_content_type.contains("json");
    let stored = |e: &HistoryEntry| {
        if e.response_body.trim().is_empty() {
            NONE.to_string()
        } else if e.response_body_truncated {
            format!("Stored ({}) · truncated", format_bytes(e.response_body.len() as u64))
        } else {
            format!("Stored ({})", format_bytes(e.response_body.len() as u64))
        }
    };

    vec![
        Section {
            title: "Overview",
            note: None,
            body: Body::Rows(vec![
                row("Request", name(left), name(right)),
                row("Method", left.method.as_str(), right.method.as_str()),
                row("URL", url(left), url(right)),
                row("Environment", env(left), env(right)),
                row("Status", status(left), status(right)),
                row("Duration", format!("{:.0} ms", left.duration_ms), format!("{:.0} ms", right.duration_ms)),
                row("Size", format_bytes(left.size_bytes), format_bytes(right.size_bytes)),
                row("Executed", when(left.executed_at), when(right.executed_at)),
            ]),
        },
        Section {
            title: "Request snapshot",
            note: None,
            body: Body::Rows(vec![
                row("Body type", ls.body_type.label(), rs.body_type.label()),
                row("Auth type", ls.auth.kind.label(), rs.auth.kind.label()),
                row(
                    "Headers",
                    format!("{} enabled", enabled(&ls.headers).len()),
                    format!("{} enabled", enabled(&rs.headers).len()),
                ),
                row(
                    "Query params",
                    format!("{} enabled", enabled(&ls.query_params).len()),
                    format!("{} enabled", enabled(&rs.query_params).len()),
                ),
            ]),
        },
        Section {
            title: "Request headers",
            note: Some("Only enabled headers are compared."),
            body: Body::Keys {
                entries: diff_maps(&enabled(&ls.headers), &enabled(&rs.headers)),
                empty: "No request header differences.".into(),
            },
        },
        Section {
            title: "Request query params",
            note: Some("Only enabled params are compared."),
            body: Body::Keys {
                entries: diff_maps(&enabled(&ls.query_params), &enabled(&rs.query_params)),
                empty: "No query parameter differences.".into(),
            },
        },
        Section { title: "Request body", note: None, body: body(&l_body, &r_body, l_json && r_json) },
        Section {
            title: "Response metadata",
            note: None,
            body: Body::Rows(vec![
                row("OK", left.ok.to_string(), right.ok.to_string()),
                row(
                    "Error",
                    left.error_message.clone().unwrap_or_else(|| NONE.into()),
                    right.error_message.clone().unwrap_or_else(|| NONE.into()),
                ),
                row("Content type", or_dash(&left.response_content_type), or_dash(&right.response_content_type)),
                row("Stored body", stored(left), stored(right)),
            ]),
        },
        Section {
            title: "Response headers",
            note: None,
            body: Body::Keys {
                entries: diff_maps(&left.response_headers, &right.response_headers),
                empty: "No response header differences.".into(),
            },
        },
        Section {
            title: "Response body",
            note: (left.response_body_truncated || right.response_body_truncated)
                .then_some("Stored bodies may be cut short for large responses."),
            body: body(&left.response_body, &right.response_body, json_response(left) && json_response(right)),
        },
    ]
}

/// A response against one of the request's saved examples, example on the
/// left: to see what the API changed since the example was saved.
pub fn against_example(example: &MockExample, status: u16, content_type: &str, response_body: &str) -> Vec<Section> {
    // Only the media type: a charset added or dropped isn't a change.
    let media = |ct: &str| or_dash(&ct.split(';').next().unwrap_or("").trim().to_ascii_lowercase());
    vec![
        Section {
            title: "Status and type",
            note: None,
            body: Body::Rows(vec![
                row("Status", example.status.to_string(), status.to_string()),
                row("Content type", media(&example.content_type), media(content_type)),
            ]),
        },
        Section { title: "Body", note: None, body: body(&example.body, response_body, true) },
    ]
}

/// A variable two sets don't agree on; None where a set lacks it.
#[derive(Debug, Clone, PartialEq)]
pub struct VariableDiff {
    pub key: String,
    pub left: Option<Kv>,
    pub right: Option<Kv>,
}

/// Two environments' variables: the ones only one has or that differ in
/// value or in being on, left's order first, and how many agree. A key set
/// twice counts by its first enabled row.
pub fn variables(left: &[Kv], right: &[Kv]) -> (Vec<VariableDiff>, usize) {
    fn pick<'a>(set: &'a [Kv], key: &str) -> Option<&'a Kv> {
        set.iter().find(|kv| kv.key == key && kv.enabled).or_else(|| set.iter().find(|kv| kv.key == key))
    }
    let mut keys: Vec<&str> = Vec::new();
    for kv in left.iter().chain(right) {
        if !kv.key.trim().is_empty() && !keys.contains(&kv.key.as_str()) {
            keys.push(&kv.key);
        }
    }
    let (mut out, mut same) = (Vec::new(), 0);
    for key in keys {
        let (l, r) = (pick(left, key), pick(right, key));
        match (l, r) {
            (Some(a), Some(b)) if a.value == b.value && a.enabled == b.enabled => same += 1,
            _ => out.push(VariableDiff { key: key.to_owned(), left: l.cloned(), right: r.cloned() }),
        }
    }
    (out, same)
}

/// A body comparison: by JSON path when both sides parse, else by line.
fn body(left: &str, right: &str, prefer_json: bool) -> Body {
    let (left, right) = (left.trim(), right.trim());
    if left.is_empty() && right.is_empty() {
        return Body::Rows(vec![row("Body", NONE, NONE)]);
    }
    if prefer_json && let (Ok(l), Ok(r)) = (serde_json::from_str::<Value>(left), serde_json::from_str::<Value>(right)) {
        let mut entries = Vec::new();
        diff_json(&l, &r, "$".into(), 0, &mut entries);
        return Body::Keys { entries, empty: "No JSON differences.".into() };
    }
    let or_empty = |s: &str| if s.is_empty() { "(empty body)".to_string() } else { s.to_string() };
    Body::Lines { entries: diff_lines(&or_empty(left), &or_empty(right)), empty: "No differences.".into() }
}

fn summary(v: Option<&Value>) -> String {
    match v {
        None => NONE.into(),
        Some(Value::String(s)) if s.is_empty() => "(empty)".into(),
        Some(Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
    }
}

fn diff_json(l: &Value, r: &Value, path: String, depth: usize, out: &mut Vec<KeyDiff>) {
    if depth <= MAX_DEPTH {
        match (l, r) {
            (Value::Object(a), Value::Object(b)) => {
                let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
                keys.sort();
                keys.dedup();
                for k in keys {
                    let p = format!("{path}.{k}");
                    match (a.get(k), b.get(k)) {
                        (Some(x), Some(y)) => diff_json(x, y, p, depth + 1, out),
                        (x, y) => out.push(KeyDiff { key: p, left: summary(x), right: summary(y) }),
                    }
                }
                return;
            }
            (Value::Array(a), Value::Array(b)) => {
                for i in 0..a.len().max(b.len()) {
                    let p = format!("{path}[{i}]");
                    match (a.get(i), b.get(i)) {
                        (Some(x), Some(y)) => diff_json(x, y, p, depth + 1, out),
                        (x, y) => out.push(KeyDiff { key: p, left: summary(x), right: summary(y) }),
                    }
                }
                return;
            }
            _ => {}
        }
    }
    if l != r {
        // "5" against 5 would read the same, so other types show as JSON.
        let (left, right) = if std::mem::discriminant(l) == std::mem::discriminant(r) {
            (summary(Some(l)), summary(Some(r)))
        } else {
            (l.to_string(), r.to_string())
        };
        out.push(KeyDiff { key: path, left, right });
    }
}

/// The lines only one side has, by longest common subsequence.
pub fn diff_lines(left: &str, right: &str) -> Vec<LineDiff> {
    let a: Vec<&str> = left.lines().take(MAX_LINES).collect();
    let b: Vec<&str> = right.lines().take(MAX_LINES).collect();
    let mut lcs = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            lcs[i][j] = if a[i] == b[j] { lcs[i + 1][j + 1] + 1 } else { lcs[i + 1][j].max(lcs[i][j + 1]) };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            i += 1;
            j += 1;
        } else if j < b.len() && (i == a.len() || lcs[i][j + 1] >= lcs[i + 1][j]) {
            out.push(LineDiff { left_line: None, right_line: Some(j + 1), left: String::new(), right: b[j].into() });
            j += 1;
        } else {
            out.push(LineDiff { left_line: Some(i + 1), right_line: None, left: a[i].into(), right: String::new() });
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::BodyDrafts;

    fn kv(k: &str, v: &str, enabled: bool) -> Kv {
        Kv { key: k.into(), value: v.into(), enabled, ..Kv::default() }
    }

    fn section<'a>(s: &'a [Section], title: &str) -> &'a Body {
        &s.iter().find(|s| s.title == title).unwrap().body
    }

    #[test]
    fn variables_only_one_side_has_or_that_differ() {
        let left = [kv("host", "a", true), kv("token", "t", true), kv("same", "1", true), kv("off", "x", true)];
        let right = [kv("host", "b", true), kv("same", "1", true), kv("off", "x", false), kv("region", "eu", true)];
        let (diffs, same) = variables(&left, &right);
        let keys: Vec<&str> = diffs.iter().map(|d| d.key.as_str()).collect();
        assert_eq!((keys, same), (vec!["host", "token", "off", "region"], 1));
        assert!(diffs[1].right.is_none() && diffs[3].left.is_none());
    }

    #[test]
    fn a_response_against_an_example() {
        let example = MockExample {
            status: 200,
            content_type: "application/json".into(),
            body: r#"{"id":1,"name":"a","old":true}"#.into(),
            ..MockExample::default()
        };
        let s = against_example(&example, 200, "application/json; charset=utf-8", r#"{"id":1,"name":"b","new":2}"#);
        let Body::Rows(rows) = section(&s, "Status and type") else { panic!() };
        assert!(rows.iter().all(|r| !r.changed));
        let Body::Keys { entries, .. } = section(&s, "Body") else { panic!() };
        let keys: Vec<&str> = entries.iter().map(|e| e.key.as_str()).collect();
        assert_eq!(keys, ["$.name", "$.new", "$.old"]);
        assert_eq!((entries[2].left.as_str(), entries[2].right.as_str()), ("true", "—"));
        let s = against_example(&example, 200, "application/json", r#"{"id":"1","name":"a","old":true}"#);
        let Body::Keys { entries, .. } = section(&s, "Body") else { panic!() };
        assert_eq!((entries[0].left.as_str(), entries[0].right.as_str()), ("1", "\"1\""));
    }

    #[test]
    fn json_bodies_differ_by_path() {
        let l = r#"{"id":1,"tags":["a","b"],"user":{"name":"Ana","age":3}}"#;
        let r = r#"{"id":1,"tags":["a"],"user":{"name":"Bo"},"new":null}"#;
        let Body::Keys { entries, .. } = body(l, r, true) else { panic!() };
        let got: Vec<(&str, &str, &str)> =
            entries.iter().map(|e| (e.key.as_str(), e.left.as_str(), e.right.as_str())).collect();
        assert_eq!(
            got,
            [("$.new", "—", "null"), ("$.tags[1]", "b", "—"), ("$.user.age", "3", "—"), ("$.user.name", "Ana", "Bo"),]
        );
        assert!(matches!(body(l, l, true), Body::Keys { entries, .. } if entries.is_empty()));
    }

    #[test]
    fn text_bodies_differ_by_line() {
        let d = diff_lines("a\nb\nc", "a\nx\nc\nd");
        assert_eq!(
            d,
            [
                LineDiff { left_line: None, right_line: Some(2), left: "".into(), right: "x".into() },
                LineDiff { left_line: Some(2), right_line: None, left: "b".into(), right: "".into() },
                LineDiff { left_line: None, right_line: Some(4), left: "".into(), right: "d".into() },
            ]
        );
        // Not JSON on both sides: by line, even if asked for JSON.
        assert!(matches!(body("{}", "nope", true), Body::Lines { .. }));
        assert!(matches!(body(" ", "", false), Body::Rows(_)));
    }

    #[test]
    fn only_enabled_headers_count() {
        let mut left = HistoryEntry { status: Some(200), ok: true, ..HistoryEntry::default() };
        left.snapshot.headers = vec![kv("A", "1", true), kv("B", "2", true), kv("Off", "x", false)];
        let mut right = HistoryEntry { status: Some(500), error_message: None, ..HistoryEntry::default() };
        right.snapshot.headers = vec![kv("A", "1", true), kv("B", "3", true), kv("C", "4", true)];
        right.snapshot.body_type = BodyType::Json;
        right.snapshot.body_drafts = BodyDrafts { json: "{\"a\":1}".into(), ..BodyDrafts::default() };
        let s = sections(&left, &right, |_| "t".into());
        let Body::Keys { entries, .. } = section(&s, "Request headers") else { panic!() };
        let keys: Vec<&str> = entries.iter().map(|e| e.key.as_str()).collect();
        assert_eq!(keys, ["B", "C"]);
        let Body::Rows(rows) = section(&s, "Overview") else { panic!() };
        let status = rows.iter().find(|r| r.label == "Status").unwrap();
        assert_eq!((status.left.as_str(), status.right.as_str(), status.changed), ("200", "500", true));
        assert!(!rows.iter().find(|r| r.label == "Executed").unwrap().changed);
        // One side has no body: compared by line, the other shown as empty.
        let Body::Lines { entries, .. } = section(&s, "Request body") else { panic!() };
        assert_eq!(entries.len(), 2);
    }
}
