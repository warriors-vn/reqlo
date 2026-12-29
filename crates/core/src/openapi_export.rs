//! A collection as an OpenAPI 3.1 document: paths, methods, parameters and
//! example bodies. Collections hold example calls, not contracts, so there
//! are no response schemas or types, and the warnings say so. Give it an
//! already redacted export.

use serde_json::{Map, Value, json};

use crate::export::CollectionExport;
use crate::inherit::Ancestors;
use crate::model::{ApiRequest, BodyType, FormDataKind, Kv, Protocol};

pub fn build(e: &CollectionExport) -> (Value, Vec<String>) {
    let mut warnings = vec![
        "An OpenAPI document describes what an API accepts and returns. A collection only holds example calls, so \
         this has paths, methods, parameters and example bodies, but no response schemas, types or required flags."
            .to_owned(),
    ];
    let mut servers: Vec<String> = Vec::new();
    let mut paths: Map<String, Value> = Map::new();
    let mut no_url: Vec<&str> = Vec::new();

    let mut requests: Vec<&ApiRequest> = e.requests.iter().collect();
    requests.sort_by(|a, b| a.position.total_cmp(&b.position).then(a.created_at.cmp(&b.created_at)));
    for r in requests {
        let name = if r.name.trim().is_empty() { "Untitled request" } else { r.name.as_str() };
        if r.protocol != Protocol::Http {
            let kind = if r.protocol == Protocol::Grpc { "gRPC calls" } else { "WebSocket connections" };
            warnings.push(format!("“{name}”: left out; OpenAPI describes HTTP operations, not {kind}."));
            continue;
        }
        let Some(split) = split_url(&r.url) else {
            no_url.push(name);
            continue;
        };
        if let Some(s) = split.server.as_deref().map(|s| server_value(s, &e.collection.defaults.variables))
            && !servers.contains(&s)
        {
            servers.push(s);
        }
        let method = r.method.as_str().to_ascii_lowercase();
        let item = paths.entry(split.path.clone()).or_insert_with(|| json!({}));
        if item.get(&method).is_some() {
            warnings.push(format!(
                "“{name}”: another request already describes {} {}; OpenAPI allows one per method and path, so only \
                 the first was exported.",
                r.method.as_str(),
                split.path
            ));
            continue;
        }
        let ancestors = Ancestors::of(
            r.collection_id.as_deref(),
            r.folder_id.as_deref(),
            std::slice::from_ref(&e.collection),
            &e.folders,
        );
        item[method] = operation(r, name, &split, &ancestors);
    }
    if !no_url.is_empty() {
        let more = if no_url.len() > 3 { "…" } else { "" };
        warnings.push(format!(
            "{} request(s) had no usable URL and were left out: {}{more}.",
            no_url.len(),
            no_url[..no_url.len().min(3)].join(", ")
        ));
    }

    let mut doc = Map::new();
    doc.insert("openapi".into(), json!("3.1.0"));
    let title = if e.collection.name.trim().is_empty() { "Reqlo collection" } else { e.collection.name.as_str() };
    let mut info = json!({ "title": title, "version": "1.0.0" });
    if !e.collection.docs.trim().is_empty() {
        info["description"] = json!(e.collection.docs);
    }
    doc.insert("info".into(), info);
    if !servers.is_empty() {
        doc.insert("servers".into(), servers.iter().map(|url| json!({ "url": url })).collect());
    }
    doc.insert("paths".into(), Value::Object(paths));
    (Value::Object(doc), warnings)
}

/// A `{{var}}` server is filled from the collection's variable when that
/// holds a full URL, so the spec names a real server.
fn server_value(server: &str, variables: &[Kv]) -> String {
    let Some(name) = server.strip_prefix("{{").and_then(|s| s.strip_suffix("}}")) else { return server.into() };
    variables
        .iter()
        .find(|v| v.enabled && v.key == name.trim())
        .map(|v| v.value.trim().trim_end_matches('/'))
        .filter(|v| v.starts_with("http://") || v.starts_with("https://"))
        .map_or_else(|| server.into(), str::to_owned)
}

fn operation(r: &ApiRequest, name: &str, split: &SplitUrl, ancestors: &Ancestors) -> Value {
    let (inherited_headers, inherited_params) = ancestors.contributions();
    let mut parameters: Vec<Value> = split
        .params
        .iter()
        .map(|p| json!({ "name": p, "in": "path", "required": true, "schema": { "type": "string" } }))
        .collect();
    parameters.extend(param_list(&own_wins(inherited_params, &r.query_params), "query"));
    // Content-Type belongs to requestBody's content map, not the parameters.
    parameters.extend(
        param_list(&own_wins(inherited_headers, &r.headers), "header")
            .into_iter()
            .filter(|p| !p["name"].as_str().unwrap_or("").eq_ignore_ascii_case("content-type")),
    );
    let mut op = Map::new();
    op.insert("summary".into(), json!(name));
    op.insert("operationId".into(), json!(operation_id(r, &split.path)));
    if !r.docs.trim().is_empty() {
        op.insert("description".into(), json!(r.docs));
    }
    if !parameters.is_empty() {
        op.insert("parameters".into(), Value::Array(parameters));
    }
    if let Some(body) = body(r) {
        op.insert("requestBody".into(), body);
    }
    // Required, even when nothing is known about the response.
    op.insert(
        "responses".into(),
        json!({ "default": { "description": "No response schema was recorded; Reqlo stores example calls." } }),
    );
    Value::Object(op)
}

/// The request's own rows win over inherited rows of the same name.
fn own_wins(inherited: Vec<Kv>, own: &[Kv]) -> Vec<Kv> {
    let keys: Vec<String> = own.iter().map(|k| k.key.trim().to_lowercase()).collect();
    let mut out: Vec<Kv> = inherited.into_iter().filter(|k| !keys.contains(&k.key.trim().to_lowercase())).collect();
    out.extend(own.iter().cloned());
    out
}

fn param_list(rows: &[Kv], place: &str) -> Vec<Value> {
    rows.iter()
        .filter(|k| k.enabled && !k.key.trim().is_empty())
        .map(|k| {
            let mut p = json!({ "name": k.key, "in": place, "required": false, "schema": { "type": "string" } });
            if !k.value.is_empty() {
                p["example"] = json!(k.value);
            }
            p
        })
        .collect()
}

fn body(r: &ApiRequest) -> Option<Value> {
    let d = &r.body_drafts;
    let example = |mime: &str, value: Value| json!({ "content": { mime: { "example": value } } });
    match r.body_type {
        BodyType::None => None,
        BodyType::Json => (!d.json.trim().is_empty()).then(|| {
            // Invalid JSON stays as text rather than losing the example.
            example("application/json", serde_json::from_str(&d.json).unwrap_or_else(|_| json!(d.json)))
        }),
        BodyType::Xml => (!d.xml.trim().is_empty()).then(|| example("application/xml", json!(d.xml))),
        BodyType::Raw => (!d.raw.trim().is_empty()).then(|| example("text/plain", json!(d.raw))),
        BodyType::UrlEncoded => {
            let rows: Map<String, Value> = d
                .url_encoded
                .iter()
                .filter(|k| k.enabled && !k.key.trim().is_empty())
                .map(|k| (k.key.clone(), json!(k.value)))
                .collect();
            (!rows.is_empty()).then(|| example("application/x-www-form-urlencoded", Value::Object(rows)))
        }
        BodyType::FormData => {
            let rows: Map<String, Value> = d
                .form_data
                .iter()
                .filter(|f| f.enabled && !f.key.trim().is_empty())
                .map(|f| (f.key.clone(), json!(if f.kind == FormDataKind::File { "<file>" } else { &f.value })))
                .collect();
            (!rows.is_empty()).then(|| example("multipart/form-data", Value::Object(rows)))
        }
        BodyType::Graphql => (!d.graphql.query.trim().is_empty()).then(|| {
            example("application/json", json!({ "query": d.graphql.query, "variables": d.graphql.variables }))
        }),
        BodyType::Binary => Some(
            json!({ "content": { "application/octet-stream": { "schema": { "type": "string", "format": "binary" } } } }),
        ),
    }
}

#[derive(Debug, PartialEq)]
struct SplitUrl {
    server: Option<String>,
    path: String,
    params: Vec<String>,
}

/// A URL as server + path. `{{var}}` in the path becomes a `{var}` path
/// parameter; at the very start it stands for the whole base URL, so it
/// becomes the server.
fn split_url(raw: &str) -> Option<SplitUrl> {
    let url = raw.trim();
    if url.is_empty() {
        return None;
    }
    if let Some(rest) = url.strip_prefix("{{")
        && let Some(end) = rest.find("}}")
    {
        let var = rest[..end].trim();
        let path = rest[end + 2..].split(['?', '#']).next().unwrap_or("");
        let (path, params) = path_template(if path.is_empty() { "/" } else { path });
        return Some(SplitUrl { server: Some(format!("{{{{{var}}}}}")), path, params });
    }
    if url.starts_with('/') {
        let (path, params) = path_template(url.split(['?', '#']).next().unwrap_or("/"));
        return Some(SplitUrl { server: None, path, params });
    }
    let parsed = url::Url::parse(url).ok()?;
    let origin = parsed.origin().ascii_serialization();
    // The path from the text itself: the parser would encode {{var}}.
    let after_scheme = url.split_once("://").map_or("", |(_, rest)| rest);
    let path = after_scheme.find('/').map_or("/", |i| &after_scheme[i..]);
    let (path, params) = path_template(path.split(['?', '#']).next().unwrap_or("/"));
    Some(SplitUrl { server: Some(origin), path, params })
}

fn path_template(raw: &str) -> (String, Vec<String>) {
    let mut params = Vec::new();
    let mut out = String::new();
    let mut rest = raw;
    while let Some(open) = rest.find("{{") {
        let Some(close) = rest[open..].find("}}") else { break };
        let name = rest[open + 2..open + close].trim();
        out.push_str(&rest[..open]);
        out.push_str(&format!("{{{name}}}"));
        params.push(name.to_owned());
        rest = &rest[open + close + 2..];
    }
    out.push_str(rest);
    if !out.starts_with('/') {
        out.insert(0, '/');
    }
    (out, params)
}

/// "List all users" → `listAllUsers`.
fn operation_id(r: &ApiRequest, path: &str) -> String {
    let base = if r.name.trim().is_empty() { format!("{} {path}", r.method.as_str()) } else { r.name.clone() };
    let id: String = base
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .enumerate()
        .map(|(i, w)| {
            if i == 0 {
                w.to_lowercase()
            } else {
                let mut c = w.chars();
                c.next().map(|f| f.to_ascii_uppercase().to_string() + c.as_str()).unwrap_or_default()
            }
        })
        .collect();
    if id.is_empty() { format!("{}Operation", r.method.as_str().to_lowercase()) } else { id }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::Export;

    #[test]
    fn splits_urls() {
        let s = split_url("{{baseUrl}}/users/{{id}}?x=1").unwrap();
        assert_eq!(
            (s.server.as_deref(), s.path.as_str(), s.params),
            (Some("{{baseUrl}}"), "/users/{id}", vec!["id".into()])
        );
        let s = split_url("https://api.x.io:8443/a/{{ id }}#f").unwrap();
        assert_eq!((s.server.as_deref(), s.path.as_str()), (Some("https://api.x.io:8443"), "/a/{id}"));
        assert_eq!(split_url("/rel").unwrap().server, None);
        assert_eq!(split_url("not a url"), None);
    }

    #[test]
    fn round_trips_through_the_importer() {
        let spec = r#"{"openapi":"3.0.3","info":{"title":"Pets","description":"All pets."},"servers":[{"url":"https://pets.example/v1"}],
          "paths":{"/pets/{petId}":{"parameters":[{"name":"petId","in":"path","required":true,"example":"p1"}],
            "get":{"summary":"Get pet","description":"One **pet**.","parameters":[{"name":"verbose","in":"query","required":true,"example":"1"}]},
            "post":{"summary":"Update pet","requestBody":{"content":{"application/json":{"example":{"name":"Rex"}}}}}}}}"#;
        let (Export::Collection(first), _) = crate::openapi::parse(&serde_json::from_str(spec).unwrap()) else {
            panic!()
        };
        let (doc, warnings) = build(&first);
        assert_eq!(warnings.len(), 1);
        // {{baseUrl}} is filled from the collection's variable.
        assert_eq!(doc["servers"], json!([{ "url": "https://pets.example/v1" }]));
        let get = &doc["paths"]["/pets/{petId}"]["get"];
        assert_eq!(get["operationId"], "getPet");
        assert_eq!(get["parameters"][0]["in"], "path");
        assert_eq!(get["parameters"][1]["example"], "1");
        assert_eq!(
            doc["paths"]["/pets/{petId}"]["post"]["requestBody"]["content"]["application/json"]["example"],
            json!({"name": "Rex"})
        );

        let (Export::Collection(again), _) = crate::openapi::parse(&doc) else { panic!() };
        assert_eq!(again.collection.docs, "All pets.");
        assert_eq!(again.requests[0].docs, "One **pet**.");
        let names: Vec<_> = again.requests.iter().map(|r| (r.name.as_str(), r.method, r.url.as_str())).collect();
        assert_eq!(
            names,
            [
                ("Get pet", crate::model::HttpMethod::Get, "{{baseUrl}}/pets/{{petId}}"),
                ("Update pet", crate::model::HttpMethod::Post, "{{baseUrl}}/pets/{{petId}}"),
            ]
        );
        assert_eq!(again.requests[1].body_drafts.json, "{\n  \"name\": \"Rex\"\n}");
        assert_eq!(again.collection.defaults.variables[0].value, "https://pets.example/v1");
    }
}
