//! The collection runner's rules: which requests a run sends, in what
//! order, and what counts as a request passing.

use crate::check;
use crate::model::{ApiRequest, AssertionRule, Folder, Protocol};
use crate::script::TestResult;

/// The longest pause allowed between two requests.
pub const MAX_DELAY_MS: u64 = 60_000;

/// The requests under a collection, or under one of its folders, in the
/// order the sidebar shows them: each folder's contents before the
/// requests beside it. `requests` and `folders` come sorted by position.
/// WebSocket requests are left out and counted: a run is a series of
/// request/response exchanges, which a connection isn't.
pub fn requests_in_order<'a>(
    collection: &str,
    folder: Option<&str>,
    requests: &'a [ApiRequest],
    folders: &[Folder],
) -> (Vec<&'a ApiRequest>, usize) {
    let mut out = Vec::new();
    walk(collection, folder, requests, folders, &mut out);
    let before = out.len();
    out.retain(|r| r.protocol != Protocol::Websocket);
    let skipped = before - out.len();
    (out, skipped)
}

fn walk<'a>(
    collection: &str,
    parent: Option<&str>,
    requests: &'a [ApiRequest],
    folders: &[Folder],
    out: &mut Vec<&'a ApiRequest>,
) {
    for f in folders.iter().filter(|f| f.collection_id == collection && f.parent_folder_id.as_deref() == parent) {
        walk(collection, Some(&f.id), requests, folders, out);
    }
    out.extend(
        requests.iter().filter(|r| r.collection_id.as_deref() == Some(collection) && r.folder_id.as_deref() == parent),
    );
}

/// The delay a user typed, read leniently: blank or nonsense is no delay.
pub fn parse_delay(text: &str) -> u64 {
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n > 0.0)
        .map_or(0, |n| (n.round() as u64).min(MAX_DELAY_MS))
}

/// The most iterations a data file may hold.
pub const MAX_ITERATIONS: usize = 10_000;

/// One iteration's values: a data file's row, as variables.
pub type Iteration = Vec<(String, String)>;

/// A data file's rows, each an iteration of the run whose values fill in
/// `{{variables}}`. JSON is an array of objects; anything else is read as
/// CSV with a header row naming the variables.
pub fn parse_data(file_name: &str, text: &str) -> std::result::Result<Vec<Iteration>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let json = file_name.to_ascii_lowercase().ends_with(".json") || text.trim_start().starts_with('[');
    let rows = if json { json_rows(text)? } else { csv_rows(text)? };
    if rows.is_empty() {
        return Err("The data file has no rows.".into());
    }
    if rows.len() > MAX_ITERATIONS {
        return Err(format!("The data file has {} rows; a run takes at most {MAX_ITERATIONS}.", rows.len()));
    }
    Ok(rows)
}

fn json_rows(text: &str) -> std::result::Result<Vec<Iteration>, String> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("The data file isn't valid JSON: {e}"))?;
    let serde_json::Value::Array(items) = value else {
        return Err("A JSON data file holds an array of objects, one per iteration.".into());
    };
    items
        .into_iter()
        .enumerate()
        .map(|(ix, item)| match item {
            serde_json::Value::Object(map) => Ok(map
                .into_iter()
                .map(|(k, v)| {
                    let v = match v {
                        serde_json::Value::String(s) => s,
                        serde_json::Value::Null => String::new(),
                        other => other.to_string(),
                    };
                    (k, v)
                })
                .collect()),
            _ => Err(format!("Item {} of the data file isn't an object.", ix + 1)),
        })
        .collect()
}

fn csv_rows(text: &str) -> std::result::Result<Vec<Iteration>, String> {
    let mut records = csv_records(text)?.into_iter();
    let Some(header) = records.next() else { return Ok(Vec::new()) };
    let header: Vec<String> = header.into_iter().map(|h| h.trim().to_string()).collect();
    if header.iter().all(String::is_empty) {
        return Err("The CSV file's first row names no variables.".into());
    }
    Ok(records
        .filter(|r| !(r.len() == 1 && r[0].is_empty()))
        .map(|record| {
            header
                .iter()
                .zip(record.into_iter().chain(std::iter::repeat(String::new())))
                .filter(|(k, _)| !k.is_empty())
                .map(|(k, v)| (k.clone(), v))
                .collect()
        })
        .collect())
}

/// RFC 4180 records: commas between fields, quotes around a field that
/// holds commas, quotes or line breaks, and a doubled quote for a quote.
fn csv_records(text: &str) -> std::result::Result<Vec<Vec<String>>, String> {
    let mut records = Vec::new();
    let mut record = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                _ => field.push(c),
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => quoted = true,
            ',' => record.push(std::mem::take(&mut field)),
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' | '\r' => {
                record.push(std::mem::take(&mut field));
                records.push(std::mem::take(&mut record));
            }
            _ => field.push(c),
        }
    }
    if quoted {
        return Err("The CSV file ends inside a quoted field.".into());
    }
    if !field.is_empty() || !record.is_empty() {
        record.push(field);
        records.push(record);
    }
    Ok(records)
}

/// What one request in a run came to.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Result {
    /// Why nothing (useful) came back: a send that failed, a pre-request
    /// script that threw, a token that couldn't be renewed.
    pub error: Option<String>,
    pub status: Option<u16>,
    pub status_text: String,
    pub ok: bool,
    pub duration_ms: u64,
    pub assertions: Vec<check::Outcome>,
    pub tests: Vec<TestResult>,
    /// The post-response script threw, so its tests are unanswered.
    pub script_error: Option<String>,
    /// Worth knowing, but not a failure.
    pub note: Option<String>,
}

impl Result {
    pub fn failed(error: impl Into<String>) -> Self {
        Self { error: Some(error.into()), ..Self::default() }
    }

    /// Checks held, out of checks run: rules and script tests together.
    pub fn checks(&self) -> (usize, usize) {
        let passed =
            self.assertions.iter().filter(|o| o.passed).count() + self.tests.iter().filter(|t| t.passed).count();
        (passed, self.assertions.len() + self.tests.len())
    }

    /// Passed: a response came back, no script failed, and every check
    /// held. A 4xx or 5xx passes when the request has its own status rule,
    /// since then the status is what's under test.
    pub fn passed(&self, rules: &[AssertionRule]) -> bool {
        self.error.is_none()
            && self.script_error.is_none()
            && (self.ok || check::has_status_assertion(rules))
            && self.assertions.iter().all(|o| o.passed)
            && self.tests.iter().all(|t| t.passed)
    }

    /// The first thing that went wrong, for the row's second line.
    pub fn problem(&self) -> Option<String> {
        if let Some(e) = &self.error {
            return Some(e.clone());
        }
        if let Some(e) = &self.script_error {
            return Some(format!("The post-response script failed: {e}"));
        }
        if let Some(o) = self.assertions.iter().find(|o| !o.passed) {
            return Some(o.message.clone());
        }
        if let Some(t) = self.tests.iter().find(|t| !t.passed) {
            return Some(if t.message.is_empty() { t.name.clone() } else { format!("{}: {}", t.name, t.message) });
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AssertionKind, AssertionOperator};

    fn request(id: &str, folder: Option<&str>) -> ApiRequest {
        ApiRequest {
            id: id.into(),
            collection_id: Some("c".into()),
            folder_id: folder.map(Into::into),
            ..ApiRequest::default()
        }
    }

    fn folder(id: &str, parent: Option<&str>) -> Folder {
        Folder {
            id: id.into(),
            collection_id: "c".into(),
            parent_folder_id: parent.map(Into::into),
            ..Folder::default()
        }
    }

    #[test]
    fn folders_come_before_the_requests_beside_them() {
        let mut ws = request("ws", None);
        ws.protocol = Protocol::Websocket;
        let requests = vec![
            request("top", None),
            request("inner", Some("b")),
            request("a1", Some("a")),
            ws,
            ApiRequest { id: "draft".into(), ..ApiRequest::default() },
        ];
        let folders = vec![folder("a", None), folder("b", Some("a"))];
        let (all, skipped) = requests_in_order("c", None, &requests, &folders);
        assert_eq!(all.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["inner", "a1", "top"]);
        assert_eq!(skipped, 1);
        let (sub, _) = requests_in_order("c", Some("b"), &requests, &folders);
        assert_eq!(sub.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["inner"]);
    }

    fn pairs(row: &Iteration) -> Vec<(&str, &str)> {
        row.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
    }

    #[test]
    fn csv_rows_become_iterations() {
        let text = "\u{feff}user, note\r\nann,\"hi, \"\"there\"\"\"\r\nbob\r\n\n\"multi\nline\",x\n";
        let rows = parse_data("users.csv", text).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(pairs(&rows[0]), [("user", "ann"), ("note", "hi, \"there\"")]);
        assert_eq!(pairs(&rows[1]), [("user", "bob"), ("note", "")]);
        assert_eq!(pairs(&rows[2]), [("user", "multi\nline"), ("note", "x")]);
    }

    #[test]
    fn json_rows_become_iterations() {
        let rows = parse_data("d.json", r#"[{"id": 7, "name": "ann", "on": true, "gone": null}, {"id": 8}]"#).unwrap();
        assert_eq!(pairs(&rows[0]), [("id", "7"), ("name", "ann"), ("on", "true"), ("gone", "")]);
        assert_eq!(pairs(&rows[1]), [("id", "8")]);
    }

    #[test]
    fn bad_data_files_say_why() {
        assert!(parse_data("d.json", "{}").unwrap_err().contains("array of objects"));
        assert!(parse_data("d.json", "[1]").unwrap_err().contains("Item 1"));
        assert!(parse_data("d.csv", "a,b\n").unwrap_err().contains("no rows"));
        assert!(parse_data("d.csv", "a\n\"open").unwrap_err().contains("quoted"));
        assert!(parse_data("d.csv", "").unwrap_err().contains("no rows"));
    }

    #[test]
    fn delays_are_read_leniently() {
        assert_eq!(parse_delay(""), 0);
        assert_eq!(parse_delay("abc"), 0);
        assert_eq!(parse_delay("-5"), 0);
        assert_eq!(parse_delay(" 250 "), 250);
        assert_eq!(parse_delay("999999"), MAX_DELAY_MS);
    }

    #[test]
    fn a_status_rule_lets_an_error_status_pass() {
        let not_found = Result { status: Some(404), ok: false, ..Result::default() };
        assert!(!not_found.passed(&[]));
        let rule = AssertionRule {
            enabled: true,
            kind: AssertionKind::Status,
            operator: AssertionOperator::Equals,
            expected: "404".into(),
            ..AssertionRule::default()
        };
        assert!(not_found.passed(&[rule]));

        let failing = Result {
            ok: true,
            tests: vec![TestResult { name: "has id".into(), passed: false, message: "missing".into() }],
            ..Result::default()
        };
        assert!(!failing.passed(&[]));
        assert_eq!(failing.checks(), (0, 1));
        assert_eq!(failing.problem().as_deref(), Some("has id: missing"));
    }
}
