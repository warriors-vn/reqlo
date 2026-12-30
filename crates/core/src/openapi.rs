//! OpenAPI 3.0 / 3.1, JSON or YAML: one request per operation, grouped in a
//! folder per first tag, with example bodies built from the schemas. The
//! server goes in a `{{baseUrl}}` collection variable. Each operation's
//! JSON success response schema becomes a JSON Schema test.

use serde_json::{Map, Value};

use crate::export::Export;
use crate::import::{array, collection, kv, str_at, text};
use crate::model::{
    ApiKeyLocation, ApiRequest, AssertionKind, AssertionOperator, AssertionRule, Auth, AuthType, BodyDrafts, BodyType,
    Collection, Folder, FormDataKind, FormDataRow, HttpMethod, Kv, RequestDefaults, new_id,
};

pub fn looks_like(v: &Value) -> bool {
    str_at(v, "openapi").starts_with("3.") && v.get("paths").is_some_and(Value::is_object)
}

const METHODS: [&str; 7] = ["get", "put", "post", "delete", "options", "head", "patch"];

struct Ctx<'a> {
    doc: &'a Value,
    warnings: Vec<String>,
    external_ref_warned: bool,
}

impl<'a> Ctx<'a> {
    /// Follows local `$ref`s (`#/components/...`). External ones are left
    /// unresolved, with one warning.
    fn deref(&mut self, node: &'a Value) -> Option<&'a Value> {
        let mut node = node;
        for _ in 0..20 {
            let Some(r) = node.get("$ref").and_then(Value::as_str) else { return Some(node) };
            let Some(pointer) = r.strip_prefix('#') else {
                if !self.external_ref_warned {
                    self.warnings.push(
                        "This spec refers to other files or URLs with $ref; those aren't followed, so what they \
                         describe was left empty."
                            .into(),
                    );
                    self.external_ref_warned = true;
                }
                return None;
            };
            node = self.doc.pointer(pointer)?;
        }
        None
    }

    fn example(&mut self, schema: &'a Value, depth: usize) -> Value {
        if depth > 6 {
            return Value::Null;
        }
        let Some(schema) = self.deref(schema) else { return Value::Null };
        if let Some(v) = schema.get("example").or_else(|| schema.get("default")) {
            return v.clone();
        }
        if let Some(first) = schema.get("enum").and_then(Value::as_array).and_then(|e| e.first()) {
            return first.clone();
        }
        for key in ["allOf", "oneOf", "anyOf"] {
            if let Some(first) = schema.get(key).and_then(Value::as_array).and_then(|l| l.first()) {
                return self.example(first, depth + 1);
            }
        }
        // 3.1 allows a list of types, such as ["string", "null"].
        let kind = match schema.get("type") {
            Some(Value::Array(list)) => list.iter().filter_map(Value::as_str).find(|t| *t != "null").unwrap_or(""),
            Some(t) => t.as_str().unwrap_or(""),
            None => "",
        };
        if kind == "object" || schema.get("properties").is_some() {
            let mut out = Map::new();
            if let Some(props) = schema.get("properties").and_then(Value::as_object) {
                for (key, prop) in props {
                    out.insert(key.clone(), self.example(prop, depth + 1));
                }
            }
            return Value::Object(out);
        }
        match kind {
            "array" => match schema.get("items") {
                Some(items) => match self.example(items, depth + 1) {
                    Value::Null => Value::Array(vec![]),
                    item => Value::Array(vec![item]),
                },
                None => Value::Array(vec![]),
            },
            "integer" | "number" => Value::from(0),
            "boolean" => Value::Bool(false),
            "string" => Value::String(String::new()),
            _ => Value::Null,
        }
    }

    fn param_value(&mut self, p: &'a Value) -> String {
        if let Some(e) = p.get("example") {
            return text(e);
        }
        match p.get("schema") {
            Some(s) => text(&self.example(s, 0)),
            None => String::new(),
        }
    }

    /// Path-level parameters, overridden by the operation's own.
    fn parameters(&mut self, shared: &'a [Value], own: &'a [Value]) -> Vec<&'a Value> {
        let mut out: Vec<&Value> = Vec::new();
        for raw in shared.iter().chain(own) {
            let Some(p) = self.deref(raw) else { continue };
            let same = |q: &&Value| str_at(q, "in") == str_at(p, "in") && str_at(q, "name") == str_at(p, "name");
            match out.iter().position(same) {
                Some(i) => out[i] = p,
                None => out.push(p),
            }
        }
        out
    }

    /// The schema of the first 2xx JSON response, made to stand alone: the
    /// `$ref`s it reaches are copied in beside it, at the same pointers.
    fn response_schema(&mut self, op: &'a Value) -> Option<Value> {
        let responses = op.get("responses")?.as_object()?;
        let (_, response) = responses.iter().find(|(code, _)| code.starts_with('2'))?;
        let content = self.deref(response)?.get("content")?.as_object()?;
        let media = content.get("application/json").or_else(|| {
            content.iter().find(|(k, _)| k.split(';').next().is_some_and(|t| t.ends_with("+json"))).map(|(_, v)| v)
        })?;
        let mut schema = media.get("schema")?.clone();
        let mut refs = Vec::new();
        collect_refs(&schema, &mut refs);
        let mut i = 0;
        while i < refs.len() {
            if let Some(target) = refs[i].strip_prefix('#').and_then(|p| self.doc.pointer(p)) {
                collect_refs(target, &mut refs);
            }
            i += 1;
        }
        if !refs.is_empty() {
            let mut defs = Value::Object(Map::new());
            for r in &refs {
                let Some(pointer) = r.strip_prefix('#') else { continue };
                let Some(target) = self.doc.pointer(pointer) else { continue };
                put_at(&mut defs, pointer, target.clone());
            }
            if let (Value::Object(s), Value::Object(d)) = (&mut schema, defs) {
                // A bare $ref sits beside the copies; siblings of $ref are
                // fine here, the checker follows it first.
                for (k, v) in d {
                    s.entry(k).or_insert(v);
                }
            }
        }
        Some(schema)
    }

    fn body(&mut self, request_body: Option<&'a Value>, name: &str) -> (BodyType, String, BodyDrafts) {
        let mut drafts = BodyDrafts::default();
        let content =
            request_body.and_then(|b| self.deref(b)).and_then(|b| b.get("content")).and_then(Value::as_object);
        let Some(content) = content else { return (BodyType::None, String::new(), drafts) };
        let json = content.get("application/json").or_else(|| {
            content.iter().find(|(k, _)| k.split(';').next().is_some_and(|t| t.ends_with("+json"))).map(|(_, v)| v)
        });
        if let Some(media) = json {
            let example = match media.get("example") {
                Some(e) => e.clone(),
                None => media.get("schema").map(|s| self.example(s, 0)).unwrap_or_default(),
            };
            let example = if example.is_null() { Value::Object(Map::new()) } else { example };
            let text = serde_json::to_string_pretty(&example).unwrap_or_default();
            drafts.json = text.clone();
            return (BodyType::Json, text, drafts);
        }
        let props = |ctx: &mut Self, key: &str| -> Vec<(String, &'a Value)> {
            content
                .get(key)
                .and_then(|m| m.get("schema"))
                .and_then(|s| ctx.deref(s))
                .and_then(|s| s.get("properties"))
                .and_then(Value::as_object)
                .map(|p| p.iter().map(|(k, v)| (k.clone(), v)).collect())
                .unwrap_or_default()
        };
        if content.contains_key("application/x-www-form-urlencoded") {
            drafts.url_encoded = props(self, "application/x-www-form-urlencoded")
                .into_iter()
                .map(|(key, schema)| {
                    let value = text(&self.example(schema, 0));
                    Kv::new(key, value)
                })
                .collect();
            return (BodyType::UrlEncoded, String::new(), drafts);
        }
        if content.contains_key("multipart/form-data") {
            let mut files = 0;
            drafts.form_data = props(self, "multipart/form-data")
                .into_iter()
                .map(|(key, schema)| {
                    let resolved = self.deref(schema);
                    let is_file = resolved
                        .is_some_and(|s| str_at(s, "format") == "binary" || !str_at(s, "contentMediaType").is_empty());
                    if is_file {
                        files += 1;
                        FormDataRow { key, kind: FormDataKind::File, ..FormDataRow::default() }
                    } else {
                        FormDataRow { key, value: text(&self.example(schema, 0)), ..FormDataRow::default() }
                    }
                })
                .collect();
            if files > 0 {
                self.warnings.push(format!("“{name}”: attach the {files} file field(s); specs don't include files."));
            }
            return (BodyType::FormData, String::new(), drafts);
        }
        if content.contains_key("application/octet-stream") {
            return (BodyType::Binary, String::new(), drafts);
        }
        if let Some((kind, media)) = content.iter().find(|(k, _)| k.contains("xml") || k.starts_with("text/")) {
            let example = media.get("example").map(text).unwrap_or_default();
            let body_type = if kind.contains("xml") { BodyType::Xml } else { BodyType::Raw };
            match body_type {
                BodyType::Xml => drafts.xml = example.clone(),
                _ => drafts.raw = example.clone(),
            }
            return (body_type, example, drafts);
        }
        let kinds: Vec<&str> = content.keys().map(String::as_str).collect();
        if !kinds.is_empty() {
            self.warnings
                .push(format!("“{name}”: {} bodies aren't supported yet, so it was left empty.", kinds.join(", ")));
        }
        (BodyType::None, String::new(), drafts)
    }

    /// The auth of the first security requirement. `security: []` means
    /// none; no `security` at all is left to `fallback`.
    fn auth(&mut self, security: Option<&'a Value>, fallback: AuthType, name: &str) -> Auth {
        let Some(list) = security.and_then(Value::as_array) else { return Auth::of(fallback) };
        let Some(scheme_name) = list.first().and_then(Value::as_object).and_then(|r| r.keys().next()) else {
            return Auth::of(AuthType::None);
        };
        let scheme = self
            .doc
            .pointer("/components/securitySchemes")
            .and_then(|s| s.get(scheme_name))
            .and_then(|s| self.deref(s));
        let Some(scheme) = scheme else { return Auth::of(AuthType::None) };
        let http = str_at(scheme, "scheme").to_ascii_lowercase();
        match (str_at(scheme, "type"), http.as_str()) {
            ("http", "bearer") => Auth { token: Some(String::new()), ..Auth::of(AuthType::Bearer) },
            ("http", "basic") => {
                Auth { username: Some(String::new()), password: Some(String::new()), ..Auth::of(AuthType::Basic) }
            }
            ("apiKey", _) if str_at(scheme, "in") != "cookie" => Auth {
                key: Some(str_at(scheme, "name").into()),
                value: Some(String::new()),
                add_to: Some(if str_at(scheme, "in") == "query" {
                    ApiKeyLocation::Query
                } else {
                    ApiKeyLocation::Header
                }),
                ..Auth::of(AuthType::ApiKey)
            },
            (kind, _) => {
                let kind = if kind.is_empty() { scheme_name.as_str() } else { kind };
                self.warnings.push(format!("“{name}”: {kind} security isn't supported yet, so it was set to no auth."));
                Auth::of(AuthType::None)
            }
        }
    }

    /// The first server, `{name}`s filled from its variables' defaults.
    /// Empty, with a warning, unless it is an absolute URL.
    fn base_url(&mut self) -> String {
        let Some(server) = array(self.doc, "servers").first().filter(|s| !str_at(s, "url").is_empty()) else {
            self.warnings.push(
                "This spec names no server, so {{baseUrl}} is empty; set it in the collection's variables or your \
                 environment."
                    .into(),
            );
            return String::new();
        };
        let raw = str_at(server, "url");
        let mut url = String::new();
        let mut rest = raw;
        while let Some(open) = rest.find('{') {
            let Some(close) = rest[open..].find('}') else { break };
            let name = &rest[open + 1..open + close];
            url.push_str(&rest[..open]);
            match server.get("variables").and_then(|v| v.get(name)).and_then(|v| v.get("default")) {
                Some(d) if !d.is_null() => url.push_str(&text(d)),
                _ => url.push_str(&format!("{{{{{name}}}}}")),
            }
            rest = &rest[open + close + 1..];
        }
        url.push_str(rest);
        let lower = url.to_ascii_lowercase();
        if !(lower.starts_with("http://") || lower.starts_with("https://")) {
            let path = if url.starts_with('/') { url.clone() } else { format!("/{url}") };
            self.warnings.push(format!(
                "The server “{raw}” isn't a full URL, so {{{{baseUrl}}}} is empty; set it to the whole address, such \
                 as https://host{path}."
            ));
            return String::new();
        }
        url.trim_end_matches('/').to_owned()
    }
}

/// `/users/{id}` → `/users/{{id}}`.
/// Every local `$ref` under `node`, each once.
fn collect_refs(node: &Value, out: &mut Vec<String>) {
    match node {
        Value::Object(map) => {
            if let Some(r) = map.get("$ref").and_then(Value::as_str)
                && r.starts_with("#/")
                && !out.iter().any(|o| o == r)
            {
                out.push(r.to_owned());
            }
            map.values().for_each(|v| collect_refs(v, out));
        }
        Value::Array(items) => items.iter().for_each(|v| collect_refs(v, out)),
        _ => {}
    }
}

/// Sets `value` at a JSON pointer, making the objects on the way.
fn put_at(root: &mut Value, pointer: &str, value: Value) {
    let mut node = root;
    let parts: Vec<String> =
        pointer.trim_start_matches('/').split('/').map(|p| p.replace("~1", "/").replace("~0", "~")).collect();
    for (i, part) in parts.iter().enumerate() {
        let Value::Object(map) = node else { return };
        if i + 1 == parts.len() {
            map.insert(part.clone(), value);
            return;
        }
        node = map.entry(part.clone()).or_insert_with(|| Value::Object(Map::new()));
    }
}

fn path_template(path: &str) -> String {
    let mut out = String::new();
    let mut rest = path;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}') else { break };
        out.push_str(&rest[..open]);
        out.push_str(&format!("{{{{{}}}}}", &rest[open + 1..open + close]));
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    out
}

pub fn parse(doc: &Value) -> (Export, Vec<String>) {
    let mut ctx = Ctx { doc, warnings: Vec::new(), external_ref_warned: false };
    let collection_id = new_id();
    let base_url = ctx.base_url();
    let mut folders: Vec<Folder> = Vec::new();
    let mut requests: Vec<ApiRequest> = Vec::new();
    let mut path_vars: Vec<(String, String)> = Vec::new();
    let collection_auth = ctx.auth(doc.get("security"), AuthType::None, "The API");

    if let Some(paths) = doc.get("paths").and_then(Value::as_object) {
        for (path, item) in paths {
            let Some(item) = ctx.deref(item) else { continue };
            let shared = array(item, "parameters");
            for method_key in METHODS {
                let Some(op) = item.get(method_key) else { continue };
                let method = HttpMethod::parse(method_key).unwrap_or_default();
                let name = [str_at(op, "summary"), str_at(op, "operationId")]
                    .into_iter()
                    .find(|s| !s.trim().is_empty())
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_else(|| format!("{} {path}", method.as_str()));

                let folder_id =
                    op.get("tags").and_then(Value::as_array).and_then(|t| t.first()).and_then(Value::as_str).map(
                        |tag| match folders.iter().find(|f| f.name == tag) {
                            Some(f) => f.id.clone(),
                            None => {
                                let f = Folder {
                                    collection_id: collection_id.clone(),
                                    name: tag.into(),
                                    position: folders.len() as f64,
                                    ..Folder::default()
                                };
                                let id = f.id.clone();
                                folders.push(f);
                                id
                            }
                        },
                    );

                let params = ctx.parameters(shared, array(op, "parameters"));
                let (mut query_params, mut headers) = (Vec::new(), Vec::new());
                for p in params {
                    let (place, pname) = (str_at(p, "in"), str_at(p, "name"));
                    let value = ctx.param_value(p);
                    let required = p.get("required").and_then(Value::as_bool).unwrap_or(false);
                    match place {
                        "path" if !value.is_empty() && !path_vars.iter().any(|(k, _)| k == pname) => {
                            path_vars.push((pname.into(), value))
                        }
                        "query" => query_params.push(kv(pname, value, required)),
                        "header" => headers.push(kv(pname, value, required)),
                        _ => {}
                    }
                }
                let (body_type, body, body_drafts) = ctx.body(op.get("requestBody"), &name);
                let auth = ctx.auth(op.get("security"), AuthType::Inherit, &name);
                let assertions = ctx
                    .response_schema(op)
                    .map(|schema| AssertionRule {
                        kind: AssertionKind::Schema,
                        operator: AssertionOperator::Matches,
                        expected: serde_json::to_string_pretty(&schema).unwrap_or_default(),
                        ..AssertionRule::default()
                    })
                    .into_iter()
                    .collect();
                let position = requests.iter().filter(|r| r.folder_id == folder_id).count() as f64;
                requests.push(ApiRequest {
                    collection_id: Some(collection_id.clone()),
                    folder_id,
                    position,
                    name,
                    method,
                    url: format!("{{{{baseUrl}}}}{}", path_template(path)),
                    headers,
                    query_params,
                    body,
                    body_type,
                    body_drafts,
                    auth,
                    docs: str_at(op, "description").trim().into(),
                    assertions,
                    ..ApiRequest::default()
                });
            }
            if item.get("trace").is_some() {
                ctx.warnings.push(format!("“{path}”: TRACE isn't supported, so it was skipped."));
            }
        }
    }

    let mut variables = vec![Kv::new("baseUrl", base_url)];
    variables.extend(path_vars.into_iter().filter(|(k, _)| k != "baseUrl").map(|(k, v)| Kv::new(k, v)));
    let title = str_at(doc.get("info").unwrap_or(&Value::Null), "title").trim();
    let collection_doc = Collection {
        id: collection_id,
        name: if title.is_empty() { "Imported from OpenAPI".into() } else { title.into() },
        defaults: RequestDefaults { auth: collection_auth, variables, ..RequestDefaults::default() },
        docs: str_at(doc.get("info").unwrap_or(&Value::Null), "description").trim().into(),
        ..Collection::default()
    };
    (collection(collection_doc, folders, requests), ctx.warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_text(text: &str) -> (crate::export::CollectionExport, Vec<String>) {
        let value: Value = serde_yaml_ng::from_str(text).unwrap();
        let (export, warnings) = parse(&value);
        let Export::Collection(c) = export else { panic!("expected a collection") };
        (c, warnings)
    }

    const PETS: &str = r##"
openapi: 3.0.3
info: {title: Pet store}
servers:
  - url: https://{region}.pets.example/v1/
    variables: {region: {default: eu}}
security: [{bearer: []}]
components:
  securitySchemes:
    bearer: {type: http, scheme: bearer}
    key: {type: apiKey, in: query, name: api_key}
  parameters:
    Limit: {name: limit, in: query, schema: {type: integer, default: 20}}
  schemas:
    Pet:
      type: object
      required: [name]
      properties:
        id: {type: integer, format: int64}
        name: {type: string, example: Rex}
        tags: {type: array, items: {type: string}}
        owner: {$ref: '#/components/schemas/Owner'}
    Owner:
      allOf: [{type: object, properties: {email: {type: string, enum: [a@b.c]}}}]
paths:
  /pets:
    get:
      tags: [pets]
      summary: List pets
      parameters: [{$ref: '#/components/parameters/Limit'}, {name: X-Trace, in: header, required: true, example: abc}]
      responses:
        '200':
          content:
            application/json: {schema: {type: array, items: {$ref: '#/components/schemas/Pet'}}}
        '404': {description: none}
    post:
      tags: [pets]
      operationId: createPet
      requestBody:
        content:
          application/json: {schema: {$ref: '#/components/schemas/Pet'}}
  /pets/{petId}:
    parameters: [{name: petId, in: path, required: true, schema: {type: string}, example: p1}]
    delete:
      security: []
    put:
      tags: [admin]
      security: [{key: []}]
      requestBody:
        content:
          multipart/form-data:
            schema:
              properties:
                photo: {type: string, format: binary}
                note: {type: string, default: hi}
    trace: {}
"##;

    #[test]
    fn success_response_schemas_become_tests() {
        use crate::check::{JsonBody, Observed, evaluate};
        let (c, _) = parse_text(PETS);
        let list = &c.requests[0];
        assert_eq!(list.assertions.len(), 1);
        assert!(c.requests[1..].iter().all(|r| r.assertions.is_empty()));
        let run = |body: serde_json::Value| {
            let json = JsonBody::Parsed(body);
            let observed = Observed { status: Some(200), headers: &[], duration_ms: 1, json: &json };
            evaluate(&list.assertions, &observed).remove(0)
        };
        let ok = run(serde_json::json!([{"id": 1, "name": "Rex", "owner": {"email": "a@b.c"}}]));
        assert!(ok.passed, "{}", ok.message);
        let bad = run(serde_json::json!([{"id": "1", "owner": {"email": "x"}}]));
        assert!(!bad.passed);
        assert_eq!(
            bad.message,
            "The body doesn't match the schema: $[0].name: is required but missing; $[0].id: should be integer, is \
             string \"1\"; $[0].owner.email: \"x\" isn't one of \"a@b.c\""
        );
    }

    #[test]
    fn converts_a_spec() {
        let (c, warnings) = parse_text(PETS);
        assert_eq!(c.collection.name, "Pet store");
        let vars: Vec<_> = c.collection.defaults.variables.iter().map(|k| (k.key.as_str(), k.value.as_str())).collect();
        assert_eq!(vars, [("baseUrl", "https://eu.pets.example/v1"), ("petId", "p1")]);
        assert_eq!(c.collection.defaults.auth.kind, AuthType::Bearer);
        assert_eq!(c.folders.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["pets", "admin"]);

        let r: Vec<_> = c.requests.iter().map(|r| (r.method, r.name.as_str(), r.url.as_str())).collect();
        assert_eq!(
            r,
            [
                (HttpMethod::Get, "List pets", "{{baseUrl}}/pets"),
                (HttpMethod::Post, "createPet", "{{baseUrl}}/pets"),
                (HttpMethod::Put, "PUT /pets/{petId}", "{{baseUrl}}/pets/{{petId}}"),
                (HttpMethod::Delete, "DELETE /pets/{petId}", "{{baseUrl}}/pets/{{petId}}"),
            ]
        );
        let list = &c.requests[0];
        assert_eq!((list.query_params[0].value.as_str(), list.query_params[0].enabled), ("20", false));
        assert_eq!((list.headers[0].value.as_str(), list.headers[0].enabled), ("abc", true));
        assert_eq!(list.auth.kind, AuthType::Inherit);

        let body: Value = serde_json::from_str(&c.requests[1].body_drafts.json).unwrap();
        assert_eq!(body, serde_json::json!({"id": 0, "name": "Rex", "tags": [""], "owner": {"email": "a@b.c"}}));
        let put = &c.requests[2];
        assert_eq!((put.auth.kind, put.auth.key.as_deref()), (AuthType::ApiKey, Some("api_key")));
        assert_eq!(put.body_drafts.form_data[0].kind, FormDataKind::File);
        assert_eq!(put.body_drafts.form_data[1].value, "hi");
        assert_eq!(c.requests[3].auth.kind, AuthType::None);
        assert_eq!(c.requests[3].folder_id, None);

        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].contains("attach the 1 file") && warnings[1].contains("TRACE"));
    }

    #[test]
    fn a_relative_server_leaves_base_url_empty() {
        let (c, warnings) = parse_text("openapi: 3.1.0\nservers: [{url: /api}]\npaths: {}\n");
        assert_eq!(c.collection.defaults.variables[0].value, "");
        assert!(warnings[0].contains("https://host/api"));
        assert_eq!(c.collection.name, "Imported from OpenAPI");
    }
}
