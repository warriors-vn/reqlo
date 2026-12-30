//! The mirror of `postman`: a collection as Postman Collection v2.1, built
//! from the same shapes the importer reads, so a round trip comes back
//! whole. Give it an already redacted export.

use serde_json::{Map, Value, json};

use crate::export::CollectionExport;
use crate::inherit::Ancestors;
use crate::model::{ApiKeyLocation, ApiRequest, Auth, AuthType, BodyType, FormDataKind, Kv, MockExample, Protocol};

pub fn build(e: &CollectionExport) -> (Value, Vec<String>) {
    let mut warnings = Vec::new();
    for f in e.folders.iter().filter(|f| !f.defaults.variables.is_empty()) {
        warnings.push(format!(
            "“{}”: its {} folder variable(s) weren't exported; Postman only has collection variables.",
            f.name,
            f.defaults.variables.len()
        ));
    }
    let mut collection = Map::new();
    collection.insert(
        "info".into(),
        json!({
            "name": e.collection.name,
            "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json",
        }),
    );
    if !e.collection.docs.trim().is_empty() {
        collection["info"]["description"] = json!(e.collection.docs);
    }
    collection.insert("item".into(), Value::Array(items(e, None, &mut warnings)));
    if let Some(auth) = default_auth(&e.collection.defaults.auth) {
        collection.insert("auth".into(), auth);
    }
    let variables = rows(&e.collection.defaults.variables);
    if !variables.is_empty() {
        collection.insert("variable".into(), Value::Array(variables));
    }
    (Value::Object(collection), warnings)
}

fn by_position<T>(list: &mut [&T], key: impl Fn(&T) -> (f64, i64)) {
    list.sort_by(|a, b| {
        let (a, b) = (key(a), key(b));
        a.0.total_cmp(&b.0).then(a.1.cmp(&b.1))
    });
}

fn items(e: &CollectionExport, parent: Option<&str>, warnings: &mut Vec<String>) -> Vec<Value> {
    let mut folders: Vec<_> = e.folders.iter().filter(|f| f.parent_folder_id.as_deref() == parent).collect();
    by_position(&mut folders, |f| (f.position, f.created_at));
    let mut requests: Vec<_> = e.requests.iter().filter(|r| r.folder_id.as_deref() == parent).collect();
    by_position(&mut requests, |r| (r.position, r.created_at));

    let mut out = Vec::new();
    for f in folders {
        // Always an `item` array, even empty: without one the importer reads a request.
        let mut item = Map::new();
        item.insert("name".into(), json!(f.name));
        item.insert("item".into(), Value::Array(items(e, Some(&f.id), warnings)));
        if !f.docs.trim().is_empty() {
            item.insert("description".into(), json!(f.docs));
        }
        if let Some(a) = default_auth(&f.defaults.auth) {
            item.insert("auth".into(), a);
        }
        out.push(Value::Object(item));
    }
    for r in requests {
        if r.protocol != Protocol::Http {
            let kind = if r.protocol == Protocol::Grpc { "gRPC" } else { "WebSocket" };
            warnings.push(format!("“{}”: left out; Postman collection files can't hold {kind} requests.", name(r)));
            continue;
        }
        out.push(request(e, r, warnings));
    }
    out
}

fn name(r: &ApiRequest) -> &str {
    if r.name.trim().is_empty() { "Untitled request" } else { &r.name }
}

fn request(e: &CollectionExport, r: &ApiRequest, warnings: &mut Vec<String>) -> Value {
    // Postman has collection and folder auth but no default headers or
    // params, so those are written onto each request; disabled rows stay,
    // as `disabled: true`.
    let ancestors = Ancestors::of(
        r.collection_id.as_deref(),
        r.folder_id.as_deref(),
        std::slice::from_ref(&e.collection),
        &e.folders,
    );
    let (inherited_headers, inherited_params) = ancestors.contributions();
    let own_headers: Vec<String> = r.headers.iter().map(|h| h.key.trim().to_lowercase()).collect();
    let own_params: Vec<&str> = r.query_params.iter().map(|p| p.key.trim()).collect();
    let mut headers: Vec<Kv> =
        inherited_headers.into_iter().filter(|h| !own_headers.contains(&h.key.trim().to_lowercase())).collect();
    let added = headers.len();
    headers.extend(r.headers.iter().cloned());
    let mut params: Vec<Kv> = inherited_params.into_iter().filter(|p| !own_params.contains(&p.key.trim())).collect();
    params.extend(r.query_params.iter().cloned());

    if added > 0 {
        warnings.push(format!(
            "“{}”: {added} inherited header(s) were written onto the request; Postman has no collection headers.",
            name(r)
        ));
    }
    if r.pre_request_script.enabled || r.post_response_script.enabled {
        warnings.push(format!("“{}”: its scripts weren't exported; Postman's pm.* API is different.", name(r)));
    }

    let mut req = Map::new();
    req.insert("method".into(), json!(r.method.as_str()));
    req.insert("url".into(), url(&r.url, &params));
    req.insert("header".into(), Value::Array(rows(&headers)));
    if let Some(body) = body(r, warnings) {
        req.insert("body".into(), body);
    }
    // The request's own auth: "inherit" writes nothing, which is how
    // Postman says "take the parent's".
    if r.auth.kind == AuthType::Oauth2 {
        warnings.push(format!("“{}”: OAuth 2.0 settings weren't exported; Postman's differ.", name(r)));
    } else if let Some(a) = auth(&r.auth) {
        req.insert("auth".into(), a);
    }
    if !r.docs.trim().is_empty() {
        req.insert("description".into(), json!(r.docs));
    }
    let mut examples = r.mock.examples.clone();
    if examples.is_empty() && !r.mock.body.trim().is_empty() {
        examples.push(MockExample {
            name: crate::status_name(r.mock.status),
            status: r.mock.status,
            content_type: r.mock.content_type.clone(),
            body: r.mock.body.clone(),
            ..MockExample::default()
        });
    }
    let responses: Vec<Value> = examples
        .iter()
        .map(|e| {
            let mut response = json!({
                "name": if e.name.trim().is_empty() { crate::status_name(e.status) } else { e.name.clone() },
                "code": e.status,
                "status": crate::http_reason(e.status),
                "header": [],
                "body": e.body,
            });
            if !e.content_type.trim().is_empty() {
                response["header"] = json!([{ "key": "Content-Type", "value": e.content_type.trim() }]);
            }
            response
        })
        .collect();
    let mut item = json!({ "name": name(r), "request": Value::Object(req) });
    if !responses.is_empty() {
        item["response"] = Value::Array(responses);
    }
    item
}

fn rows(list: &[Kv]) -> Vec<Value> {
    list.iter()
        .filter(|k| !k.key.trim().is_empty())
        .map(|k| {
            let mut row = json!({ "key": k.key, "value": k.value });
            if !k.enabled {
                row["disabled"] = json!(true);
            }
            row
        })
        .collect()
}

/// `raw`, plus its parts when it parses: the importer reads `raw`, other
/// tools read the parts.
fn url(raw_url: &str, params: &[Kv]) -> Value {
    let enabled: Vec<_> = params.iter().filter(|p| p.enabled && !p.key.trim().is_empty()).collect();
    let mut raw = raw_url.to_owned();
    if !enabled.is_empty() {
        let mut q = form_urlencoded::Serializer::new(String::new());
        for p in &enabled {
            q.append_pair(&p.key, &p.value);
        }
        raw.push(if raw.contains('?') { '&' } else { '?' });
        raw.push_str(&q.finish());
    }
    let mut out = json!({ "raw": raw, "query": rows(params) });
    if let Ok(parsed) = url::Url::parse(raw_url)
        && let Some(host) = parsed.host_str()
    {
        // The path from the text itself: the parser would encode {{var}}.
        let after_scheme = raw_url.split_once("://").map_or("", |(_, rest)| rest);
        let path = after_scheme.find('/').map_or("", |i| &after_scheme[i..]);
        let path = path.split(['?', '#']).next().unwrap_or("");
        out["protocol"] = json!(parsed.scheme());
        out["host"] = json!(host.split('.').collect::<Vec<_>>());
        if let Some(port) = parsed.port() {
            out["port"] = json!(port.to_string());
        }
        out["path"] = json!(path.split('/').filter(|s| !s.is_empty()).collect::<Vec<_>>());
    }
    out
}

fn body(r: &ApiRequest, warnings: &mut Vec<String>) -> Option<Value> {
    let d = &r.body_drafts;
    let raw = |text: &str, language: &str| json!({ "mode": "raw", "raw": text, "options": { "raw": { "language": language } } });
    Some(match r.body_type {
        BodyType::None => return None,
        BodyType::Json => raw(&d.json, "json"),
        BodyType::Xml => raw(&d.xml, "xml"),
        BodyType::Raw => raw(&d.raw, "text"),
        BodyType::UrlEncoded => json!({ "mode": "urlencoded", "urlencoded": rows(&d.url_encoded) }),
        BodyType::FormData => {
            let rows: Vec<Value> = d
                .form_data
                .iter()
                .filter(|f| !f.key.trim().is_empty())
                .map(|f| {
                    let file = f.kind == FormDataKind::File;
                    let mut row = json!({
                        "key": f.key,
                        "value": if file { "" } else { f.value.as_str() },
                        "type": if file { "file" } else { "text" },
                    });
                    if !f.enabled {
                        row["disabled"] = json!(true);
                    }
                    row
                })
                .collect();
            json!({ "mode": "formdata", "formdata": rows })
        }
        BodyType::Graphql => json!({
            "mode": "graphql",
            "graphql": { "query": d.graphql.query, "variables": d.graphql.variables },
        }),
        BodyType::Binary => {
            if d.binary.file.is_some() {
                warnings.push(format!("“{}”: its file body was left out; Postman files don't carry it.", name(r)));
            }
            return None;
        }
    })
}

/// On a collection or folder, "none" means "nothing set here", which
/// Postman says by leaving auth out; its `noauth` would stop inheritance.
fn default_auth(a: &Auth) -> Option<Value> {
    if a.kind == AuthType::None { None } else { auth(a) }
}

fn auth(a: &Auth) -> Option<Value> {
    let s = |v: &Option<String>| v.clone().unwrap_or_default();
    Some(match a.kind {
        AuthType::Inherit | AuthType::Oauth2 => return None,
        AuthType::None => json!({ "type": "noauth" }),
        AuthType::Basic => json!({ "type": "basic", "basic": [
            { "key": "username", "value": s(&a.username) },
            { "key": "password", "value": s(&a.password) },
        ]}),
        AuthType::Digest => json!({ "type": "digest", "digest": [
            { "key": "username", "value": s(&a.username) },
            { "key": "password", "value": s(&a.password) },
        ]}),
        AuthType::AwsSigV4 => {
            let aws = a.aws.clone().unwrap_or_default();
            json!({ "type": "awsv4", "awsv4": [
                { "key": "accessKey", "value": aws.access_key },
                { "key": "secretKey", "value": aws.secret_key },
                { "key": "region", "value": aws.region },
                { "key": "service", "value": aws.service },
                { "key": "sessionToken", "value": aws.session_token.unwrap_or_default() },
            ]})
        }
        AuthType::Bearer => json!({ "type": "bearer", "bearer": [{ "key": "token", "value": s(&a.token) }] }),
        AuthType::Jwt => {
            let j = a.jwt.clone().unwrap_or_default();
            let by_query = j.add_to == ApiKeyLocation::Query;
            let (secret, key) =
                if j.algorithm.is_hmac() { (j.secret, String::new()) } else { (String::new(), j.secret) };
            json!({ "type": "jwt", "jwt": [
                { "key": "algorithm", "value": j.algorithm.as_str() },
                { "key": "secret", "value": secret },
                { "key": "privateKey", "value": key },
                { "key": "isSecretBase64Encoded", "value": j.secret_base64 },
                { "key": "payload", "value": j.payload },
                { "key": "header", "value": if j.header.trim().is_empty() { "{}".to_owned() } else { j.header } },
                { "key": "addTokenTo", "value": if by_query { "queryParam" } else { "header" } },
                { "key": "headerPrefix", "value": j.prefix },
                { "key": "queryParamKey", "value": if j.name.is_empty() { "token".to_owned() } else { j.name } },
            ]})
        }
        AuthType::ApiKey => json!({ "type": "apikey", "apikey": [
            { "key": "key", "value": s(&a.key) },
            { "key": "value", "value": s(&a.value) },
            { "key": "in", "value": if a.add_to == Some(ApiKeyLocation::Query) { "query" } else { "header" } },
        ]}),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::Export;

    #[test]
    fn round_trips_through_the_importer() {
        let source = r#"{
          "info": {"name": "Shop", "description": "**Shop** API", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
          "auth": {"type": "bearer", "bearer": [{"key": "token", "value": "{{tok}}"}]},
          "variable": [{"key": "base", "value": "https://api.shop"}],
          "item": [
            {"name": "Users", "description": {"content": "People."}, "item": [
              {"name": "Get", "request": {"method": "GET", "description": "Needs `id`.", "url": {"raw": "https://api.shop/users/:id?full=1",
                "query": [{"key": "full", "value": "1"}, {"key": "off", "value": "1", "disabled": true}],
                "variable": [{"key": "id", "value": "42"}]}},
               "response": [
                 {"name": "Found", "code": 200, "header": [{"key": "Content-Type", "value": "application/json"}], "body": "{\"id\":42}"},
                 {"name": "Missing", "code": 404, "_postman_previewlanguage": "json", "body": "{}"}
               ]},
              {"name": "Empty", "item": []}
            ]},
            {"name": "Upload", "request": {"method": "POST", "url": "{{base}}/f", "auth": {"type": "noauth"},
              "body": {"mode": "formdata", "formdata": [{"key": "doc", "type": "file"}, {"key": "n", "value": "Ann", "disabled": true}]}}}
          ]
        }"#;
        let (Export::Collection(first), _) = crate::postman::parse(&serde_json::from_str(source).unwrap()) else {
            panic!()
        };
        let (doc, warnings) = build(&first);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(doc["item"][0]["item"][1]["request"]["url"]["raw"], "https://api.shop/users/{{id}}?full=1");
        assert_eq!(doc["item"][0]["item"][1]["request"]["url"]["path"], json!(["users", "{{id}}"]));
        assert_eq!(doc["item"][0]["item"][0]["item"], json!([]));
        assert!(doc["item"][0].get("auth").is_none(), "a folder with nothing set stays inheriting");

        let (Export::Collection(again), _) = crate::postman::parse(&doc) else { panic!() };
        assert_eq!(again.collection.name, "Shop");
        assert_eq!(again.collection.docs, "**Shop** API");
        assert_eq!(again.folders.iter().find(|f| f.name == "Users").map(|f| f.docs.as_str()), Some("People."));
        assert_eq!(again.requests.iter().find(|r| r.name == "Get").map(|r| r.docs.as_str()), Some("Needs `id`."));
        assert_eq!(again.collection.defaults.auth.token.as_deref(), Some("{{tok}}"));
        let get = again.requests.iter().find(|r| r.name == "Get").unwrap();
        let examples: Vec<(&str, u16, &str, &str)> = get
            .mock
            .examples
            .iter()
            .map(|e| (e.name.as_str(), e.status, e.content_type.as_str(), e.body.as_str()))
            .collect();
        assert_eq!(
            examples,
            [("Found", 200, "application/json", "{\"id\":42}"), ("Missing", 404, "application/json", "{}")]
        );
        assert_eq!((get.mock.status, get.mock.body.as_str(), get.mock.enabled), (200, "{\"id\":42}", false));
        assert_eq!(again.folders.len(), 2);
        let strip = |r: &ApiRequest| {
            (
                r.name.clone(),
                r.method,
                r.url.clone(),
                r.auth.kind,
                r.query_params.iter().map(|k| (k.key.clone(), k.enabled)).collect::<Vec<_>>(),
                r.body_drafts.form_data.iter().map(|f| (f.key.clone(), f.kind, f.enabled)).collect::<Vec<_>>(),
            )
        };
        assert_eq!(
            again.requests.iter().map(strip).collect::<Vec<_>>(),
            first.requests.iter().map(strip).collect::<Vec<_>>()
        );
    }

    #[test]
    fn keeps_the_port_in_the_url_parts() {
        let url = super::url("http://127.0.0.1:8769/users/1", &[]);
        assert_eq!(url["port"], "8769");
        assert_eq!(url["host"], json!(["127", "0", "0", "1"]));
        assert!(super::url("https://api.shop/x", &[]).get("port").is_none());
    }
}
