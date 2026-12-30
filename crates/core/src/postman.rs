//! Postman Collection Format v2.1 (and the near-identical v2.0): folders,
//! requests, bodies, auth and collection variables. Scripts come across
//! on, since `pm.*` runs here, unless they call a part of it that doesn't.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::export::Export;
use crate::import::{array, collection, kv, looks_like_json, str_at, text};
use crate::model::{
    ApiKeyLocation, ApiRequest, Auth, AuthType, AwsSigV4, BodyDrafts, BodyType, Collection, Folder, FormDataKind,
    FormDataRow, GraphqlBody, HttpMethod, JwtAlgorithm, JwtAuth, Kv, MockConfig, MockExample, RequestDefaults,
    ScriptConfig, new_id,
};

pub fn looks_like(v: &Value) -> bool {
    v.get("item").is_some_and(Value::is_array)
        && v.get("info").map(|i| str_at(i, "schema")).is_some_and(|s| s.contains("postman") || s.contains("v2"))
}

struct Ctx {
    collection_id: String,
    folders: Vec<Folder>,
    requests: Vec<ApiRequest>,
    warnings: Vec<String>,
    /// `:name` path variables with the first value seen for each.
    path_vars: BTreeMap<String, String>,
}

pub fn parse(v: &Value) -> (Export, Vec<String>) {
    let info = v.get("info").cloned().unwrap_or_default();
    let name = match str_at(&info, "name") {
        "" => "Imported from Postman",
        n => n,
    };
    let mut ctx = Ctx {
        collection_id: new_id(),
        folders: Vec::new(),
        requests: Vec::new(),
        warnings: Vec::new(),
        path_vars: BTreeMap::new(),
    };
    let shared = Shared::default().with("the collection", v.get("event"));
    if !shared.pre.is_empty() || !shared.post.is_empty() {
        ctx.warnings.push(
            "The collection's scripts were copied into each of its requests, ahead of their own: Reqlo runs \
             scripts per request."
                .into(),
        );
    }
    walk(&mut ctx, array(v, "item"), None, &shared);

    for r in &ctx.requests {
        let mut gaps: Vec<&str> = crate::script::postman_gaps(&r.pre_request_script.source);
        for gap in crate::script::postman_gaps(&r.post_response_script.source) {
            if !gaps.contains(&gap) {
                gaps.push(gap);
            }
        }
        if !gaps.is_empty() {
            ctx.warnings.push(format!(
                "“{}”: its script was turned off because it uses {}, which Reqlo doesn't run yet.",
                r.name,
                gaps.join(", ")
            ));
        }
    }

    let mut variables = kv_rows(array(v, "variable"));
    for (key, value) in std::mem::take(&mut ctx.path_vars) {
        if !variables.iter().any(|k| k.key == key) {
            variables.push(Kv::new(key, value));
        }
    }
    let auth = convert_auth(v.get("auth"), &mut ctx.warnings, name);
    let collection_doc = Collection {
        id: ctx.collection_id.clone(),
        name: name.into(),
        defaults: RequestDefaults { auth, variables, ..RequestDefaults::default() },
        docs: description(info.get("description")),
        ..Collection::default()
    };
    (collection(collection_doc, ctx.folders, ctx.requests), ctx.warnings)
}

/// Collection and folder scripts, which Postman runs before a request's
/// own, each with where it came from.
#[derive(Clone, Default)]
struct Shared {
    pre: Vec<(String, String)>,
    post: Vec<(String, String)>,
}

impl Shared {
    fn with(&self, origin: &str, events: Option<&Value>) -> Shared {
        let mut next = self.clone();
        for (listen, list) in [("prerequest", &mut next.pre), ("test", &mut next.post)] {
            let source = script_text(events, listen);
            if !source.is_empty() {
                list.push((origin.to_owned(), source));
            }
        }
        next
    }
}

fn walk(ctx: &mut Ctx, items: &[Value], parent: Option<String>, shared: &Shared) {
    for (index, item) in items.iter().enumerate() {
        let name = str_at(item, "name");
        // An item with an `item` array, even an empty one, is a folder.
        if let Some(children) = item.get("item").and_then(Value::as_array) {
            let folder = Folder {
                id: new_id(),
                collection_id: ctx.collection_id.clone(),
                parent_folder_id: parent.clone(),
                name: if name.is_empty() { "Untitled folder".into() } else { name.into() },
                position: index as f64,
                defaults: RequestDefaults {
                    auth: convert_auth(item.get("auth"), &mut ctx.warnings, name),
                    ..RequestDefaults::default()
                },
                docs: description(item.get("description")),
                ..Folder::default()
            };
            let id = folder.id.clone();
            ctx.folders.push(folder);
            let inner = shared.with(&format!("the folder “{name}”"), item.get("event"));
            walk(ctx, children, Some(id), &inner);
        } else if let Some(request) = item.get("request") {
            let mut r = convert_request(ctx, name, request, parent.clone(), index);
            r.pre_request_script = convert_script(&shared.pre, script_text(item.get("event"), "prerequest"));
            r.post_response_script = convert_script(&shared.post, script_text(item.get("event"), "test"));
            r.mock = convert_examples(array(item, "response"));
            ctx.requests.push(r);
        }
    }
}

/// Saved example responses become the request's mock examples, the first
/// one the mock (left off).
fn convert_examples(responses: &[Value]) -> MockConfig {
    let mut mock = MockConfig::default();
    for response in responses {
        let headers = kv_rows(array(response, "header"));
        let content_type = headers
            .iter()
            .find(|h| h.key.eq_ignore_ascii_case("content-type"))
            .map(|h| h.value.clone())
            .unwrap_or_else(|| match str_at(response, "_postman_previewlanguage") {
                "json" => "application/json".into(),
                "html" => "text/html".into(),
                "xml" => "application/xml".into(),
                _ => "text/plain".into(),
            });
        let status = response.get("code").and_then(Value::as_u64).and_then(|c| u16::try_from(c).ok()).unwrap_or(200);
        mock.examples.push(MockExample {
            name: str_at(response, "name").trim().into(),
            status,
            content_type,
            body: text(response.get("body").unwrap_or(&Value::Null)),
            ..MockExample::default()
        });
    }
    if let Some(first) = mock.examples.first().map(|e| e.id.clone()) {
        mock.select(&first);
    }
    mock
}

/// A description is a string, or `{content, type}`.
fn description(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.trim().into(),
        Some(Value::Object(o)) => o.get("content").and_then(Value::as_str).unwrap_or("").trim().into(),
        _ => String::new(),
    }
}

fn kv_rows(rows: &[Value]) -> Vec<Kv> {
    rows.iter()
        .filter(|r| !str_at(r, "key").is_empty())
        .map(|r| kv(str_at(r, "key"), text(r.get("value").unwrap_or(&Value::Null)), !disabled(r)))
        .collect()
}

fn disabled(row: &Value) -> bool {
    row.get("disabled").and_then(Value::as_bool).unwrap_or(false)
}

fn convert_request(
    ctx: &mut Ctx,
    name: &str,
    request: &Value,
    folder_id: Option<String>,
    position: usize,
) -> ApiRequest {
    let label = if name.is_empty() { "Untitled request" } else { name };
    // v2.1 allows a request that is just its URL.
    let (method, url_value, headers) = match request {
        Value::String(_) => (HttpMethod::Get, Some(request), Vec::new()),
        _ => (
            HttpMethod::parse(str_at(request, "method")).unwrap_or_else(|| {
                let m = str_at(request, "method");
                if !m.is_empty() {
                    ctx.warnings.push(format!("“{label}”: the {m} method isn't supported, so it became GET."));
                }
                HttpMethod::Get
            }),
            request.get("url"),
            kv_rows(array(request, "header")),
        ),
    };
    let (url, query_params) = convert_url(url_value, &mut ctx.path_vars);
    let (body_type, body, body_drafts) = convert_body(request.get("body"), &mut ctx.warnings, label);
    // A request without auth inherits it, as in Postman.
    let auth = match request.get("auth") {
        None | Some(Value::Null) => Auth::of(AuthType::Inherit),
        some => convert_auth(some, &mut ctx.warnings, label),
    };
    ApiRequest {
        collection_id: Some(ctx.collection_id.clone()),
        folder_id,
        position: position as f64,
        name: label.into(),
        method,
        url,
        headers,
        query_params,
        body,
        body_type,
        body_drafts,
        auth,
        docs: description(request.get("description")),
        ..ApiRequest::default()
    }
}

fn script_text(events: Option<&Value>, listen: &str) -> String {
    let exec = events
        .and_then(Value::as_array)
        .and_then(|list| list.iter().find(|e| str_at(e, "listen") == listen))
        .and_then(|e| e.get("script"))
        .and_then(|s| s.get("exec"));
    let source = match exec {
        Some(Value::Array(lines)) => lines.iter().map(text).collect::<Vec<_>>().join("\n"),
        Some(other) => text(other),
        None => String::new(),
    };
    source.trim().to_owned()
}

fn convert_script(shared: &[(String, String)], own: String) -> ScriptConfig {
    let source = if shared.is_empty() {
        own
    } else {
        let mut parts: Vec<String> = shared.iter().map(|(origin, s)| format!("// From {origin}:\n{s}")).collect();
        if !own.is_empty() {
            parts.push(format!("// This request's own:\n{own}"));
        }
        parts.join("\n\n")
    };
    let source = source.as_str();
    if source.is_empty() {
        return ScriptConfig::default();
    }
    let gaps = crate::script::postman_gaps(source);
    if gaps.is_empty() {
        return ScriptConfig { enabled: true, source: format!("{source}\n") };
    }
    ScriptConfig {
        enabled: false,
        source: format!("// Turned off on import: uses {}, which Reqlo doesn't run yet.\n{source}\n", gaps.join(", ")),
    }
}

fn convert_url(url: Option<&Value>, path_vars: &mut BTreeMap<String, String>) -> (String, Vec<Kv>) {
    let Some(url) = url else { return (String::new(), Vec::new()) };
    if let Value::String(s) = url {
        return (s.clone(), Vec::new());
    }
    let query = kv_rows(array(url, "query"));
    let raw = str_at(url, "raw");
    // Postman writes the query into `raw` and lists it in `query`; the list
    // wins, since it keeps the disabled rows, and the request appends it.
    let mut out = if !raw.is_empty() {
        if query.is_empty() { raw.to_owned() } else { strip_query(raw) }
    } else {
        let join = |key: &str, sep: &str| match url.get(key) {
            Some(Value::Array(parts)) => parts.iter().map(text).collect::<Vec<_>>().join(sep),
            Some(other) => text(other),
            None => String::new(),
        };
        let protocol = str_at(url, "protocol");
        let (host, path) = (join("host", "."), join("path", "/"));
        format!(
            "{}{host}{}",
            if protocol.is_empty() { String::new() } else { format!("{protocol}://") },
            if path.is_empty() { String::new() } else { format!("/{}", path.trim_start_matches('/')) }
        )
    };
    for var in array(url, "variable") {
        let key = str_at(var, "key");
        if key.is_empty() {
            continue;
        }
        out = replace_path_var(&out, key);
        let value = text(var.get("value").unwrap_or(&Value::Null));
        if !value.is_empty() {
            path_vars.entry(key.to_owned()).or_insert(value);
        }
    }
    (out, query)
}

/// `/users/:id/posts` → `/users/{{id}}/posts`, only where `:id` is a whole
/// path segment.
pub(crate) fn replace_path_var(url: &str, key: &str) -> String {
    let needle = format!("/:{key}");
    let mut out = String::with_capacity(url.len());
    let mut rest = url;
    while let Some(at) = rest.find(&needle) {
        let after = &rest[at + needle.len()..];
        out.push_str(&rest[..at]);
        if after.is_empty() || after.starts_with(['/', '?', '#']) {
            out.push_str(&format!("/{{{{{key}}}}}"));
        } else {
            out.push_str(&needle);
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// `https://a.b/x?y=1#frag` → `https://a.b/x#frag`.
fn strip_query(raw: &str) -> String {
    match raw.find('?') {
        None => raw.to_owned(),
        Some(q) => match raw[q..].find('#') {
            None => raw[..q].to_owned(),
            Some(h) => format!("{}{}", &raw[..q], &raw[q + h..]),
        },
    }
}

fn convert_body(body: Option<&Value>, warnings: &mut Vec<String>, label: &str) -> (BodyType, String, BodyDrafts) {
    let mut drafts = BodyDrafts::default();
    let Some(body) = body else { return (BodyType::None, String::new(), drafts) };
    match str_at(body, "mode") {
        "raw" => {
            let raw = str_at(body, "raw").to_owned();
            let language = body.get("options").and_then(|o| o.get("raw")).map(|r| str_at(r, "language")).unwrap_or("");
            let kind = match language {
                "xml" => BodyType::Xml,
                "json" => BodyType::Json,
                _ if looks_like_json(&raw) => BodyType::Json,
                _ => BodyType::Raw,
            };
            match kind {
                BodyType::Json => drafts.json = raw.clone(),
                BodyType::Xml => drafts.xml = raw.clone(),
                _ => drafts.raw = raw.clone(),
            }
            (kind, raw, drafts)
        }
        "urlencoded" => {
            drafts.url_encoded = array(body, "urlencoded")
                .iter()
                .map(|r| kv(str_at(r, "key"), text(r.get("value").unwrap_or(&Value::Null)), !disabled(r)))
                .collect();
            (BodyType::UrlEncoded, String::new(), drafts)
        }
        "formdata" => {
            let mut files = 0;
            drafts.form_data = array(body, "formdata")
                .iter()
                .map(|r| {
                    let is_file = str_at(r, "type") == "file";
                    files += usize::from(is_file);
                    FormDataRow {
                        key: str_at(r, "key").into(),
                        enabled: !disabled(r),
                        kind: if is_file { FormDataKind::File } else { FormDataKind::Text },
                        value: if is_file { String::new() } else { text(r.get("value").unwrap_or(&Value::Null)) },
                        content_type: Some(str_at(r, "contentType").to_owned()).filter(|c| !c.is_empty()),
                        ..FormDataRow::default()
                    }
                })
                .collect();
            if files > 0 {
                warnings.push(format!(
                    "“{label}”: attach the {files} form-data file(s) again; Postman exports don't include files."
                ));
            }
            (BodyType::FormData, String::new(), drafts)
        }
        "graphql" => {
            let g = body.get("graphql").cloned().unwrap_or_default();
            let variables = text(g.get("variables").unwrap_or(&Value::Null));
            drafts.graphql = GraphqlBody {
                query: str_at(&g, "query").into(),
                variables: if variables.is_empty() { "{\n  \n}".into() } else { variables },
                operation_name: String::new(),
            };
            (BodyType::Graphql, String::new(), drafts)
        }
        "file" => {
            warnings.push(format!("“{label}”: choose the body file again; Postman exports don't include files."));
            (BodyType::Binary, String::new(), drafts)
        }
        _ => (BodyType::None, String::new(), drafts),
    }
}

fn convert_auth(auth: Option<&Value>, warnings: &mut Vec<String>, label: &str) -> Auth {
    let Some(auth) = auth.filter(|a| a.is_object()) else { return Auth::of(AuthType::Inherit) };
    let kind = str_at(auth, "type");
    // v2.1 stores fields as [{key, value}], v2.0 as a plain object.
    let field = |key: &str| -> String {
        match auth.get(kind) {
            Some(Value::Array(list)) => list
                .iter()
                .find(|f| str_at(f, "key") == key)
                .map(|f| text(f.get("value").unwrap_or(&Value::Null)))
                .unwrap_or_default(),
            Some(obj @ Value::Object(_)) => text(obj.get(key).unwrap_or(&Value::Null)),
            _ => String::new(),
        }
    };
    match kind {
        "" => Auth::of(AuthType::Inherit),
        "noauth" => Auth::of(AuthType::None),
        "basic" => {
            Auth { username: Some(field("username")), password: Some(field("password")), ..Auth::of(AuthType::Basic) }
        }
        "digest" => {
            Auth { username: Some(field("username")), password: Some(field("password")), ..Auth::of(AuthType::Digest) }
        }
        "bearer" => Auth { token: Some(field("token")), ..Auth::of(AuthType::Bearer) },
        "awsv4" => Auth {
            aws: Some(AwsSigV4 {
                access_key: field("accessKey"),
                secret_key: field("secretKey"),
                region: field("region"),
                service: field("service"),
                session_token: Some(field("sessionToken")).filter(|t| !t.is_empty()),
            }),
            ..Auth::of(AuthType::AwsSigV4)
        },
        "jwt" => {
            let algorithm =
                JwtAlgorithm::ALL.into_iter().find(|a| a.as_str() == field("algorithm")).unwrap_or_default();
            let by_query = field("addTokenTo") == "queryParam";
            Auth {
                jwt: Some(JwtAuth {
                    algorithm,
                    secret: if algorithm.is_hmac() { field("secret") } else { field("privateKey") },
                    secret_base64: field("isSecretBase64Encoded") == "true",
                    payload: field("payload"),
                    header: field("header").trim().trim_start_matches("{}").to_owned(),
                    // Postman leaves the claims as written.
                    issued_at: false,
                    expires_in: 0,
                    add_to: if by_query { ApiKeyLocation::Query } else { ApiKeyLocation::Header },
                    name: if by_query { field("queryParamKey") } else { String::new() },
                    prefix: if by_query { String::new() } else { field("headerPrefix") },
                }),
                ..Auth::of(AuthType::Jwt)
            }
        }
        "apikey" => Auth {
            key: Some(field("key")),
            value: Some(field("value")),
            add_to: Some(if field("in") == "query" { ApiKeyLocation::Query } else { ApiKeyLocation::Header }),
            ..Auth::of(AuthType::ApiKey)
        },
        other => {
            let label = if label.is_empty() { "The collection" } else { label };
            warnings.push(format!("“{label}”: {other} auth isn't supported yet, so it was set to no auth."));
            Auth::of(AuthType::None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_text(text: &str) -> (crate::export::CollectionExport, Vec<String>) {
        let (export, warnings) = parse(&serde_json::from_str(text).unwrap());
        let Export::Collection(c) = export else { panic!("expected a collection") };
        (c, warnings)
    }

    #[test]
    fn converts_folders_requests_and_auth() {
        let (c, warnings) = parse_text(
            r#"{
          "info": {"name": "Shop", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
          "auth": {"type": "bearer", "bearer": [{"key": "token", "value": "{{tok}}"}]},
          "variable": [{"key": "base", "value": "https://api.shop"}],
          "item": [
            {"name": "Users", "item": [
              {"name": "Get user", "request": {
                "method": "get",
                "header": [{"key": "Accept", "value": "application/json"}, {"key": "X-Off", "value": "1", "disabled": true}],
                "url": {"raw": "{{base}}/users/:id?full=1", "host": ["{{base}}"], "path": ["users", ":id"],
                        "query": [{"key": "full", "value": "1"}, {"key": "debug", "value": "1", "disabled": true}],
                        "variable": [{"key": "id", "value": "42"}]}
              }},
              {"name": "Create", "event": [{"listen": "test", "script": {"exec": ["pm.test('ok')"]}},
                                           {"listen": "prerequest", "script": {"exec": ["pm.sendRequest('x')"]}}],
               "request": {"method": "POST", "url": "{{base}}/users", "auth": {"type": "noauth"},
                 "body": {"mode": "raw", "raw": "{\"a\":1}"}}}
            ]},
            {"name": "Upload", "request": {"method": "PUT", "url": "{{base}}/f",
              "auth": {"type": "apikey", "apikey": [{"key": "key", "value": "k"}, {"key": "in", "value": "query"}]},
              "body": {"mode": "formdata", "formdata": [{"key": "doc", "type": "file", "src": "/x"}, {"key": "n", "value": "Ann"}]}}}
          ]
        }"#,
        );
        assert_eq!(c.collection.name, "Shop");
        assert_eq!(c.collection.defaults.auth.token.as_deref(), Some("{{tok}}"));
        let vars: Vec<_> = c.collection.defaults.variables.iter().map(|k| (k.key.as_str(), k.value.as_str())).collect();
        assert_eq!(vars, [("base", "https://api.shop"), ("id", "42")]);
        assert_eq!(c.folders.len(), 1);

        let get = &c.requests[0];
        assert_eq!((get.method, get.url.as_str()), (HttpMethod::Get, "{{base}}/users/{{id}}"));
        assert_eq!(get.folder_id.as_deref(), Some(c.folders[0].id.as_str()));
        assert_eq!(get.collection_id.as_deref(), Some(c.collection.id.as_str()));
        assert_eq!(get.auth.kind, AuthType::Inherit);
        assert_eq!(get.query_params.iter().map(|k| k.enabled).collect::<Vec<_>>(), [true, false]);
        assert!(!get.headers[1].enabled);

        let create = &c.requests[1];
        assert_eq!((create.body_type, create.body_drafts.json.as_str()), (BodyType::Json, "{\"a\":1}"));
        assert_eq!(create.auth.kind, AuthType::None);
        assert!(create.post_response_script.enabled);
        assert_eq!(create.post_response_script.source, "pm.test('ok')\n");
        assert!(!create.pre_request_script.enabled);
        assert_eq!(
            create.pre_request_script.source,
            "// Turned off on import: uses pm.sendRequest, which Reqlo doesn't run yet.\npm.sendRequest('x')\n"
        );

        let upload = &c.requests[2];
        assert_eq!(upload.folder_id, None);
        assert_eq!(upload.auth.add_to, Some(ApiKeyLocation::Query));
        assert_eq!(upload.body_drafts.form_data[0].kind, FormDataKind::File);
        assert_eq!(upload.body_drafts.form_data[1].value, "Ann");

        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].contains("“Upload”"), "{warnings:?}");
        assert!(warnings[1].contains("“Create”: its script was turned off because it uses pm.sendRequest"));
    }

    #[test]
    fn path_variables_match_whole_segments() {
        assert_eq!(replace_path_var("/a/:id/b/:idx?q#f", "id"), "/a/{{id}}/b/:idx?q#f");
        assert_eq!(replace_path_var("/a/:id", "id"), "/a/{{id}}");
        assert_eq!(strip_query("https://a.b/x?y=1#frag"), "https://a.b/x#frag");
    }

    #[test]
    fn collection_and_folder_scripts_run_ahead_of_the_request() {
        let (c, warnings) = parse_text(
            &serde_json::json!({
                "info": {"name": "S", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
                "event": [{"listen": "prerequest", "script": {"exec": ["pm.variables.set('a', 1)"]}}],
                "item": [{"name": "F", "event": [{"listen": "test", "script": {"exec": ["pm.test('f')"]}}],
                    "item": [
                        {"name": "R", "request": {"url": "x"},
                         "event": [{"listen": "test", "script": {"exec": ["pm.test('r')"]}}]},
                        {"name": "Bare", "request": {"url": "y"}}
                    ]}]
            })
            .to_string(),
        );
        assert!(warnings[0].starts_with("The collection's scripts were copied"), "{warnings:?}");
        let r = &c.requests[0];
        assert_eq!(r.pre_request_script.source, "// From the collection:\npm.variables.set('a', 1)\n");
        assert_eq!(
            r.post_response_script.source,
            "// From the folder “F”:\npm.test('f')\n\n// This request's own:\npm.test('r')\n"
        );
        assert!(r.pre_request_script.enabled && r.post_response_script.enabled);
        assert_eq!(c.requests[1].post_response_script.source, "// From the folder “F”:\npm.test('f')\n");
    }
}
