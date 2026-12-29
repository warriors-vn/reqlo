//! A JSONPath subset to cut a large response down to the part wanted:
//! `$.data.items[0].id`, `items[-1]`, `items[*].name`, `$..id`,
//! `['odd key']`. A path that can match more than once gives the list of
//! matches; one without wildcards gives the one value.

use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
enum Step {
    Key(String),
    Index(i64),
    /// Every element or member.
    All,
    /// This key at any depth.
    Deep(String),
}

/// Why a filter can't be applied.
#[derive(Debug, Clone, PartialEq)]
pub enum FilterError {
    /// The path doesn't parse; the text says where.
    Syntax(String),
    NoMatch,
}

impl std::fmt::Display for FilterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FilterError::Syntax(why) => write!(f, "{why}"),
            FilterError::NoMatch => write!(f, "Nothing in the response matches."),
        }
    }
}

fn is_key_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-' || c == '$' || c == '@'
}

fn parse(path: &str) -> Result<Vec<Step>, FilterError> {
    let syntax = |why: &str| FilterError::Syntax(why.into());
    let mut s = path.trim();
    s = s.strip_prefix('$').unwrap_or(s);
    let mut steps = Vec::new();
    let mut first = true;
    while !s.is_empty() {
        if let Some(rest) = s.strip_prefix("..") {
            let end = rest.find(|c: char| !is_key_char(c)).unwrap_or(rest.len());
            if end == 0 {
                return Err(syntax("“..” needs a key after it, as in $..id."));
            }
            steps.push(Step::Deep(rest[..end].into()));
            s = &rest[end..];
        } else if let Some(rest) = s.strip_prefix('.') {
            if let Some(rest) = rest.strip_prefix('*') {
                steps.push(Step::All);
                s = rest;
                continue;
            }
            let end = rest.find(|c: char| !is_key_char(c)).unwrap_or(rest.len());
            if end == 0 {
                return Err(syntax("A “.” needs a key after it."));
            }
            steps.push(Step::Key(rest[..end].into()));
            s = &rest[end..];
        } else if let Some(rest) = s.strip_prefix('[') {
            let close = rest.find(']').ok_or_else(|| syntax("A “[” isn't closed."))?;
            let inner = rest[..close].trim();
            if inner == "*" {
                steps.push(Step::All);
            } else if let Some(q) = ['\'', '"'].into_iter().find(|q| inner.starts_with(*q)) {
                let key = inner.strip_prefix(q).and_then(|k| k.strip_suffix(q));
                steps.push(Step::Key(key.ok_or_else(|| syntax("A quoted key isn't closed."))?.into()));
            } else {
                let i = inner.parse::<i64>().map_err(|_| syntax("Brackets hold an index, *, or a quoted key."))?;
                steps.push(Step::Index(i));
            }
            s = &rest[close + 1..];
        } else if first {
            // A bare start, `data.items`, reads as `$.data.items`.
            let end = s.find(|c: char| !is_key_char(c)).unwrap_or(s.len());
            if end == 0 {
                return Err(syntax("Start with $, a key, or [."));
            }
            steps.push(Step::Key(s[..end].into()));
            s = &s[end..];
        } else {
            return Err(syntax("Expected “.” or “[” between parts."));
        }
        first = false;
    }
    Ok(steps)
}

fn deep<'a>(value: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                if k == key {
                    out.push(v);
                }
                deep(v, key, out);
            }
        }
        Value::Array(items) => items.iter().for_each(|v| deep(v, key, out)),
        _ => {}
    }
}

/// The part of `value` that `path` picks; an empty path is the whole value.
pub fn apply(value: &Value, path: &str) -> Result<Value, FilterError> {
    let steps = parse(path)?;
    let many = steps.iter().any(|s| matches!(s, Step::All | Step::Deep(_)));
    let mut current: Vec<&Value> = vec![value];
    for step in &steps {
        let mut next = Vec::new();
        for v in current {
            match (step, v) {
                (Step::Key(k), Value::Object(map)) => next.extend(map.get(k)),
                (Step::Key(k), Value::Array(items)) => {
                    next.extend(k.parse::<usize>().ok().and_then(|i| items.get(i)));
                }
                (Step::Index(i), Value::Array(items)) => {
                    let ix = if *i < 0 { items.len() as i64 + i } else { *i };
                    next.extend(usize::try_from(ix).ok().and_then(|ix| items.get(ix)));
                }
                (Step::All, Value::Array(items)) => next.extend(items),
                (Step::All, Value::Object(map)) => next.extend(map.values()),
                (Step::Deep(k), v) => deep(v, k, &mut next),
                _ => {}
            }
        }
        current = next;
    }
    match (many, current.as_slice()) {
        (true, list) => Ok(Value::Array(list.iter().map(|v| (*v).clone()).collect())),
        (false, [one]) => Ok((*one).clone()),
        _ => Err(FilterError::NoMatch),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn doc() -> Value {
        json!({"data": {"items": [{"id": 1, "name": "a"}, {"id": 2, "name": "b", "tags": {"id": 9}}]}, "odd key": true})
    }

    #[test]
    fn picks_one_value() {
        assert_eq!(apply(&doc(), "$.data.items[0].id"), Ok(json!(1)));
        assert_eq!(apply(&doc(), "data.items[-1].name"), Ok(json!("b")));
        assert_eq!(apply(&doc(), "$['odd key']"), Ok(json!(true)));
        assert_eq!(apply(&doc(), "$.data.items.1.id"), Ok(json!(2)));
        assert_eq!(apply(&doc(), "$"), Ok(doc()));
    }

    #[test]
    fn wildcards_give_a_list() {
        assert_eq!(apply(&doc(), "$.data.items[*].name"), Ok(json!(["a", "b"])));
        assert_eq!(apply(&doc(), "$.data.items.*.id"), Ok(json!([1, 2])));
        assert_eq!(apply(&doc(), "$..id"), Ok(json!([1, 2, 9])));
        assert_eq!(apply(&doc(), "$..missing"), Ok(json!([])));
    }

    #[test]
    fn says_why_it_fails() {
        assert_eq!(apply(&doc(), "$.data.nope"), Err(FilterError::NoMatch));
        assert!(matches!(apply(&doc(), "$.data[x]"), Err(FilterError::Syntax(_))));
        assert!(matches!(apply(&doc(), "$.data[0"), Err(FilterError::Syntax(_))));
        assert!(matches!(apply(&doc(), "$."), Err(FilterError::Syntax(_))));
    }
}
