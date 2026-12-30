//! Checking a JSON value against a JSON Schema: the parts that describe
//! API responses (types, properties, required, items, enum, bounds,
//! composition, local `$ref`s) and OpenAPI's `nullable`. Keywords it
//! doesn't know, such as `format`, are let through rather than failed.

use serde_json::{Map, Value};

/// One way the value differs from the schema.
#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    /// Where in the value, as "$.items[0].id".
    pub at: String,
    pub message: String,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.at, self.message)
    }
}

/// The schema text read, or why it can't be used.
pub fn parse(text: &str) -> Result<Value, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("No schema given".into());
    }
    let schema: Value = serde_json::from_str(text).map_err(|e| format!("The schema isn't valid JSON: {e}"))?;
    match schema {
        Value::Object(_) | Value::Bool(_) => Ok(schema),
        _ => Err("A schema is a JSON object".into()),
    }
}

/// Every problem, in the order found; empty when the value matches.
/// Stops after `limit` problems.
pub fn validate(schema: &Value, value: &Value, limit: usize) -> Vec<Problem> {
    let mut v = Validator { root: schema, problems: Vec::new(), limit };
    v.check(schema, value, "$", 0);
    v.problems
}

struct Validator<'a> {
    root: &'a Value,
    problems: Vec<Problem>,
    limit: usize,
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() || n.as_f64().is_some_and(|f| f.fract() == 0.0) => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn is_type(v: &Value, ty: &str) -> bool {
    let actual = type_name(v);
    actual == ty || (ty == "number" && actual == "integer")
}

fn short(v: &Value) -> String {
    let text = v.to_string();
    if text.chars().count() > 40 { format!("{}…", text.chars().take(40).collect::<String>()) } else { text }
}

fn key_path(at: &str, key: &str) -> String {
    if !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$') {
        format!("{at}.{key}")
    } else {
        format!("{at}[{}]", Value::from(key))
    }
}

impl<'a> Validator<'a> {
    fn full(&self) -> bool {
        self.problems.len() >= self.limit
    }

    fn fail(&mut self, at: &str, message: String) {
        if !self.full() {
            self.problems.push(Problem { at: at.to_owned(), message });
        }
    }

    /// Whether `value` matches `schema`, without recording why not.
    fn matches(&self, schema: &'a Value, value: &Value, depth: usize) -> bool {
        let mut probe = Validator { root: self.root, problems: Vec::new(), limit: 1 };
        probe.check(schema, value, "$", depth);
        probe.problems.is_empty()
    }

    fn resolve(&mut self, schema: &'a Value, at: &str) -> Option<&'a Value> {
        let mut schema = schema;
        for _ in 0..32 {
            let Some(r) = schema.get("$ref").and_then(Value::as_str) else { return Some(schema) };
            let target =
                r.strip_prefix('#').and_then(|p| if p.is_empty() { Some(self.root) } else { self.root.pointer(p) });
            match target {
                Some(t) => schema = t,
                None => {
                    self.fail(at, format!("the schema's $ref \"{r}\" can't be followed"));
                    return None;
                }
            }
        }
        None
    }

    fn check(&mut self, schema: &'a Value, value: &Value, at: &str, depth: usize) {
        if self.full() || depth > 64 {
            return;
        }
        let schema = match schema {
            Value::Bool(true) => return,
            Value::Bool(false) => return self.fail(at, "nothing is allowed here".into()),
            _ => match self.resolve(schema, at) {
                Some(s) => s,
                None => return,
            },
        };
        let Some(s) = schema.as_object() else { return };

        if value.is_null() && s.get("nullable").and_then(Value::as_bool) == Some(true) {
            return;
        }
        if let Some(ty) = s.get("type") {
            let allowed: Vec<&str> = match ty {
                Value::String(t) => vec![t.as_str()],
                Value::Array(ts) => ts.iter().filter_map(Value::as_str).collect(),
                _ => Vec::new(),
            };
            if !allowed.is_empty() && !allowed.iter().any(|t| is_type(value, t)) {
                return self
                    .fail(at, format!("should be {}, is {} {}", allowed.join(" or "), type_name(value), short(value)));
            }
        }
        if let Some(options) = s.get("enum").and_then(Value::as_array)
            && !options.contains(value)
        {
            let list: Vec<String> = options.iter().take(6).map(short).collect();
            self.fail(at, format!("{} isn't one of {}", short(value), list.join(", ")));
        }
        if let Some(c) = s.get("const")
            && c != value
        {
            self.fail(at, format!("should be {}, is {}", short(c), short(value)));
        }
        self.composition(s, value, at, depth);
        match value {
            Value::Object(obj) => self.object(s, obj, at, depth),
            Value::Array(items) => self.array(s, items, at, depth),
            Value::String(text) => self.string(s, text, at),
            Value::Number(n) => self.number(s, n.as_f64().unwrap_or(0.0), at),
            _ => {}
        }
    }

    fn composition(&mut self, s: &'a Map<String, Value>, value: &Value, at: &str, depth: usize) {
        if let Some(all) = s.get("allOf").and_then(Value::as_array) {
            for sub in all {
                self.check(sub, value, at, depth + 1);
            }
        }
        if let Some(any) = s.get("anyOf").and_then(Value::as_array)
            && !any.iter().any(|sub| self.matches(sub, value, depth + 1))
        {
            self.fail(at, format!("matches none of the {} anyOf choices", any.len()));
        }
        if let Some(one) = s.get("oneOf").and_then(Value::as_array) {
            match one.iter().filter(|sub| self.matches(sub, value, depth + 1)).count() {
                1 => {}
                0 => self.fail(at, format!("matches none of the {} oneOf choices", one.len())),
                n => self.fail(at, format!("matches {n} of the oneOf choices, should match exactly one")),
            }
        }
        if let Some(not) = s.get("not")
            && self.matches(not, value, depth + 1)
        {
            self.fail(at, "matches what \"not\" rules out".into());
        }
    }

    fn object(&mut self, s: &'a Map<String, Value>, obj: &Map<String, Value>, at: &str, depth: usize) {
        if let Some(required) = s.get("required").and_then(Value::as_array) {
            for key in required.iter().filter_map(Value::as_str) {
                if !obj.contains_key(key) {
                    self.fail(&key_path(at, key), "is required but missing".into());
                }
            }
        }
        let props = s.get("properties").and_then(Value::as_object);
        for (key, val) in obj {
            if let Some(sub) = props.and_then(|p| p.get(key)) {
                self.check(sub, val, &key_path(at, key), depth + 1);
                continue;
            }
            match s.get("additionalProperties") {
                Some(Value::Bool(false)) => self.fail(&key_path(at, key), "isn't allowed: not in the schema".into()),
                Some(extra @ Value::Object(_)) => self.check(extra, val, &key_path(at, key), depth + 1),
                _ => {}
            }
        }
        let count = obj.len() as u64;
        if let Some(min) = s.get("minProperties").and_then(Value::as_u64)
            && count < min
        {
            self.fail(at, format!("has {count} properties, should have at least {min}"));
        }
        if let Some(max) = s.get("maxProperties").and_then(Value::as_u64)
            && count > max
        {
            self.fail(at, format!("has {count} properties, should have at most {max}"));
        }
    }

    fn array(&mut self, s: &'a Map<String, Value>, items: &[Value], at: &str, depth: usize) {
        let count = items.len() as u64;
        if let Some(min) = s.get("minItems").and_then(Value::as_u64)
            && count < min
        {
            self.fail(at, format!("has {count} items, should have at least {min}"));
        }
        if let Some(max) = s.get("maxItems").and_then(Value::as_u64)
            && count > max
        {
            self.fail(at, format!("has {count} items, should have at most {max}"));
        }
        let prefix = s.get("prefixItems").and_then(Value::as_array);
        let skip = prefix.map_or(0, Vec::len);
        if let Some(prefix) = prefix {
            for (i, (sub, item)) in prefix.iter().zip(items).enumerate() {
                self.check(sub, item, &format!("{at}[{i}]"), depth + 1);
            }
        }
        match s.get("items") {
            Some(Value::Array(tuple)) => {
                for (i, (sub, item)) in tuple.iter().zip(items).enumerate() {
                    self.check(sub, item, &format!("{at}[{i}]"), depth + 1);
                }
            }
            Some(sub) => {
                for (i, item) in items.iter().enumerate().skip(skip) {
                    self.check(sub, item, &format!("{at}[{i}]"), depth + 1);
                    if self.full() {
                        break;
                    }
                }
            }
            None => {}
        }
        if s.get("uniqueItems").and_then(Value::as_bool) == Some(true) {
            for (i, item) in items.iter().enumerate() {
                if items[..i].contains(item) {
                    self.fail(&format!("{at}[{i}]"), format!("{} appears more than once", short(item)));
                    break;
                }
            }
        }
        if let Some(sub) = s.get("contains")
            && !items.iter().any(|item| self.matches(sub, item, depth + 1))
        {
            self.fail(at, "has no item that matches \"contains\"".into());
        }
    }

    fn string(&mut self, s: &Map<String, Value>, text: &str, at: &str) {
        let len = text.chars().count() as u64;
        if let Some(min) = s.get("minLength").and_then(Value::as_u64)
            && len < min
        {
            self.fail(at, format!("is {len} characters, should be at least {min}"));
        }
        if let Some(max) = s.get("maxLength").and_then(Value::as_u64)
            && len > max
        {
            self.fail(at, format!("is {len} characters, should be at most {max}"));
        }
    }

    fn number(&mut self, s: &Map<String, Value>, n: f64, at: &str) {
        let bound = |key: &str| s.get(key).and_then(Value::as_f64);
        // OpenAPI 3.0 writes exclusive bounds as booleans beside the bound.
        let exclusive = |key: &str| s.get(key).and_then(Value::as_bool) == Some(true);
        if let Some(min) = bound("minimum") {
            if exclusive("exclusiveMinimum") && n <= min {
                self.fail(at, format!("is {n}, should be above {min}"));
            } else if n < min {
                self.fail(at, format!("is {n}, should be at least {min}"));
            }
        }
        if let Some(max) = bound("maximum") {
            if exclusive("exclusiveMaximum") && n >= max {
                self.fail(at, format!("is {n}, should be below {max}"));
            } else if n > max {
                self.fail(at, format!("is {n}, should be at most {max}"));
            }
        }
        if let Some(min) = bound("exclusiveMinimum")
            && n <= min
        {
            self.fail(at, format!("is {n}, should be above {min}"));
        }
        if let Some(max) = bound("exclusiveMaximum")
            && n >= max
        {
            self.fail(at, format!("is {n}, should be below {max}"));
        }
        if let Some(step) = bound("multipleOf")
            && step > 0.0
            && ((n / step).round() * step - n).abs() > 1e-9 * n.abs().max(1.0)
        {
            self.fail(at, format!("is {n}, should be a multiple of {step}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn problems(schema: Value, value: Value) -> Vec<String> {
        validate(&schema, &value, 20).iter().map(ToString::to_string).collect()
    }

    #[test]
    fn names_each_field_that_doesnt_match() {
        let schema = json!({
            "type": "object",
            "required": ["id", "name", "tags"],
            "properties": {
                "id": {"type": "integer", "minimum": 1},
                "name": {"type": "string", "minLength": 2},
                "status": {"enum": ["active", "gone"]},
                "tags": {"type": "array", "items": {"type": "string"}},
                "owner": {"$ref": "#/$defs/Owner"}
            },
            "$defs": {"Owner": {"type": "object", "required": ["email"], "properties": {"email": {"type": "string"}}}}
        });
        let ok = json!({"id": 3, "name": "Rex", "status": "active", "tags": ["a"], "owner": {"email": "a@b"}});
        assert!(problems(schema.clone(), ok).is_empty());
        let bad = json!({"id": 0, "name": "R", "status": "lost", "tags": ["a", 2], "owner": {}});
        assert_eq!(
            problems(schema, bad),
            [
                "$.id: is 0, should be at least 1",
                "$.name: is 1 characters, should be at least 2",
                "$.status: \"lost\" isn't one of \"active\", \"gone\"",
                "$.tags[1]: should be string, is integer 2",
                "$.owner.email: is required but missing",
            ]
        );
    }

    #[test]
    fn handles_openapi_and_composition() {
        let schema = json!({"type": "object", "additionalProperties": false, "properties": {
            "note": {"type": "string", "nullable": true},
            "n": {"type": "number", "maximum": 10, "exclusiveMaximum": true},
            "pet": {"oneOf": [{"type": "object", "required": ["bark"]}, {"type": "object", "required": ["meow"]}]}
        }});
        assert!(problems(schema.clone(), json!({"note": null, "n": 9.5, "pet": {"bark": 1}})).is_empty());
        assert_eq!(
            problems(schema, json!({"n": 10, "pet": {"bark": 1, "meow": 1}, "extra": 1})),
            [
                "$.n: is 10, should be below 10",
                "$.pet: matches 2 of the oneOf choices, should match exactly one",
                "$.extra: isn't allowed: not in the schema",
            ]
        );
        assert_eq!(
            problems(json!({"type": ["string", "null"]}), json!(1.5)),
            ["$: should be string or null, is number 1.5"]
        );
        assert_eq!(
            problems(json!({"$ref": "#/nope"}), json!(1)),
            ["$: the schema's $ref \"#/nope\" can't be followed"]
        );
    }

    #[test]
    fn stops_after_the_limit_and_reads_text() {
        let schema = json!({"type": "array", "items": {"type": "string"}});
        assert_eq!(validate(&schema, &json!([1, 2, 3, 4]), 2).len(), 2);
        assert!(parse("").is_err() && parse("[1]").is_err() && parse("{").is_err());
        assert_eq!(parse(r#" {"type":"object"} "#).unwrap(), json!({"type": "object"}));
    }
}
