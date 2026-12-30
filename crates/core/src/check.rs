//! What happens after a response arrives: assertion rules checked against it
//! and extract rules pulling values out of its JSON into variables.

use serde_json::Value;

use crate::model::{AssertionKind, AssertionOperator, AssertionRule, ExtractRule, Kv};

/// Bodies longer than this aren't parsed.
pub const MAX_PARSE: usize = 1_000_000;

/// A response body read as JSON, or why it couldn't be.
#[derive(Debug, Clone, PartialEq)]
pub enum JsonBody {
    Parsed(Value),
    /// An XML body, as text: paths in it are XPath.
    Xml(String),
    NotJson,
    TooLarge,
}

impl JsonBody {
    /// Parsed only when the response says it is JSON, or kept as XML when
    /// it says that.
    pub fn read(content_type: &str, body: &[u8]) -> Self {
        let ct = content_type.to_ascii_lowercase();
        let xml = ct.contains("xml");
        if !(ct.contains("json") || xml) || body.is_empty() {
            return Self::NotJson;
        }
        if body.len() > MAX_PARSE {
            return Self::TooLarge;
        }
        if xml {
            return std::str::from_utf8(body).map_or(Self::NotJson, |t| Self::Xml(t.to_owned()));
        }
        serde_json::from_slice(body).map_or(Self::NotJson, Self::Parsed)
    }

    pub fn value(&self) -> Option<&Value> {
        match self {
            Self::Parsed(v) => Some(v),
            _ => None,
        }
    }
}

/// What the rules are checked against.
#[derive(Debug, Clone, Copy)]
pub struct Observed<'a> {
    /// `None` when the request got no response.
    pub status: Option<u16>,
    pub headers: &'a [(String, String)],
    pub duration_ms: u64,
    pub json: &'a JsonBody,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub rule_id: String,
    pub passed: bool,
    pub message: String,
}

/// The operators each kind offers, default first.
pub fn operators(kind: AssertionKind) -> &'static [AssertionOperator] {
    use AssertionOperator::*;
    match kind {
        AssertionKind::Status => &[Equals, NotEquals, LessThan, GreaterThan],
        AssertionKind::JsonBody => &[Exists, Equals, NotEquals, Contains, LessThan, GreaterThan],
        AssertionKind::Header => &[Exists, Equals, NotEquals, Contains],
        AssertionKind::ResponseTime => &[LessThan, GreaterThan],
        AssertionKind::Schema => &[Matches],
    }
}

/// A rule's operator, or its kind's default when the stored one doesn't
/// apply (a "contains" left over from switching a body rule to Status).
pub fn effective_operator(rule: &AssertionRule) -> AssertionOperator {
    let allowed = operators(rule.kind);
    if allowed.contains(&rule.operator) { rule.operator } else { allowed[0] }
}

pub fn operator_label(op: AssertionOperator) -> &'static str {
    match op {
        AssertionOperator::Equals => "equals",
        AssertionOperator::NotEquals => "not equals",
        AssertionOperator::Exists => "exists",
        AssertionOperator::Contains => "contains",
        AssertionOperator::LessThan => "less than",
        AssertionOperator::GreaterThan => "greater than",
        AssertionOperator::Matches => "matches",
    }
}

pub fn kind_label(kind: AssertionKind) -> &'static str {
    match kind {
        AssertionKind::Status => "Status",
        AssertionKind::JsonBody => "JSON body",
        AssertionKind::Header => "Header",
        AssertionKind::ResponseTime => "Response time",
        AssertionKind::Schema => "JSON Schema",
    }
}

/// The enabled rules' outcomes, in order.
pub fn evaluate(rules: &[AssertionRule], observed: &Observed) -> Vec<Outcome> {
    rules.iter().filter(|r| r.enabled).map(|r| evaluate_one(r, observed)).collect()
}

/// A whole-string number, so "12abc" or "" never compare as numbers.
fn number(text: &str) -> Option<f64> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    t.parse::<f64>().ok().filter(|n| n.is_finite())
}

enum Verdict {
    Passed(bool),
    Invalid(String),
}

fn compare(op: AssertionOperator, actual: &str, expected: &str) -> Verdict {
    match op {
        AssertionOperator::Equals => Verdict::Passed(actual == expected),
        AssertionOperator::NotEquals => Verdict::Passed(actual != expected),
        AssertionOperator::Contains => Verdict::Passed(actual.contains(expected)),
        AssertionOperator::LessThan | AssertionOperator::GreaterThan => {
            let Some(b) = number(expected) else { return Verdict::Invalid(format!("\"{expected}\" is not a number")) };
            let Some(a) = number(actual) else { return Verdict::Invalid(format!("\"{actual}\" is not a number")) };
            Verdict::Passed(if op == AssertionOperator::LessThan { a < b } else { a > b })
        }
        AssertionOperator::Exists | AssertionOperator::Matches => Verdict::Passed(true),
    }
}

fn phrases(op: AssertionOperator) -> (&'static str, &'static str) {
    match op {
        AssertionOperator::Equals => ("equals", "is not"),
        AssertionOperator::NotEquals => ("is not", "equals"),
        AssertionOperator::Contains => ("contains", "doesn't contain"),
        AssertionOperator::LessThan => ("is less than", "is not less than"),
        AssertionOperator::GreaterThan => ("is greater than", "is not greater than"),
        AssertionOperator::Exists => ("exists", "not found"),
        AssertionOperator::Matches => ("matches", "doesn't match"),
    }
}

fn evaluate_one(rule: &AssertionRule, observed: &Observed) -> Outcome {
    let op = effective_operator(rule);
    let outcome = |passed: bool, message: String| Outcome { rule_id: rule.id.clone(), passed, message };
    let expected = &rule.expected;
    let describe = |subject: &str, actual: &str, quote: bool| match compare(op, actual, expected) {
        Verdict::Invalid(why) => outcome(false, format!("{subject}: {why}")),
        Verdict::Passed(passed) => {
            let (pass, fail) = phrases(op);
            let q = |s: &str| if quote { format!("\"{s}\"") } else { s.to_owned() };
            if passed {
                outcome(true, format!("{subject} {pass} {}", q(expected)))
            } else {
                outcome(false, format!("{subject} is {}, {fail} {}", q(actual), q(expected)))
            }
        }
    };
    let or_q = |s: &str| if s.is_empty() { "?".to_owned() } else { s.to_owned() };

    match rule.kind {
        AssertionKind::Status => {
            let Some(status) = observed.status else {
                return outcome(false, format!("Expected status {}, got no response", or_q(expected)));
            };
            match op {
                AssertionOperator::Equals => {
                    let passed = number(expected) == Some(f64::from(status));
                    outcome(
                        passed,
                        if passed {
                            format!("Status is {status}")
                        } else {
                            format!("Expected status {}, got {status}", or_q(expected))
                        },
                    )
                }
                AssertionOperator::NotEquals if number(expected).is_none() => {
                    outcome(false, format!("Status: \"{expected}\" is not a number"))
                }
                _ => describe("Status", &status.to_string(), false),
            }
        }
        AssertionKind::ResponseTime => describe("Response time", &observed.duration_ms.to_string(), false),
        AssertionKind::Header => {
            let name = rule.path.trim();
            if name.is_empty() {
                return outcome(false, "No header name given".into());
            }
            let found = observed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name));
            match (op, found) {
                (_, None) => outcome(false, format!("Header {name} not found in response")),
                (AssertionOperator::Exists, Some(_)) => outcome(true, format!("Header {name} exists")),
                (_, Some((_, value))) => describe(&format!("Header {name}"), value, true),
            }
        }
        AssertionKind::JsonBody => {
            let path = &rule.path;
            let actual = match observed.json {
                JsonBody::Parsed(v) => match resolve_path(v, path) {
                    Some(found) => stringify(found),
                    None => return outcome(false, format!("{path} not found in response")),
                },
                JsonBody::Xml(text) => match crate::xml_path::value(text, path) {
                    Ok(found) => found,
                    Err(crate::xml_path::XmlError::NoMatch) => {
                        return outcome(false, format!("{path} not found in response"));
                    }
                    Err(e) => return outcome(false, e.to_string()),
                },
                JsonBody::TooLarge => return outcome(false, "Response is too large to evaluate".into()),
                JsonBody::NotJson => return outcome(false, "Response is not valid JSON".into()),
            };
            match op {
                AssertionOperator::Exists => outcome(true, format!("{path} exists")),
                AssertionOperator::Equals => {
                    let passed = &actual == expected;
                    outcome(
                        passed,
                        if passed {
                            format!("{path} equals \"{expected}\"")
                        } else {
                            format!("{path} is \"{actual}\", expected \"{expected}\"")
                        },
                    )
                }
                _ => describe(path, &actual, true),
            }
        }
        AssertionKind::Schema => {
            let schema = match crate::json_schema::parse(expected) {
                Ok(s) => s,
                Err(why) => return outcome(false, why),
            };
            let value = match observed.json {
                JsonBody::Parsed(v) => v,
                JsonBody::TooLarge => return outcome(false, "Response is too large to evaluate".into()),
                JsonBody::NotJson | JsonBody::Xml(_) => return outcome(false, "Response is not valid JSON".into()),
            };
            let path = rule.path.trim();
            let (value, subject) = if path.is_empty() {
                (value, "The body")
            } else {
                match resolve_path(value, path) {
                    Some(v) => (v, path),
                    None => return outcome(false, format!("{path} not found in response")),
                }
            };
            let problems = crate::json_schema::validate(&schema, value, SCHEMA_PROBLEMS + 1);
            if problems.is_empty() {
                return outcome(true, format!("{subject} matches the schema"));
            }
            let mut lines: Vec<String> = problems.iter().take(SCHEMA_PROBLEMS).map(ToString::to_string).collect();
            if problems.len() > SCHEMA_PROBLEMS {
                lines.push("and more".into());
            }
            outcome(false, format!("{subject} doesn't match the schema: {}", lines.join("; ")))
        }
    }
}

/// How many schema problems one outcome names.
const SCHEMA_PROBLEMS: usize = 5;

/// Whether the rules settle the status themselves, so an expected 4xx is a
/// pass rather than a failure.
pub fn has_status_assertion(rules: &[AssertionRule]) -> bool {
    rules.iter().any(|r| r.enabled && r.kind == AssertionKind::Status)
}

#[derive(Debug, Clone, PartialEq)]
enum Segment {
    Key(String),
    Index(usize),
}

/// "data.items[0].id" as keys and indices; `None` when it isn't such a path.
/// Deliberately not an expression language: no filters, no functions.
fn parse_path(path: &str) -> Option<Vec<Segment>> {
    let path = path.trim();
    if path.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for part in path.split('.') {
        let key_end = part.find('[').unwrap_or(part.len());
        let (key, mut rest) = part.split_at(key_end);
        if part.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$') {
            return None;
        }
        if !key.is_empty() {
            out.push(Segment::Key(key.to_owned()));
        }
        while !rest.is_empty() {
            let inner = rest.strip_prefix('[')?;
            let close = inner.find(']')?;
            let digits = &inner[..close];
            if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            out.push(Segment::Index(digits.parse().ok()?));
            rest = &inner[close + 1..];
        }
    }
    (!out.is_empty()).then_some(out)
}

pub fn resolve_path<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    let mut current = value;
    for segment in parse_path(path)? {
        current = match (segment, current) {
            (Segment::Index(i), Value::Array(items)) => items.get(i)?,
            (Segment::Key(k), Value::Object(map)) => map.get(&k)?,
            // As in JavaScript, `items.0` reads an array element too.
            (Segment::Key(k), Value::Array(items)) => items.get(k.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(current)
}

/// Strings as they are, anything else as JSON.
pub fn stringify(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// The values extract rules pulled from a response.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Extracted {
    pub values: Vec<(String, String)>,
    /// Variable names whose path wasn't in the response.
    pub failed: Vec<String>,
}

/// The rules with a path and a variable name, in order.
pub fn active_extracts(rules: &[ExtractRule]) -> impl Iterator<Item = &ExtractRule> {
    rules.iter().filter(|r| r.enabled && !r.path.trim().is_empty() && !r.variable_name.trim().is_empty())
}

pub fn extract(rules: &[ExtractRule], json: &JsonBody) -> Extracted {
    let mut out = Extracted::default();
    let value = match json {
        JsonBody::Parsed(v) => v,
        JsonBody::Xml(text) => {
            for rule in active_extracts(rules) {
                let name = rule.variable_name.trim().to_owned();
                match crate::xml_path::value(text, rule.path.trim()) {
                    Ok(found) => out.values.push((name, found)),
                    Err(_) => out.failed.push(name),
                }
            }
            return out;
        }
        // Report every rule rather than skip silently.
        JsonBody::TooLarge => {
            out.failed = active_extracts(rules).map(|r| r.variable_name.trim().to_owned()).collect();
            return out;
        }
        JsonBody::NotJson => return out,
    };
    for rule in active_extracts(rules) {
        let name = rule.variable_name.trim().to_owned();
        match resolve_path(value, &rule.path) {
            Some(found) => out.values.push((name, stringify(found))),
            None => out.failed.push(name),
        }
    }
    out
}

/// Sets each variable, adding the ones that aren't there; a disabled one is
/// turned back on.
pub fn merge_variables(variables: &mut Vec<Kv>, updates: &[(String, String)]) {
    for (key, value) in updates {
        match variables.iter_mut().find(|v| &v.key == key) {
            Some(v) => {
                v.value = value.clone();
                v.enabled = true;
            }
            None => variables.push(Kv::new(key, value)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rule(kind: AssertionKind, path: &str, operator: AssertionOperator, expected: &str) -> AssertionRule {
        AssertionRule {
            id: format!("{path}{expected}"),
            kind,
            path: path.into(),
            operator,
            expected: expected.into(),
            ..AssertionRule::default()
        }
    }

    fn check(rule: AssertionRule, status: Option<u16>, json: JsonBody) -> (bool, String) {
        let headers = vec![("Content-Type".to_owned(), "application/json; charset=utf-8".to_owned())];
        let observed = Observed { status, headers: &headers, duration_ms: 120, json: &json };
        let out = evaluate(&[rule], &observed).remove(0);
        (out.passed, out.message)
    }

    use AssertionKind as K;
    use AssertionOperator as O;

    #[test]
    fn status() {
        let ok = |r| check(r, Some(200), JsonBody::NotJson);
        assert_eq!(ok(rule(K::Status, "", O::Equals, "200")), (true, "Status is 200".into()));
        assert_eq!(ok(rule(K::Status, "", O::Equals, "201")), (false, "Expected status 201, got 200".into()));
        assert_eq!(
            check(rule(K::Status, "", O::Equals, "200"), None, JsonBody::NotJson),
            (false, "Expected status 200, got no response".into())
        );
        assert_eq!(ok(rule(K::Status, "", O::LessThan, "300")), (true, "Status is less than 300".into()));
        assert_eq!(ok(rule(K::Status, "", O::NotEquals, "x")), (false, "Status: \"x\" is not a number".into()));
        // An operator Status doesn't offer reads as equals.
        assert_eq!(ok(rule(K::Status, "", O::Contains, "200")), (true, "Status is 200".into()));
        let mut off = rule(K::Status, "", O::Equals, "500");
        off.enabled = false;
        let json = JsonBody::NotJson;
        assert!(
            evaluate(&[off], &Observed { status: Some(200), headers: &[], duration_ms: 0, json: &json }).is_empty()
        );
    }

    #[test]
    fn json_body() {
        let body = || JsonBody::Parsed(json!({"data": {"items": [{"id": 7, "name": "Ann"}]}, "n": null}));
        let run = |r| check(r, Some(200), body());
        assert_eq!(run(rule(K::JsonBody, "data.items[0].id", O::Exists, "")), (true, "data.items[0].id exists".into()));
        assert_eq!(
            run(rule(K::JsonBody, "data.nope", O::Exists, "")),
            (false, "data.nope not found in response".into())
        );
        assert_eq!(
            run(rule(K::JsonBody, "data.items[0].id", O::Equals, "7")),
            (true, "data.items[0].id equals \"7\"".into())
        );
        assert_eq!(
            run(rule(K::JsonBody, "data.items[0].name", O::Equals, "Bob")),
            (false, "data.items[0].name is \"Ann\", expected \"Bob\"".into())
        );
        assert_eq!(
            run(rule(K::JsonBody, "data.items[0].name", O::Contains, "x")),
            (false, "data.items[0].name is \"Ann\", doesn't contain \"x\"".into())
        );
        assert_eq!(
            run(rule(K::JsonBody, "data.items[0].name", O::GreaterThan, "1")),
            (false, "data.items[0].name: \"Ann\" is not a number".into())
        );
        assert!(run(rule(K::JsonBody, "n", O::Equals, "null")).0);
        assert_eq!(
            check(rule(K::JsonBody, "a", O::Exists, ""), Some(200), JsonBody::NotJson),
            (false, "Response is not valid JSON".into())
        );
        assert_eq!(
            check(rule(K::JsonBody, "a", O::Exists, ""), Some(200), JsonBody::TooLarge),
            (false, "Response is too large to evaluate".into())
        );
    }

    #[test]
    fn header_and_time() {
        let run = |r| check(r, Some(200), JsonBody::NotJson);
        assert_eq!(run(rule(K::Header, "content-type", O::Exists, "")), (true, "Header content-type exists".into()));
        assert_eq!(
            run(rule(K::Header, "Content-Type", O::Contains, "json")),
            (true, "Header Content-Type contains \"json\"".into())
        );
        assert_eq!(
            run(rule(K::Header, "X-Missing", O::NotEquals, "a")),
            (false, "Header X-Missing not found in response".into())
        );
        assert_eq!(run(rule(K::Header, " ", O::Exists, "")), (false, "No header name given".into()));
        assert_eq!(run(rule(K::ResponseTime, "", O::LessThan, "500")), (true, "Response time is less than 500".into()));
        // Equals isn't offered for response time: it reads as less than.
        assert_eq!(
            run(rule(K::ResponseTime, "", O::Equals, "100")),
            (false, "Response time is 120, is not less than 100".into())
        );
    }

    #[test]
    fn paths() {
        let v = json!({"a": {"b": [10, [20, 21]]}, "s": "str", "arr": [1]});
        assert_eq!(resolve_path(&v, "a.b[1][0]"), Some(&json!(20)));
        assert_eq!(resolve_path(&v, "arr.0"), Some(&json!(1)));
        assert_eq!(resolve_path(&v, "s.length"), None);
        assert_eq!(resolve_path(&v, "a[0]"), None);
        assert_eq!(resolve_path(&v, "a..b"), None);
        assert_eq!(resolve_path(&v, "a.b[x]"), None);
        assert_eq!(resolve_path(&v, ""), None);
        assert_eq!(stringify(&json!({"k": [1, true]})), r#"{"k":[1,true]}"#);
        assert_eq!(stringify(&json!("plain")), "plain");
    }

    #[test]
    fn extracts_into_variables() {
        let rules = vec![
            ExtractRule { path: "token".into(), variable_name: " TOKEN ".into(), ..ExtractRule::default() },
            ExtractRule { path: "user.id".into(), variable_name: "uid".into(), ..ExtractRule::default() },
            ExtractRule { path: "gone".into(), variable_name: "gone".into(), ..ExtractRule::default() },
            ExtractRule { path: "token".into(), variable_name: "".into(), ..ExtractRule::default() },
        ];
        let json = JsonBody::read("application/json", br#"{"token": "abc", "user": {"id": 5}}"#);
        let out = extract(&rules, &json);
        assert_eq!(out.values, vec![("TOKEN".into(), "abc".into()), ("uid".into(), "5".into())]);
        assert_eq!(out.failed, vec!["gone".to_owned()]);
        assert_eq!(extract(&rules, &JsonBody::read("text/plain", b"{}")), Extracted::default());
        let xml = JsonBody::read("application/xml", br#"<r><token>abc</token><user id="5"/></r>"#);
        let rules = [
            ExtractRule { path: "//token".into(), variable_name: "t".into(), ..ExtractRule::default() },
            ExtractRule { path: "/r/user/@id".into(), variable_name: "id".into(), ..ExtractRule::default() },
            ExtractRule { path: "//gone".into(), variable_name: "g".into(), ..ExtractRule::default() },
        ];
        let got = extract(&rules, &xml);
        assert_eq!(got.values, [("t".to_owned(), "abc".to_owned()), ("id".to_owned(), "5".to_owned())]);
        assert_eq!(got.failed, ["g"]);
        let observed = Observed { status: Some(200), headers: &[], duration_ms: 1, json: &xml };
        let check = |path: &str, op, expected: &str| {
            evaluate(&[rule(AssertionKind::JsonBody, path, op, expected)], &observed)[0].passed
        };
        assert!(check("count(//user)", AssertionOperator::Equals, "1"));
        assert!(check("//token", AssertionOperator::Contains, "b"));
        assert!(!check("//nope", AssertionOperator::Exists, ""));

        let mut vars = vec![Kv { enabled: false, ..Kv::new("uid", "old") }];
        merge_variables(&mut vars, &out.values);
        assert_eq!(vars.len(), 2);
        assert!(vars[0].enabled && vars[0].value == "5");
        assert_eq!((vars[1].key.as_str(), vars[1].value.as_str()), ("TOKEN", "abc"));
    }
}
