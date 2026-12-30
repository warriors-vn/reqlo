//! The collection runner's rules: which requests a run sends, in what
//! order, and what counts as a request passing.

use serde::{Deserialize, Serialize};

use crate::check;
use crate::model::{ApiRequest, AssertionRule, Folder, Millis, Protocol};
use crate::script::TestResult;

/// A finished run, kept so it can be looked at again.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Record {
    pub id: String,
    pub workspace_id: String,
    /// "Collection" or "Folder".
    pub kind: String,
    /// The collection's or folder's id, to run it again.
    pub target_id: String,
    pub label: String,
    pub finished_at: Millis,
    /// 0 for a single plain pass.
    pub iterations: usize,
    pub skipped: usize,
    /// Why it ended before its last request.
    pub stopped: Option<String>,
    pub rows: Vec<RecordRow>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RecordRow {
    pub request_id: String,
    pub name: String,
    /// The badge: a method, or WS.
    pub method: String,
    pub iteration: Option<usize>,
    /// None when the run never got to it.
    pub result: Option<Result>,
    pub passed: bool,
}

impl Record {
    /// Passed, failed.
    pub fn counts(&self) -> (usize, usize) {
        let done = self.rows.iter().filter(|r| r.result.is_some());
        let passed = done.clone().filter(|r| r.passed).count();
        (passed, done.count() - passed)
    }
}

/// How a request did against the same request, in the same iteration, of
/// an earlier run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// Passed then, fails now.
    Broke,
    /// Failed then, passes now.
    Fixed,
}

/// For each of `after`'s rows, whether it changed from `before`: only rows
/// both runs finished count, matched by request and iteration.
pub fn compare(before: &Record, after: &Record) -> Vec<Option<Change>> {
    let then: std::collections::HashMap<(&str, Option<usize>), bool> = before
        .rows
        .iter()
        .filter(|r| r.result.is_some())
        .map(|r| ((r.request_id.as_str(), r.iteration), r.passed))
        .collect();
    after
        .rows
        .iter()
        .map(|r| {
            r.result.as_ref()?;
            match (then.get(&(r.request_id.as_str(), r.iteration))?, r.passed) {
                (true, false) => Some(Change::Broke),
                (false, true) => Some(Change::Fixed),
                _ => None,
            }
        })
        .collect()
}

/// How many finished runs each workspace keeps.
pub const RECORD_LIMIT: usize = 20;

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
    out.retain(|r| r.protocol == Protocol::Http);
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

/// The most iterations a data file may hold, or a run may repeat.
pub const MAX_ITERATIONS: usize = 10_000;

/// How many times to run, as typed: at least once, at most [`MAX_ITERATIONS`].
pub fn parse_iterations(text: &str) -> usize {
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n >= 1.0)
        .map_or(1, |n| (n.round() as usize).min(MAX_ITERATIONS))
}

/// The most times a request is sent again after a flaky failure.
pub const MAX_RETRIES: u32 = 5;

pub fn parse_retries(text: &str) -> u32 {
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n >= 1.0)
        .map_or(0, |n| (n.round() as u32).min(MAX_RETRIES))
}

/// Whether sending again could help: no response at all, a server error,
/// or "too many requests". A wrong answer or a failed check comes back the
/// same, so those aren't retried.
pub fn worth_retrying(r: &Result) -> bool {
    match r.status {
        None => r.error.is_some(),
        Some(s) => s == 429 || (500..=599).contains(&s),
    }
}

/// How long to wait before retry `n` (1 for the first): 500 ms, doubling,
/// at most 8 s.
pub fn retry_wait_ms(n: u32) -> u64 {
    (500u64 << n.saturating_sub(1).min(4)).min(8_000)
}

/// Marks a result that took `attempts` sends.
pub fn record_attempts(r: &mut Result, attempts: u32) {
    if attempts > 1 {
        r.attempts = attempts;
        if r.note.is_none() {
            r.note = Some(format!("Took {attempts} tries."));
        }
    }
}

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
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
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
    /// Sends it took, when a retry was needed; 0 for one.
    pub attempts: u32,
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

/// One row of a run, for a report: what was sent and, when it got that
/// far, what came of it and whether it passed.
pub struct Entry<'a> {
    pub name: &'a str,
    pub method: &'a str,
    pub iteration: Option<usize>,
    pub outcome: Option<(&'a Result, bool)>,
}

impl Entry<'_> {
    fn title(&self) -> String {
        let name = if self.name.trim().is_empty() { "Untitled request" } else { self.name };
        match self.iteration {
            Some(n) => format!("#{n} {} {name}", self.method),
            None => format!("{} {name}", self.method),
        }
    }
}

/// Why a row failed: its first problem, or else the status that wasn't a success.
/// What went wrong, in a line.
pub fn failure(r: &Result) -> String {
    r.problem()
        .or_else(|| r.status.map(|s| format!("Status {s} {}", r.status_text).trim().to_string()))
        .unwrap_or_else(|| "Failed.".into())
}

pub(crate) fn counts(entries: &[Entry]) -> (usize, usize, usize) {
    let passed = entries.iter().filter(|e| matches!(e.outcome, Some((_, true)))).count();
    let failed = entries.iter().filter(|e| matches!(e.outcome, Some((_, false)))).count();
    (passed, failed, entries.len() - passed - failed)
}

/// A run as JSON: a summary, then each request with its status, timing,
/// checks and what went wrong.
pub fn report_json(title: &str, entries: &[Entry]) -> String {
    let (passed, failed, not_run) = counts(entries);
    let requests: Vec<serde_json::Value> = entries
        .iter()
        .map(|e| {
            let mut item = serde_json::json!({ "name": e.name, "method": e.method });
            if let Some(n) = e.iteration {
                item["iteration"] = n.into();
            }
            match e.outcome {
                None => item["result"] = "not run".into(),
                Some((r, ok)) => {
                    item["result"] = if ok { "passed" } else { "failed" }.into();
                    if let Some(status) = r.status {
                        item["status"] = status.into();
                        item["statusText"] = r.status_text.clone().into();
                        item["durationMs"] = r.duration_ms.into();
                    }
                    let checks: Vec<serde_json::Value> = r
                        .assertions
                        .iter()
                        .map(|a| serde_json::json!({ "name": a.message, "passed": a.passed }))
                        .chain(r.tests.iter().map(|t| {
                            let mut c = serde_json::json!({ "name": t.name, "passed": t.passed });
                            if !t.message.is_empty() {
                                c["message"] = t.message.clone().into();
                            }
                            c
                        }))
                        .collect();
                    if !checks.is_empty() {
                        item["checks"] = checks.into();
                    }
                    if !ok {
                        item["problem"] = failure(r).into();
                    }
                    if r.attempts > 1 {
                        item["attempts"] = r.attempts.into();
                    }
                }
            }
            item
        })
        .collect();
    let report = serde_json::json!({
        "run": title,
        "summary": { "total": entries.len(), "passed": passed, "failed": failed, "notRun": not_run },
        "requests": requests,
    });
    serde_json::to_string_pretty(&report).unwrap_or_default() + "\n"
}

/// A run as JUnit XML, which CI servers read: a test case per request, a
/// failure for one that didn't pass, skipped for one the run never reached.
pub fn report_junit(title: &str, entries: &[Entry]) -> String {
    let (_, failed, not_run) = counts(entries);
    let seconds = |ms: u64| format!("{:.3}", ms as f64 / 1000.0);
    let total_ms: u64 = entries.iter().filter_map(|e| e.outcome).map(|(r, _)| r.duration_ms).sum();
    let head =
        format!(r#"tests="{}" failures="{failed}" skipped="{not_run}" time="{}""#, entries.len(), seconds(total_ms));
    let title = xml_escape(title);
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites name=\"{title}\" {head}>\n  <testsuite name=\"{title}\" {head}>\n"
    );
    for e in entries {
        let time = e.outcome.map_or(0, |(r, _)| r.duration_ms);
        out.push_str(&format!(
            "    <testcase classname=\"{title}\" name=\"{}\" time=\"{}\"",
            xml_escape(&e.title()),
            seconds(time)
        ));
        match e.outcome {
            Some((_, true)) => out.push_str("/>\n"),
            None => out.push_str(">\n      <skipped/>\n    </testcase>\n"),
            Some((r, false)) => {
                let problem = failure(r);
                let mut details: Vec<String> = Vec::new();
                if let Some(status) = r.status {
                    details.push(format!("{status} {}", r.status_text).trim().to_string());
                }
                details.extend(r.assertions.iter().filter(|a| !a.passed).map(|a| format!("✗ {}", a.message)));
                details.extend(r.tests.iter().filter(|t| !t.passed).map(|t| {
                    if t.message.is_empty() {
                        format!("✗ {}", t.name)
                    } else {
                        format!("✗ {}: {}", t.name, t.message)
                    }
                }));
                out.push_str(&format!(
                    ">\n      <failure message=\"{}\">{}</failure>\n    </testcase>\n",
                    xml_escape(&problem),
                    xml_escape(&details.join("\n"))
                ));
            }
        }
    }
    out.push_str("  </testsuite>\n</testsuites>\n");
    out
}

fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // XML 1.0 has no way to write the other control characters.
            c if (c as u32) < 0x20 && !matches!(c, '\n' | '\r' | '\t') => {}
            c => out.push(c),
        }
    }
    out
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

    fn sample() -> (Result, Result) {
        let ok = Result {
            status: Some(200),
            status_text: "OK".into(),
            ok: true,
            duration_ms: 120,
            tests: vec![TestResult { name: "has id".into(), passed: true, message: String::new() }],
            ..Result::default()
        };
        let bad = Result {
            status: Some(500),
            status_text: "Internal Server Error".into(),
            duration_ms: 1500,
            assertions: vec![check::Outcome {
                rule_id: "r".into(),
                passed: false,
                message: "Status is 500, expected 200".into(),
            }],
            ..Result::default()
        };
        (ok, bad)
    }

    #[test]
    fn runs_compare_by_request_and_iteration() {
        let row = |id: &str, iteration, done: bool, passed| RecordRow {
            request_id: id.into(),
            iteration,
            result: done.then(Result::default),
            passed,
            ..RecordRow::default()
        };
        let before = Record {
            rows: vec![
                row("a", Some(1), true, true),
                row("a", Some(2), true, false),
                row("b", None, true, true),
                row("c", None, false, false),
            ],
            ..Record::default()
        };
        let after = Record {
            rows: vec![
                row("a", Some(2), true, true),
                row("a", Some(1), true, false),
                row("b", None, true, true),
                row("c", None, true, false),
                row("d", None, true, false),
                row("b", None, false, false),
            ],
            ..Record::default()
        };
        assert_eq!(compare(&before, &after), vec![Some(Change::Fixed), Some(Change::Broke), None, None, None, None]);
    }

    #[test]
    fn a_run_reports_as_json() {
        let (ok, bad) = sample();
        let entries = [
            Entry { name: "List", method: "GET", iteration: Some(1), outcome: Some((&ok, true)) },
            Entry { name: "Make", method: "POST", iteration: Some(1), outcome: Some((&bad, false)) },
            Entry { name: "", method: "GET", iteration: Some(2), outcome: None },
        ];
        let json: serde_json::Value = serde_json::from_str(&report_json("Shop", &entries)).unwrap();
        assert_eq!(json["summary"], serde_json::json!({"total": 3, "passed": 1, "failed": 1, "notRun": 1}));
        assert_eq!(json["requests"][0]["checks"][0]["name"], "has id");
        assert_eq!(json["requests"][1]["status"], 500);
        assert_eq!(json["requests"][1]["problem"], "Status is 500, expected 200");
        assert_eq!(json["requests"][2]["result"], "not run");
        let plain = Result { status: Some(503), status_text: "Unavailable".into(), ..Result::default() };
        let one = [Entry { name: "x", method: "GET", iteration: None, outcome: Some((&plain, false)) }];
        assert!(report_junit("t", &one).contains(r#"<failure message="Status 503 Unavailable">"#));
        assert_eq!(json["requests"][2]["iteration"], 2);
    }

    #[test]
    fn a_run_reports_as_junit() {
        let (ok, bad) = sample();
        let entries = [
            Entry { name: "List <all>", method: "GET", iteration: None, outcome: Some((&ok, true)) },
            Entry { name: "Make", method: "POST", iteration: None, outcome: Some((&bad, false)) },
            Entry { name: "Later", method: "GET", iteration: None, outcome: None },
        ];
        let xml = report_junit("A & B", &entries);
        assert!(
            xml.contains(r#"<testsuite name="A &amp; B" tests="3" failures="1" skipped="1" time="1.620">"#),
            "{xml}"
        );
        assert!(xml.contains(r#"<testcase classname="A &amp; B" name="GET List &lt;all&gt;" time="0.120"/>"#), "{xml}");
        assert!(xml.contains(
            "<failure message=\"Status is 500, expected 200\">500 Internal Server Error\n✗ Status is 500, expected 200</failure>"
        ));
        assert!(xml.contains("name=\"GET Later\" time=\"0.000\">\n      <skipped/>"));
    }

    #[test]
    fn delays_are_read_leniently() {
        assert_eq!(parse_delay(""), 0);
        assert_eq!(parse_delay("abc"), 0);
        assert_eq!(parse_delay("-5"), 0);
        assert_eq!(parse_delay(" 250 "), 250);
        assert_eq!(parse_delay("999999"), MAX_DELAY_MS);
        assert_eq!(parse_iterations(""), 1);
        assert_eq!(parse_iterations("0"), 1);
        assert_eq!(parse_iterations("x"), 1);
        assert_eq!(parse_iterations(" 5 "), 5);
        assert_eq!(parse_iterations("1e9"), MAX_ITERATIONS);
        assert_eq!(parse_retries(""), 0);
        assert_eq!(parse_retries("2"), 2);
        assert_eq!(parse_retries("99"), MAX_RETRIES);
    }

    #[test]
    fn retries_only_what_might_change() {
        let status = |s: u16| Result { status: Some(s), ..Result::default() };
        assert!(worth_retrying(&Result::failed("connection refused")));
        assert!(worth_retrying(&status(503)) && worth_retrying(&status(429)));
        assert!(!worth_retrying(&status(404)) && !worth_retrying(&status(200)));
        assert_eq!((retry_wait_ms(1), retry_wait_ms(2), retry_wait_ms(9)), (500, 1000, 8000));
        let mut r = status(200);
        record_attempts(&mut r, 1);
        assert_eq!((r.attempts, r.note.as_deref()), (0, None));
        record_attempts(&mut r, 3);
        assert_eq!((r.attempts, r.note.as_deref()), (3, Some("Took 3 tries.")));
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
