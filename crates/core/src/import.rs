//! Reading a file someone wants to bring in: a Reqlo export, a Postman,
//! Insomnia, Bruno or Hoppscotch collection, a HAR file, an OpenAPI 3
//! spec or a WSDL, told apart by their contents.

use serde_json::Value;

use crate::export::{self, CollectionExport, Export, SCHEMA_VERSION};
use crate::model::{ApiRequest, Collection, Environment, Folder, Kv, now_ms};
use crate::{bruno, har, hoppscotch, insomnia, openapi, postman, wsdl};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Reqlo,
    Postman,
    Insomnia,
    Har,
    OpenApi,
    Bruno,
    Hoppscotch,
    Wsdl,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Imported {
    pub source: Source,
    pub export: Export,
    /// What didn't come across, one sentence each.
    pub warnings: Vec<String>,
    /// Environments the file carried along (Bruno's), to add beside it.
    pub environments: Vec<Environment>,
}

impl Imported {
    fn new(source: Source, export: Export, warnings: Vec<String>) -> Self {
        Self { source, export, warnings, environments: Vec::new() }
    }
}

/// Recognizes and converts the file. The error is a sentence for the user.
pub fn parse(text: &str) -> Result<Imported, String> {
    if wsdl::looks_like(text) {
        let (export, warnings) = wsdl::parse(text)?;
        return Ok(Imported::new(Source::Wsdl, export, warnings));
    }
    let value = match serde_json::from_str::<Value>(text) {
        Ok(v) => v,
        // Specs are often YAML; nothing else this reads is.
        Err(json_err) => match serde_yaml_ng::from_str::<Value>(text) {
            Ok(v) if v.is_object() => v,
            _ => return Err(format!("This file isn't valid JSON or YAML: {json_err}")),
        },
    };
    if value.get("schema").and_then(Value::as_str).is_some_and(|s| s.starts_with("reqlo.")) {
        let export = export::parse(text).map_err(|e| e.to_string())?;
        return Ok(Imported::new(Source::Reqlo, export, Vec::new()));
    }
    if postman::looks_like(&value) {
        let (export, warnings) = postman::parse(&value);
        return Ok(Imported::new(Source::Postman, export, warnings));
    }
    if insomnia::looks_like(&value) {
        let (export, warnings) = insomnia::parse(&value);
        return Ok(Imported::new(Source::Insomnia, export, warnings));
    }
    if bruno::looks_like(&value) {
        let c = bruno::parse(&value);
        return Ok(Imported {
            source: Source::Bruno,
            export: c.export,
            warnings: c.warnings,
            environments: c.environments,
        });
    }
    if hoppscotch::looks_like(&value) {
        let (export, warnings) = hoppscotch::parse(&value);
        return Ok(Imported::new(Source::Hoppscotch, export, warnings));
    }
    if har::looks_like(&value) {
        let (export, warnings) = har::parse(&value);
        return Ok(Imported::new(Source::Har, export, warnings));
    }
    if openapi::looks_like(&value) {
        let (export, warnings) = openapi::parse(&value);
        return Ok(Imported::new(Source::OpenApi, export, warnings));
    }
    if value.get("swagger").is_some() {
        return Err("This is a Swagger 2.0 document, and Reqlo imports OpenAPI 3. Convert it first (Swagger \
                    Editor's Edit → Convert to OpenAPI 3, or the swagger2openapi tool), then import the result."
            .into());
    }
    Err("This file isn't a Reqlo export, a Postman collection (v2.1), an Insomnia, Bruno or Hoppscotch export, a HAR file, an OpenAPI 3 spec or a WSDL.".into())
}

/// The parts every converter builds, packed as a collection export; the
/// store gives everything fresh ids on import.
pub(crate) fn collection(collection: Collection, folders: Vec<Folder>, requests: Vec<ApiRequest>) -> Export {
    Export::Collection(CollectionExport {
        schema: "reqlo.collection".into(),
        version: SCHEMA_VERSION,
        exported_at: now_ms(),
        collection,
        folders,
        requests,
    })
}

/// A key of an object, as text when it is a string.
pub(crate) fn str_at<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

/// A value as a field would hold it: strings as they are, nothing as empty,
/// anything else as JSON.
pub(crate) fn text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

pub(crate) fn array<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

pub(crate) fn kv(key: &str, value: String, enabled: bool) -> Kv {
    Kv { enabled, ..Kv::new(key, value) }
}

/// Formats that don't say whether a body is JSON: a guess from its shape.
pub(crate) fn looks_like_json(s: &str) -> bool {
    let t = s.trim();
    (t.starts_with('{') && t.ends_with('}')) || (t.starts_with('[') && t.ends_with(']'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_the_formats_apart() {
        let postman = r#"{"info":{"name":"P","schema":"https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},"item":[]}"#;
        assert_eq!(parse(postman).unwrap().source, Source::Postman);
        let yaml = "openapi: 3.0.3\ninfo:\n  title: Pets\npaths: {}\n";
        assert_eq!(parse(yaml).unwrap().source, Source::OpenApi);
        assert!(parse(r#"{"swagger":"2.0","paths":{}}"#).unwrap_err().contains("Swagger 2.0"));
        assert!(parse(r#"{"schema":"reqlo.collection","version":99}"#).unwrap_err().contains("newer"));
        assert!(parse("just: [text").is_err());
        assert_eq!(parse(r#"{"v":2,"name":"H","folders":[],"requests":[]}"#).unwrap().source, Source::Hoppscotch);
        assert_eq!(parse(r#"{"name":"B","version":"1","items":[],"environments":[]}"#).unwrap().source, Source::Bruno);
        assert!(parse(r#"{"hello":1}"#).unwrap_err().contains("isn't a Reqlo export"));
    }
}
