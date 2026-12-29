//! Hoppscotch exports: a REST collection (or a list of them) with nested
//! `folders` and `requests`, and environment files. Hoppscotch writes
//! variables as `<<name>>`; they become `{{name}}`.

use serde_json::Value;

use crate::export::Export;
use crate::import::{array, collection, kv, looks_like_json, str_at, text};
use crate::model::{
    ApiKeyLocation, ApiRequest, Auth, AuthType, AwsSigV4, BodyDrafts, BodyType, Collection, Folder, FormDataKind,
    FormDataRow, GraphqlBody, HttpMethod, Kv, RequestDefaults, ScriptConfig, new_id,
};

fn is_collection(v: &Value) -> bool {
    v.get("folders").is_some_and(Value::is_array) && v.get("requests").is_some_and(Value::is_array)
}

/// A collection, or a non-empty list of collections.
pub fn looks_like(v: &Value) -> bool {
    match v {
        Value::Array(list) => !list.is_empty() && list.iter().all(is_collection),
        other => is_collection(other),
    }
}

/// `<<name>>` as `{{name}}`.
fn template(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find("<<") {
        out.push_str(&rest[..open]);
        let after = &rest[open + 2..];
        match after.find(">>") {
            Some(close) if close > 0 && after[..close].chars().all(|c| c.is_alphanumeric() || "_.-".contains(c)) => {
                out.push_str(&format!("{{{{{}}}}}", &after[..close]));
                rest = &after[close + 2..];
            }
            _ => {
                out.push_str("<<");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

struct Ctx {
    collection_id: String,
    folders: Vec<Folder>,
    requests: Vec<ApiRequest>,
    warnings: Vec<String>,
    scripted: usize,
}

pub fn parse(v: &Value) -> (Export, Vec<String>) {
    let mut ctx =
        Ctx { collection_id: new_id(), folders: Vec::new(), requests: Vec::new(), warnings: Vec::new(), scripted: 0 };
    let (name, defaults) = match v {
        // Several collections: one folder each, under a collection of their own.
        Value::Array(list) if list.len() > 1 => {
            for (index, c) in list.iter().enumerate() {
                add_folder(&mut ctx, c, None, index);
            }
            ctx.warnings.push(format!("This export has {} collections; each became a top-level folder.", list.len()));
            ("Imported from Hoppscotch".to_owned(), RequestDefaults::default())
        }
        Value::Array(list) => root(&mut ctx, &list[0]),
        one => root(&mut ctx, one),
    };
    if ctx.scripted > 0 {
        ctx.warnings.push(format!(
            "{} script(s) came across switched off, as comments: Hoppscotch's pw.* isn't available in Reqlo, so port \
             them before turning them on.",
            ctx.scripted
        ));
    }
    let doc = Collection { id: ctx.collection_id.clone(), name, defaults, ..Collection::default() };
    (collection(doc, ctx.folders, ctx.requests), ctx.warnings)
}

fn root(ctx: &mut Ctx, c: &Value) -> (String, RequestDefaults) {
    let name = match str_at(c, "name") {
        "" => "Imported from Hoppscotch".to_owned(),
        n => n.to_owned(),
    };
    let mut defaults = defaults(ctx, c, &name);
    if defaults.auth.kind == AuthType::Inherit {
        defaults.auth = Auth::of(AuthType::None);
    }
    walk(ctx, c, None);
    (name, defaults)
}

fn defaults(ctx: &mut Ctx, c: &Value, label: &str) -> RequestDefaults {
    RequestDefaults {
        auth: convert_auth(c.get("auth"), &mut ctx.warnings, label),
        headers: rows(array(c, "headers")),
        query_params: Vec::new(),
        variables: rows(array(c, "variables")),
    }
}

fn add_folder(ctx: &mut Ctx, c: &Value, parent: Option<String>, position: usize) {
    let name = match str_at(c, "name") {
        "" => "Untitled folder".to_owned(),
        n => n.to_owned(),
    };
    let folder = Folder {
        id: new_id(),
        collection_id: ctx.collection_id.clone(),
        parent_folder_id: parent,
        defaults: defaults(ctx, c, &name),
        name,
        position: position as f64,
        docs: str_at(c, "description").trim().into(),
        ..Folder::default()
    };
    let id = folder.id.clone();
    ctx.folders.push(folder);
    walk(ctx, c, Some(id));
}

/// Hoppscotch lists a collection's folders before its requests.
fn walk(ctx: &mut Ctx, c: &Value, folder_id: Option<String>) {
    let folders = array(c, "folders");
    for (index, f) in folders.iter().enumerate() {
        add_folder(ctx, f, folder_id.clone(), index);
    }
    for (index, r) in array(c, "requests").iter().enumerate() {
        let request = convert_request(ctx, r, folder_id.clone(), folders.len() + index);
        ctx.requests.push(request);
    }
}

fn active(r: &Value) -> bool {
    r.get("active").and_then(Value::as_bool).unwrap_or(true)
}

fn rows(list: &[Value]) -> Vec<Kv> {
    list.iter()
        .filter(|r| !str_at(r, "key").is_empty())
        .map(|r| kv(&template(str_at(r, "key")), template(&text(r.get("value").unwrap_or(&Value::Null))), active(r)))
        .collect()
}

fn commented(source: &str) -> ScriptConfig {
    let source = source.trim();
    if source.is_empty() {
        return ScriptConfig::default();
    }
    let lines: Vec<String> = source.lines().map(|l| format!("// {l}")).collect();
    ScriptConfig {
        enabled: false,
        source: format!(
            "// Imported from Hoppscotch: pw.* isn't supported here; port it, then enable.\n{}\n",
            lines.join("\n")
        ),
    }
}

fn convert_request(ctx: &mut Ctx, r: &Value, folder_id: Option<String>, position: usize) -> ApiRequest {
    let name = match str_at(r, "name") {
        "" => "Untitled request".to_owned(),
        n => n.to_owned(),
    };
    // A GraphQL request has a query and a url, and no method.
    if r.get("query").is_some_and(Value::is_string) && r.get("endpoint").is_none() {
        let variables = match str_at(r, "variables").trim() {
            "" => "{\n  \n}".to_owned(),
            v => v.to_owned(),
        };
        return ApiRequest {
            collection_id: Some(ctx.collection_id.clone()),
            folder_id,
            position: position as f64,
            method: HttpMethod::Post,
            url: template(str_at(r, "url")),
            headers: rows(array(r, "headers")),
            body_type: BodyType::Graphql,
            body_drafts: BodyDrafts {
                graphql: GraphqlBody { query: str_at(r, "query").into(), variables, operation_name: String::new() },
                ..BodyDrafts::default()
            },
            auth: convert_auth(r.get("auth"), &mut ctx.warnings, &name),
            name,
            ..ApiRequest::default()
        };
    }
    let method_text = str_at(r, "method").to_uppercase();
    let method = match method_text.as_str() {
        "" => HttpMethod::Get,
        m => HttpMethod::parse(m).unwrap_or_else(|| {
            ctx.warnings.push(format!("“{name}”: the {m} method isn't supported, so it became GET."));
            HttpMethod::Get
        }),
    };
    let (body_type, body_drafts) = convert_body(r.get("body"), &mut ctx.warnings, &name);
    let pre = commented(str_at(r, "preRequestScript"));
    let post = commented(str_at(r, "testScript"));
    ctx.scripted += usize::from(!pre.source.is_empty()) + usize::from(!post.source.is_empty());
    if !array(r, "requestVariables").is_empty() {
        ctx.warnings.push(format!(
            "“{name}”: request variables have no place in Reqlo; set them on its folder or an environment."
        ));
    }
    ApiRequest {
        collection_id: Some(ctx.collection_id.clone()),
        folder_id,
        position: position as f64,
        method,
        url: template(str_at(r, "endpoint")),
        headers: rows(array(r, "headers")),
        query_params: rows(array(r, "params")),
        body_type,
        body_drafts,
        auth: convert_auth(r.get("auth"), &mut ctx.warnings, &name),
        pre_request_script: pre,
        post_response_script: post,
        name,
        ..ApiRequest::default()
    }
}

fn convert_body(body: Option<&Value>, warnings: &mut Vec<String>, label: &str) -> (BodyType, BodyDrafts) {
    let mut drafts = BodyDrafts::default();
    let Some(body) = body else { return (BodyType::None, drafts) };
    let mime = str_at(body, "contentType");
    let content = body.get("body").unwrap_or(&Value::Null);
    match mime {
        "" => (BodyType::None, drafts),
        "application/x-www-form-urlencoded" => {
            // `key: value` lines; a leading # turns one off.
            drafts.url_encoded = text(content)
                .lines()
                .filter_map(|line| {
                    let (enabled, line) = match line.trim().strip_prefix('#') {
                        Some(rest) => (false, rest.trim()),
                        None => (true, line.trim()),
                    };
                    let (k, v) = line.split_once(':')?;
                    (!k.trim().is_empty()).then(|| kv(&template(k.trim()), template(v.trim()), enabled))
                })
                .collect();
            (BodyType::UrlEncoded, drafts)
        }
        "multipart/form-data" => {
            let mut files = 0;
            drafts.form_data = content
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(&[])
                .iter()
                .filter(|p| !str_at(p, "key").is_empty())
                .map(|p| {
                    let is_file = p.get("isFile").and_then(Value::as_bool).unwrap_or(false);
                    files += usize::from(is_file);
                    FormDataRow {
                        key: template(str_at(p, "key")),
                        enabled: active(p),
                        kind: if is_file { FormDataKind::File } else { FormDataKind::Text },
                        value: if is_file {
                            String::new()
                        } else {
                            template(&text(p.get("value").unwrap_or(&Value::Null)))
                        },
                        ..FormDataRow::default()
                    }
                })
                .collect();
            if files > 0 {
                warnings.push(format!(
                    "“{label}”: attach the {files} form-data file(s) again; Hoppscotch exports don't include files."
                ));
            }
            (BodyType::FormData, drafts)
        }
        "application/octet-stream" => {
            warnings.push(format!("“{label}”: choose the body file again; Hoppscotch exports don't include files."));
            (BodyType::Binary, drafts)
        }
        _ => {
            let t = template(&text(content));
            if mime.contains("json") || (mime == "text/plain" && looks_like_json(&t)) {
                drafts.json = t;
                (BodyType::Json, drafts)
            } else if mime.contains("xml") {
                drafts.xml = t;
                (BodyType::Xml, drafts)
            } else {
                drafts.raw = t;
                (BodyType::Raw, drafts)
            }
        }
    }
}

fn convert_auth(auth: Option<&Value>, warnings: &mut Vec<String>, label: &str) -> Auth {
    let Some(auth) = auth.filter(|a| a.is_object()) else { return Auth::of(AuthType::Inherit) };
    if auth.get("authActive").and_then(Value::as_bool) == Some(false) {
        return Auth::of(AuthType::None);
    }
    let field = |key: &str| Some(template(str_at(auth, key))).filter(|s| !s.is_empty());
    match str_at(auth, "authType") {
        "" | "inherit" => Auth::of(AuthType::Inherit),
        "none" => Auth::of(AuthType::None),
        "basic" => Auth { username: field("username"), password: field("password"), ..Auth::of(AuthType::Basic) },
        "digest" => Auth { username: field("username"), password: field("password"), ..Auth::of(AuthType::Digest) },
        "bearer" => Auth { token: field("token"), ..Auth::of(AuthType::Bearer) },
        "api-key" => Auth {
            key: field("key"),
            value: field("value"),
            add_to: Some(if str_at(auth, "addTo") == "QUERY_PARAMS" {
                ApiKeyLocation::Query
            } else {
                ApiKeyLocation::Header
            }),
            ..Auth::of(AuthType::ApiKey)
        },
        "aws-signature" => {
            let text = |key: &str| field(key).unwrap_or_default();
            Auth {
                aws: Some(AwsSigV4 {
                    access_key: text("accessKey"),
                    secret_key: text("secretKey"),
                    region: text("region"),
                    service: text("serviceName"),
                    session_token: field("serviceToken"),
                }),
                ..Auth::of(AuthType::AwsSigV4)
            }
        }
        other => {
            warnings.push(format!("“{label}”: {other} auth isn't supported yet, so it was set to no auth."));
            Auth::of(AuthType::None)
        }
    }
}

/// A Hoppscotch environment export: its name and variables, or `None` when
/// the text is something else. A file with several environments gives
/// the first, and says how many it left.
pub fn read_environment(text_in: &str) -> Option<(String, Vec<Kv>, usize)> {
    let doc: Value = serde_json::from_str(text_in.strip_prefix('\u{feff}').unwrap_or(text_in)).ok()?;
    let is_env = |v: &Value| {
        v.get("variables").and_then(Value::as_array).is_some_and(|vars| vars.iter().all(|x| x.get("key").is_some()))
            && v.get("name").is_some_and(Value::is_string)
            && !is_collection(v)
    };
    let (env, left) = match &doc {
        Value::Array(list) if !list.is_empty() && list.iter().all(is_env) => (&list[0], list.len() - 1),
        one if is_env(one) => (one, 0),
        _ => return None,
    };
    let variables = array(env, "variables")
        .iter()
        .filter(|r| !str_at(r, "key").trim().is_empty())
        .map(|r| {
            let secret = r.get("secret").and_then(Value::as_bool).unwrap_or(false);
            // Newer exports keep `initialValue` and leave `currentValue` local.
            let value = ["value", "initialValue", "currentValue"]
                .iter()
                .find_map(|k| r.get(*k).filter(|v| !v.is_null()))
                .map(|v| template(&text(v)))
                .unwrap_or_default();
            Kv { secret: secret.then_some(true), ..Kv::new(str_at(r, "key").trim(), value) }
        })
        .collect();
    Some((str_at(env, "name").to_owned(), variables, left))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHOP: &str = r#"{
      "v": 2, "name": "Shop",
      "auth": {"authType": "bearer", "authActive": true, "token": "<<token>>"},
      "headers": [{"key": "X-App", "value": "reqlo", "active": true}],
      "folders": [{
        "v": 2, "name": "Users", "folders": [],
        "auth": {"authType": "inherit", "authActive": true}, "headers": [],
        "requests": [{
          "v": "6", "name": "Create", "method": "POST", "endpoint": "<<base>>/users",
          "params": [{"key": "dry", "value": "1", "active": false}],
          "headers": [{"key": "X-Trace", "value": "<<trace>>", "active": true}],
          "auth": {"authType": "inherit", "authActive": true},
          "body": {"contentType": "application/json", "body": "{\"name\": \"<<who>>\"}"},
          "preRequestScript": "", "testScript": "pw.test('ok', () => {})", "requestVariables": []
        }, {
          "v": "6", "name": "Login", "method": "POST", "endpoint": "<<base>>/login",
          "params": [], "headers": [],
          "auth": {"authType": "api-key", "authActive": true, "key": "k", "value": "v", "addTo": "QUERY_PARAMS"},
          "body": {"contentType": "application/x-www-form-urlencoded", "body": "user: ann\n# debug: 1"},
          "preRequestScript": "", "testScript": ""
        }]
      }],
      "requests": [{
        "v": "6", "name": "Upload", "method": "PUT", "endpoint": "https://x/up",
        "params": [], "headers": [],
        "auth": {"authType": "oauth-2", "authActive": true},
        "body": {"contentType": "multipart/form-data", "body": [
          {"key": "note", "value": "hi", "active": true, "isFile": false},
          {"key": "f", "value": [{}], "active": true, "isFile": true}]},
        "preRequestScript": "", "testScript": ""
      }]
    }"#;

    #[test]
    fn converts_a_collection() {
        let v: Value = serde_json::from_str(SHOP).unwrap();
        assert!(looks_like(&v));
        let (Export::Collection(c), warnings) = parse(&v) else { panic!() };
        assert_eq!(c.collection.name, "Shop");
        assert_eq!(c.collection.defaults.auth.token.as_deref(), Some("{{token}}"));
        assert_eq!(c.collection.defaults.headers[0].key, "X-App");
        assert_eq!(c.folders.len(), 1);
        let names: Vec<_> = c.requests.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Create", "Login", "Upload"]);
        let create = &c.requests[0];
        assert_eq!(create.url, "{{base}}/users");
        assert!(!create.query_params[0].enabled);
        assert_eq!(create.headers[0].value, "{{trace}}");
        assert_eq!(create.body_drafts.json, "{\"name\": \"{{who}}\"}");
        assert_eq!(create.auth.kind, AuthType::Inherit);
        assert!(create.post_response_script.source.contains("// pw.test"));
        let login = &c.requests[1];
        assert_eq!(login.auth.add_to, Some(ApiKeyLocation::Query));
        assert_eq!(login.body_drafts.url_encoded.len(), 2);
        assert!(!login.body_drafts.url_encoded[1].enabled);
        assert_eq!(c.requests[2].method, HttpMethod::Put);
        assert_eq!(c.requests[2].body_drafts.form_data[1].kind, FormDataKind::File);
        let w = warnings.join("\n");
        assert!(w.contains("oauth-2 auth") && w.contains("1 form-data file") && w.contains("1 script(s)"), "{w}");
    }

    #[test]
    fn several_collections_become_folders() {
        let v: Value = serde_json::from_str(&format!("[{SHOP}, {SHOP}]")).unwrap();
        let (Export::Collection(c), warnings) = parse(&v) else { panic!() };
        assert_eq!(c.folders.iter().filter(|f| f.parent_folder_id.is_none()).count(), 2);
        assert_eq!(c.requests.len(), 6);
        assert!(warnings.iter().any(|w| w.contains("2 collections")));
    }

    #[test]
    fn reads_an_environment() {
        let text = r#"[{"v": 1, "id": "x", "name": "Prod", "variables": [
            {"key": "base", "value": "https://api", "secret": false},
            {"key": "token", "initialValue": "", "currentValue": "", "secret": true}]},
            {"name": "Dev", "variables": []}]"#;
        let (name, vars, left) = read_environment(text).unwrap();
        assert_eq!((name.as_str(), left), ("Prod", 1));
        assert_eq!(vars[0].value, "https://api");
        assert_eq!(vars[1].secret, Some(true));
        assert!(read_environment(SHOP).is_none());
        assert_eq!(template("<<a>>/<<b.c>> << x >>"), "{{a}}/{{b.c}} << x >>");
    }
}
