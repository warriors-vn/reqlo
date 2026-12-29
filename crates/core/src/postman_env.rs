//! Postman environment and globals files (`*.postman_environment.json`,
//! `*.postman_globals.json`): a name and a list of variables.

use serde_json::{Value, json};

use crate::model::{Kv, new_id};

/// What a Postman environment or globals file holds.
#[derive(Debug, Clone)]
pub struct PostmanVariables {
    pub name: String,
    /// The file is the globals, not an environment.
    pub globals: bool,
    pub variables: Vec<Kv>,
}

/// The variables of a Postman environment or globals export, or `None`
/// when the text is something else (a collection, say).
pub fn read(text: &str) -> Option<PostmanVariables> {
    let doc: Value = serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(text)).ok()?;
    let obj = doc.as_object()?;
    let values = obj.get("values")?.as_array()?;
    let scope = obj.get("_postman_variable_scope").and_then(Value::as_str);
    // A collection has items; an environment has values and a scope or name.
    if obj.contains_key("item") || obj.contains_key("info") {
        return None;
    }
    if scope.is_none() && !obj.get("name").is_some_and(Value::is_string) {
        return None;
    }
    let variables = values
        .iter()
        .filter_map(|v| {
            let key = v.get("key")?.as_str()?.trim();
            if key.is_empty() {
                return None;
            }
            let value = match v.get("value") {
                Some(Value::String(s)) => s.clone(),
                None | Some(Value::Null) => String::new(),
                Some(other) => other.to_string(),
            };
            let mut kv = Kv::new(key, value);
            kv.enabled = v.get("enabled").and_then(Value::as_bool).unwrap_or(true);
            if v.get("type").and_then(Value::as_str) == Some("secret") {
                kv.secret = Some(true);
            }
            Some(kv)
        })
        .collect();
    let globals = scope == Some("globals");
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .unwrap_or(if globals { "Globals" } else { "Postman environment" })
        .to_owned();
    Some(PostmanVariables { name, globals, variables })
}

/// An environment as a Postman environment file.
pub fn write(name: &str, variables: &[Kv]) -> String {
    let values: Vec<Value> = variables
        .iter()
        .filter(|v| !v.key.trim().is_empty())
        .map(|v| {
            json!({
                "key": v.key,
                "value": v.value,
                "type": if v.is_secret() { "secret" } else { "default" },
                "enabled": v.enabled,
            })
        })
        .collect();
    let doc = json!({
        "id": new_id(),
        "name": name,
        "values": values,
        "_postman_variable_scope": "environment",
        "_postman_exported_using": concat!("Reqlo/", env!("CARGO_PKG_VERSION")),
    });
    serde_json::to_string_pretty(&doc).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_an_environment_and_globals() {
        let text = r#"{
            "id": "x", "name": "Staging",
            "values": [
                {"key": "base", "value": "https://s.shop", "type": "default", "enabled": true},
                {"key": "token", "value": "abc", "type": "secret", "enabled": true},
                {"key": "port", "value": 8080, "enabled": false},
                {"key": "", "value": "dropped"}
            ],
            "_postman_variable_scope": "environment"
        }"#;
        let env = read(text).unwrap();
        assert_eq!((env.name.as_str(), env.globals), ("Staging", false));
        let got: Vec<_> =
            env.variables.iter().map(|v| (v.key.as_str(), v.value.as_str(), v.enabled, v.is_secret())).collect();
        assert_eq!(
            got,
            [("base", "https://s.shop", true, false), ("token", "abc", true, true), ("port", "8080", false, false)]
        );

        let globals =
            read(r#"{"values": [{"key": "a", "value": "1"}], "_postman_variable_scope": "globals"}"#).unwrap();
        assert_eq!((globals.name.as_str(), globals.globals), ("Globals", true));
    }

    #[test]
    fn leaves_other_json_alone() {
        assert!(read(r#"{"info": {"name": "c"}, "item": [], "values": []}"#).is_none());
        assert!(read(r#"{"values": []}"#).is_none());
        assert!(read("[1, 2]").is_none());
        assert!(read("KEY=value").is_none());
    }

    #[test]
    fn round_trips() {
        let mut token = Kv::new("token", "abc");
        token.secret = Some(true);
        let mut off = Kv::new("off", "1");
        off.enabled = false;
        let text = write("Prod", &[Kv::new("base", "https://p.shop"), token, off, Kv::new(" ", "x")]);
        let env = read(&text).unwrap();
        assert_eq!(env.name, "Prod");
        let got: Vec<_> =
            env.variables.iter().map(|v| (v.key.as_str(), v.value.as_str(), v.enabled, v.is_secret())).collect();
        assert_eq!(
            got,
            [("base", "https://p.shop", true, false), ("token", "abc", true, true), ("off", "1", false, false)]
        );
    }
}
