//! Bruno collections, in either shape Bruno keeps them: a folder of `.bru`
//! files (`bruno.json` names it, `folder.bru` and `collection.bru` hold a
//! folder's settings, `environments/*.bru` its environments), or the JSON
//! its "Export collection" writes. The folder is first read into the JSON
//! export's shape, so one converter handles both.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::export::Export;
use crate::import::{array, collection, kv, looks_like_json, str_at, text};
use crate::model::{
    ApiKeyLocation, ApiRequest, AssertionKind, AssertionOperator, AssertionRule, Auth, AuthType, AwsSigV4, BodyDrafts,
    BodyType, Collection, Environment, ExtractRule, Folder, FormDataKind, FormDataRow, GraphqlBody, HttpMethod, Kv,
    RequestDefaults, ScriptConfig, new_id,
};
use crate::postman::replace_path_var;

/// A Bruno export: an `items` tree with Bruno's request shape.
pub fn looks_like(v: &Value) -> bool {
    v.get("items").is_some_and(Value::is_array)
        && v.get("info").is_none()
        && (v.get("brunoConfig").is_some() || v.get("environments").is_some_and(Value::is_array))
}

pub struct Converted {
    pub export: Export,
    pub environments: Vec<Environment>,
    pub warnings: Vec<String>,
}

// ---- the .bru text format ----

/// One block of a `.bru` file: `name { … }` holding `key: value` lines or
/// text, or `name [ … ]` holding a list.
#[derive(Debug, Clone, PartialEq)]
enum Block {
    /// Rows in order; a `~` before the key turns the row off.
    Dict(Vec<(String, String, bool)>),
    Text(String),
    List(Vec<String>),
}

/// Blocks whose contents are text, kept as written.
fn is_text_block(name: &str) -> bool {
    name.starts_with("body:") && !matches!(name, "body:form-urlencoded" | "body:multipart-form")
        || name.starts_with("script:")
        || matches!(name, "tests" | "docs")
}

fn parse_bru(text: &str) -> Vec<(String, Block)> {
    let mut blocks = Vec::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let line = line.trim_end();
        if let Some(name) = line.strip_suffix(" {").or_else(|| line.strip_suffix('{')).map(str::trim) {
            let body: Vec<&str> = lines.by_ref().take_while(|l| l.trim_end() != "}").collect();
            let block = if is_text_block(name) {
                let text: Vec<&str> = body.iter().map(|l| l.strip_prefix("  ").unwrap_or(l)).collect();
                Block::Text(text.join("\n").trim_matches('\n').to_owned())
            } else {
                Block::Dict(body.iter().filter_map(|l| dict_row(l)).collect())
            };
            blocks.push((name.to_owned(), block));
        } else if let Some(name) = line.strip_suffix(" [").or_else(|| line.strip_suffix('[')).map(str::trim) {
            let items = lines
                .by_ref()
                .take_while(|l| l.trim_end() != "]")
                .map(|l| l.trim().trim_end_matches(',').to_owned())
                .filter(|l| !l.is_empty())
                .collect();
            blocks.push((name.to_owned(), Block::List(items)));
        }
    }
    blocks
}

fn dict_row(line: &str) -> Option<(String, String, bool)> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let (enabled, line) = match line.strip_prefix('~') {
        Some(rest) => (false, rest),
        None => (true, line),
    };
    // A key may be quoted, to hold a colon.
    let (key, value) = if let Some(rest) = line.strip_prefix('"') {
        let end = rest.find('"')?;
        (rest[..end].to_owned(), rest[end + 1..].trim_start().strip_prefix(':')?.trim().to_owned())
    } else {
        let (k, v) = line.split_once(':')?;
        (k.trim().to_owned(), v.trim().to_owned())
    };
    Some((key, value, enabled))
}

fn dict<'a>(blocks: &'a [(String, Block)], name: &str) -> &'a [(String, String, bool)] {
    match blocks.iter().find(|(n, _)| n == name) {
        Some((_, Block::Dict(rows))) => rows,
        _ => &[],
    }
}

fn block_text(blocks: &[(String, Block)], name: &str) -> String {
    match blocks.iter().find(|(n, _)| n == name) {
        Some((_, Block::Text(t))) => t.clone(),
        _ => String::new(),
    }
}

fn field(rows: &[(String, String, bool)], key: &str) -> String {
    rows.iter().find(|(k, _, _)| k == key).map(|(_, v, _)| v.clone()).unwrap_or_default()
}

fn rows_json(rows: &[(String, String, bool)]) -> Value {
    rows.iter().map(|(k, v, on)| json!({"name": k, "value": v, "enabled": on})).collect()
}

const METHODS: [&str; 9] = ["get", "post", "put", "patch", "delete", "options", "head", "connect", "trace"];

/// The request settings a `.bru` file holds, as the export writes them.
fn request_json(blocks: &[(String, Block)]) -> Value {
    let (method, line) = METHODS
        .iter()
        .find_map(|m| {
            let rows = dict(blocks, m);
            blocks.iter().any(|(n, _)| n == m).then(|| (m.to_uppercase(), rows))
        })
        .unwrap_or_else(|| ("GET".into(), &[]));
    let mut params: Vec<Value> = Vec::new();
    for (kind, block) in [("query", "params:query"), ("path", "params:path")] {
        for (k, v, on) in dict(blocks, block) {
            params.push(json!({"name": k, "value": v, "enabled": on, "type": kind}));
        }
    }
    let multipart: Vec<Value> = dict(blocks, "body:multipart-form")
        .iter()
        .map(|(k, v, on)| match v.strip_prefix("@file(").and_then(|f| f.strip_suffix(')')) {
            Some(file) => json!({"name": k, "value": [file], "enabled": on, "type": "file"}),
            None => json!({"name": k, "value": v, "enabled": on, "type": "text"}),
        })
        .collect();
    let auth_mode = field(line, "auth");
    let auth_rows = |kind: &str| {
        let rows = dict(blocks, &format!("auth:{kind}"));
        Value::Object(rows.iter().map(|(k, v, _)| (k.clone(), Value::String(v.clone()))).collect())
    };
    json!({
        "method": method,
        "url": field(line, "url"),
        "params": params,
        "headers": rows_json(dict(blocks, "headers")),
        "body": {
            "mode": match field(line, "body").as_str() { "" => "none".to_owned(), m => m.to_owned() },
            "json": block_text(blocks, "body:json"),
            "text": block_text(blocks, "body:text"),
            "xml": block_text(blocks, "body:xml"),
            "formUrlEncoded": rows_json(dict(blocks, "body:form-urlencoded")),
            "multipartForm": multipart,
            "graphql": {"query": block_text(blocks, "body:graphql"), "variables": block_text(blocks, "body:graphql:vars")},
        },
        "auth": {
            "mode": match auth_mode.as_str() { "" => "none".to_owned(), m => m.to_owned() },
            "basic": auth_rows("basic"),
            "bearer": auth_rows("bearer"),
            "apikey": auth_rows("apikey"),
            "awsv4": auth_rows("awsv4"),
            "digest": auth_rows("digest"),
        },
        "script": {"req": block_text(blocks, "script:pre-request"), "res": block_text(blocks, "script:post-response")},
        "vars": {"req": rows_json(dict(blocks, "vars:pre-request")), "res": rows_json(dict(blocks, "vars:post-response"))},
        "assertions": rows_json(dict(blocks, "assert")),
        "tests": block_text(blocks, "tests"),
        "docs": block_text(blocks, "docs"),
    })
}

/// Reads a Bruno collection folder: `files` are the folder's `.bru` files
/// and `bruno.json`, each as its path inside the folder (with `/`) and
/// its text.
pub fn parse_folder(files: &[(String, String)]) -> Converted {
    let config: Value = files
        .iter()
        .find(|(p, _)| p == "bruno.json")
        .and_then(|(_, t)| serde_json::from_str(t).ok())
        .unwrap_or_default();
    let mut root = Map::new();
    root.insert("name".into(), Value::String(str_at(&config, "name").to_owned()));
    root.insert("brunoConfig".into(), config.clone());

    let mut environments = Vec::new();
    // Folders by path, each with its items; "" is the collection.
    let mut folders: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
    folders.insert(String::new(), Map::new());
    let mut sorted: Vec<&(String, String)> = files.iter().filter(|(p, _)| p.ends_with(".bru")).collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    for (path, text) in sorted {
        let blocks = parse_bru(text);
        let (dir, file) = path.rsplit_once('/').unwrap_or(("", path));
        if dir == "environments" {
            let mut variables: Vec<Value> = dict(&blocks, "vars")
                .iter()
                .map(|(k, v, on)| json!({"name": k, "value": v, "enabled": on, "secret": false}))
                .collect();
            if let Some((_, Block::List(secrets))) = blocks.iter().find(|(n, _)| n == "vars:secret") {
                for name in secrets {
                    let (on, name) = match name.strip_prefix('~') {
                        Some(n) => (false, n),
                        None => (true, name.as_str()),
                    };
                    variables.push(json!({"name": name, "value": "", "enabled": on, "secret": true}));
                }
            }
            environments.push(json!({"name": file.trim_end_matches(".bru"), "variables": variables}));
            continue;
        }
        // Every folder up the path exists, even one with no folder.bru.
        let mut at = String::new();
        for part in dir.split('/').filter(|p| !p.is_empty()) {
            at = if at.is_empty() { part.to_owned() } else { format!("{at}/{part}") };
            folders.entry(at.clone()).or_default();
        }
        let meta = dict(&blocks, "meta");
        if file == "folder.bru" || (file == "collection.bru" && dir.is_empty()) {
            let folder = folders.entry(dir.to_owned()).or_default();
            let mut request = request_json(&blocks);
            // A folder's auth block is `auth { mode: … }`.
            let mode = field(dict(&blocks, "auth"), "mode");
            if !mode.is_empty() {
                request["auth"]["mode"] = Value::String(mode);
            }
            folder.insert("root".into(), json!({"request": request, "docs": block_text(&blocks, "docs")}));
            if !field(meta, "name").is_empty() {
                folder.insert("name".into(), Value::String(field(meta, "name")));
            }
            if let Ok(seq) = field(meta, "seq").parse::<f64>() {
                folder.insert("seq".into(), json!(seq));
            }
            continue;
        }
        let kind = match field(meta, "type").as_str() {
            "graphql" => "graphql-request",
            _ => "http-request",
        };
        let name = match field(meta, "name") {
            n if n.is_empty() => file.trim_end_matches(".bru").to_owned(),
            n => n,
        };
        let item = json!({
            "type": kind,
            "name": name,
            "seq": field(meta, "seq").parse::<f64>().unwrap_or(0.0),
            "request": request_json(&blocks),
        });
        let folder = folders.entry(dir.to_owned()).or_default();
        folder.entry("items").or_insert_with(|| Value::Array(Vec::new())).as_array_mut().unwrap().push(item);
    }
    // Nest the folders, deepest first, into their parents.
    let paths: Vec<String> = folders.keys().filter(|p| !p.is_empty()).cloned().collect();
    for path in paths.iter().rev() {
        let mut folder = folders.remove(path).unwrap_or_default();
        let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
        folder.entry("name").or_insert_with(|| Value::String(name.to_owned()));
        folder.insert("type".into(), Value::String("folder".into()));
        folder.entry("items").or_insert_with(|| Value::Array(Vec::new()));
        let parent = folders.entry(parent.to_owned()).or_default();
        parent.entry("items").or_insert_with(|| Value::Array(Vec::new())).as_array_mut().unwrap().push(folder.into());
    }
    let top = folders.remove("").unwrap_or_default();
    root.insert("items".into(), top.get("items").cloned().unwrap_or_else(|| Value::Array(Vec::new())));
    if let Some(r) = top.get("root") {
        root.insert("root".into(), r.clone());
    }
    root.insert("environments".into(), Value::Array(environments));
    let mut converted = parse(&Value::Object(root));
    if files.iter().all(|(p, _)| p != "bruno.json") {
        converted.warnings.insert(0, "There was no bruno.json, so the collection is named after nothing.".into());
    }
    converted
}

// ---- the export's JSON ----

struct Ctx {
    collection_id: String,
    folders: Vec<Folder>,
    requests: Vec<ApiRequest>,
    warnings: Vec<String>,
    path_vars: BTreeMap<String, String>,
    scripted: usize,
}

pub fn parse(v: &Value) -> Converted {
    let mut ctx = Ctx {
        collection_id: new_id(),
        folders: Vec::new(),
        requests: Vec::new(),
        warnings: Vec::new(),
        path_vars: BTreeMap::new(),
        scripted: 0,
    };
    walk(&mut ctx, array(v, "items"), None);
    let name = match str_at(v, "name") {
        "" => "Imported from Bruno",
        n => n,
    };
    let mut defaults = folder_defaults(&mut ctx, v.get("root"), name);
    if defaults.auth.kind == AuthType::Inherit {
        defaults.auth = Auth::of(AuthType::None);
    }
    for (key, value) in std::mem::take(&mut ctx.path_vars) {
        if !defaults.variables.iter().any(|k| k.key == key) {
            defaults.variables.push(Kv::new(key, value));
        }
    }
    if ctx.scripted > 0 {
        ctx.warnings.push(format!(
            "{} script(s) came across switched off, as comments: Bruno's bru.* and res.* aren't available in Reqlo, \
             so port them before turning them on.",
            ctx.scripted
        ));
    }
    let environments = array(v, "environments")
        .iter()
        .map(|env| Environment {
            name: match str_at(env, "name") {
                "" => "Bruno environment".into(),
                n => n.into(),
            },
            variables: array(env, "variables")
                .iter()
                .filter(|r| !str_at(r, "name").is_empty())
                .map(|r| {
                    let secret = r.get("secret").and_then(Value::as_bool).unwrap_or(false);
                    Kv {
                        secret: secret.then_some(true),
                        ..kv(str_at(r, "name"), text(r.get("value").unwrap_or(&Value::Null)), enabled(r))
                    }
                })
                .collect(),
            ..Environment::default()
        })
        .collect::<Vec<_>>();
    let blank_secrets = environments.iter().flat_map(|e| &e.variables).filter(|k| k.secret == Some(true)).count();
    if blank_secrets > 0 {
        ctx.warnings.push(format!(
            "Bruno keeps secret values out of its files, so {blank_secrets} secret variable(s) came across empty. Fill \
             them in."
        ));
    }
    let collection_doc = Collection {
        id: ctx.collection_id.clone(),
        name: name.into(),
        docs: root_docs(v.get("root")),
        defaults,
        ..Collection::default()
    };
    Converted { export: collection(collection_doc, ctx.folders, ctx.requests), environments, warnings: ctx.warnings }
}

fn root_docs(root: Option<&Value>) -> String {
    root.map(|r| str_at(r, "docs").trim().to_owned()).unwrap_or_default()
}

fn enabled(r: &Value) -> bool {
    r.get("enabled").and_then(Value::as_bool).unwrap_or(true)
}

fn rows(list: &[Value]) -> Vec<Kv> {
    list.iter()
        .filter(|r| !str_at(r, "name").is_empty())
        .map(|r| kv(str_at(r, "name"), text(r.get("value").unwrap_or(&Value::Null)), enabled(r)))
        .collect()
}

/// A folder's (or the collection's) headers, auth and variables.
fn folder_defaults(ctx: &mut Ctx, root: Option<&Value>, label: &str) -> RequestDefaults {
    let Some(request) = root.and_then(|r| r.get("request")) else {
        return RequestDefaults { auth: Auth::of(AuthType::Inherit), ..RequestDefaults::default() };
    };
    let variables = request.get("vars").map(|v| rows(array(v, "req"))).unwrap_or_default();
    let script = request.get("script");
    let has_script = ["req", "res"].iter().any(|k| script.is_some_and(|s| !str_at(s, k).trim().is_empty()))
        || !str_at(request, "tests").trim().is_empty();
    if has_script {
        ctx.warnings.push(format!("“{label}”: its folder-level scripts and tests weren't imported."));
    }
    RequestDefaults {
        auth: convert_auth(request.get("auth"), &mut ctx.warnings, label),
        headers: rows(array(request, "headers")),
        query_params: Vec::new(),
        variables,
    }
}

fn walk(ctx: &mut Ctx, items: &[Value], folder_id: Option<String>) {
    let mut items: Vec<&Value> = items.iter().collect();
    items.sort_by(|a, b| seq(a).total_cmp(&seq(b)));
    for (index, item) in items.into_iter().enumerate() {
        let name = str_at(item, "name");
        match str_at(item, "type") {
            "folder" => {
                let label = if name.is_empty() { "Untitled folder" } else { name };
                let defaults = folder_defaults(ctx, item.get("root"), label);
                let folder = Folder {
                    id: new_id(),
                    collection_id: ctx.collection_id.clone(),
                    parent_folder_id: folder_id.clone(),
                    name: label.into(),
                    position: index as f64,
                    defaults,
                    docs: root_docs(item.get("root")),
                    ..Folder::default()
                };
                let id = folder.id.clone();
                ctx.folders.push(folder);
                walk(ctx, array(item, "items"), Some(id));
            }
            "http-request" | "graphql-request" => {
                let request = convert_request(ctx, item, folder_id.clone(), index);
                ctx.requests.push(request);
            }
            other => ctx.warnings.push(format!(
                "“{name}”: Bruno's {} items aren't supported, so it was left out.",
                if other.is_empty() { "untyped" } else { other }
            )),
        }
    }
}

fn seq(item: &Value) -> f64 {
    item.get("seq").and_then(Value::as_f64).unwrap_or(f64::MAX)
}

fn convert_request(ctx: &mut Ctx, item: &Value, folder_id: Option<String>, position: usize) -> ApiRequest {
    let name = match str_at(item, "name") {
        "" => "Untitled request".to_owned(),
        n => n.to_owned(),
    };
    let r = item.get("request").cloned().unwrap_or_default();
    let method_text = str_at(&r, "method").to_uppercase();
    let method = match method_text.as_str() {
        "" => HttpMethod::Get,
        m => HttpMethod::parse(m).unwrap_or_else(|| {
            ctx.warnings.push(format!("“{name}”: the {m} method isn't supported, so it became GET."));
            HttpMethod::Get
        }),
    };
    // Query params are in the URL as well as listed; the list wins, since
    // it keeps the disabled ones.
    let params = array(&r, "params");
    let query: Vec<Kv> = rows(&params.iter().filter(|p| str_at(p, "type") != "path").cloned().collect::<Vec<_>>());
    let mut url = str_at(&r, "url").to_owned();
    if !query.is_empty()
        && let Some(q) = url.find('?')
    {
        url.truncate(q);
    }
    for p in params.iter().filter(|p| str_at(p, "type") == "path") {
        let key = str_at(p, "name");
        url = replace_path_var(&url, key);
        let value = text(p.get("value").unwrap_or(&Value::Null));
        if !value.is_empty() {
            ctx.path_vars.entry(key.to_owned()).or_insert(value);
        }
    }
    let (body_type, body_drafts) = convert_body(r.get("body"), str_at(item, "type"), &mut ctx.warnings, &name);
    let script = r.get("script").cloned().unwrap_or_default();
    let tests = str_at(&r, "tests");
    let pre = commented(str_at(&script, "req"));
    let mut post_source = str_at(&script, "res").trim().to_owned();
    if !tests.trim().is_empty() {
        if !post_source.is_empty() {
            post_source.push_str("\n\n");
        }
        post_source.push_str(tests.trim());
    }
    let post = commented(&post_source);
    ctx.scripted += usize::from(pre.enabled || !pre.source.is_empty()) + usize::from(!post.source.is_empty());

    let vars = r.get("vars").cloned().unwrap_or_default();
    if !array(&vars, "req").is_empty() {
        ctx.warnings.push(format!(
            "“{name}”: request variables have no place in Reqlo; set them on its folder or an environment."
        ));
    }
    let mut extracts = Vec::new();
    for v in array(&vars, "res") {
        let (key, value) = (str_at(v, "name"), text(v.get("value").unwrap_or(&Value::Null)));
        match value.trim().strip_prefix("res.body").map(|p| p.trim_start_matches('.')) {
            Some(path) => extracts.push(ExtractRule {
                path: path.to_owned(),
                variable_name: key.to_owned(),
                enabled: enabled(v),
                ..ExtractRule::default()
            }),
            None => ctx.warnings.push(format!(
                "“{name}”: the variable {key} is set from {value}, which isn't a response body path, so it was left out."
            )),
        }
    }
    let mut assertions = Vec::new();
    for a in array(&r, "assertions") {
        let (target, rule) = (str_at(a, "name"), text(a.get("value").unwrap_or(&Value::Null)));
        match assertion(target, &rule) {
            Some(mut x) => {
                x.enabled = enabled(a);
                assertions.push(x);
            }
            None => ctx.warnings.push(format!("“{name}”: the assertion {target}: {rule} has no match in Reqlo.")),
        }
    }
    let auth = match r.get("auth") {
        None | Some(Value::Null) => Auth::of(AuthType::Inherit),
        some => convert_auth(some, &mut ctx.warnings, &name),
    };
    ApiRequest {
        collection_id: Some(ctx.collection_id.clone()),
        folder_id,
        position: position as f64,
        method,
        url,
        headers: rows(array(&r, "headers")),
        query_params: query,
        body: String::new(),
        body_type,
        body_drafts,
        auth,
        extracts,
        assertions,
        pre_request_script: pre,
        post_response_script: post,
        docs: str_at(&r, "docs").trim().into(),
        name,
        ..ApiRequest::default()
    }
}

/// `res.status: eq 200` and its kind as a Reqlo assertion.
fn assertion(target: &str, rule: &str) -> Option<AssertionRule> {
    let (op, expected) = rule.trim().split_once(' ').unwrap_or((rule.trim(), ""));
    let operator = match op {
        "eq" => AssertionOperator::Equals,
        "neq" => AssertionOperator::NotEquals,
        "gt" => AssertionOperator::GreaterThan,
        "lt" => AssertionOperator::LessThan,
        "contains" => AssertionOperator::Contains,
        "isDefined" => AssertionOperator::Exists,
        _ => return None,
    };
    let (kind, path) = match target.trim() {
        "res.status" => (AssertionKind::Status, String::new()),
        "res.responseTime" => (AssertionKind::ResponseTime, String::new()),
        t => match (t.strip_prefix("res.headers."), t.strip_prefix("res.body")) {
            (Some(h), _) => (AssertionKind::Header, h.to_owned()),
            (_, Some(p)) => (AssertionKind::JsonBody, p.trim_start_matches('.').to_owned()),
            _ => return None,
        },
    };
    let expected = expected.trim().trim_matches('"').to_owned();
    Some(AssertionRule { kind, path, operator, expected, ..AssertionRule::default() })
}

/// A Bruno script as comments, switched off: its API isn't Reqlo's.
fn commented(source: &str) -> ScriptConfig {
    let source = source.trim();
    if source.is_empty() {
        return ScriptConfig::default();
    }
    let lines: Vec<String> = source.lines().map(|l| format!("// {l}")).collect();
    ScriptConfig {
        enabled: false,
        source: format!(
            "// Imported from Bruno: bru.* and res.* aren't supported here; port it, then enable.\n{}\n",
            lines.join("\n")
        ),
    }
}

fn convert_body(body: Option<&Value>, kind: &str, warnings: &mut Vec<String>, label: &str) -> (BodyType, BodyDrafts) {
    let mut drafts = BodyDrafts::default();
    let Some(body) = body else { return (BodyType::None, drafts) };
    let mode = if kind == "graphql-request" { "graphql" } else { str_at(body, "mode") };
    match mode {
        "json" => {
            drafts.json = str_at(body, "json").into();
            (BodyType::Json, drafts)
        }
        "xml" => {
            drafts.xml = str_at(body, "xml").into();
            (BodyType::Xml, drafts)
        }
        "text" => {
            let t = str_at(body, "text");
            if looks_like_json(t) {
                drafts.json = t.into();
                return (BodyType::Json, drafts);
            }
            drafts.raw = t.into();
            (BodyType::Raw, drafts)
        }
        "formUrlEncoded" => {
            drafts.url_encoded = rows(array(body, "formUrlEncoded"));
            (BodyType::UrlEncoded, drafts)
        }
        "multipartForm" => {
            let mut files = 0;
            drafts.form_data = array(body, "multipartForm")
                .iter()
                .map(|p| {
                    let is_file = str_at(p, "type") == "file";
                    files += usize::from(is_file);
                    FormDataRow {
                        key: str_at(p, "name").into(),
                        enabled: enabled(p),
                        kind: if is_file { FormDataKind::File } else { FormDataKind::Text },
                        value: if is_file { String::new() } else { text(p.get("value").unwrap_or(&Value::Null)) },
                        ..FormDataRow::default()
                    }
                })
                .collect();
            if files > 0 {
                warnings.push(format!("“{label}”: attach the {files} form-data file(s) again; they aren't copied in."));
            }
            (BodyType::FormData, drafts)
        }
        "graphql" => {
            let g = body.get("graphql").cloned().unwrap_or_default();
            let variables = match str_at(&g, "variables").trim() {
                "" => "{\n  \n}".to_owned(),
                v => v.to_owned(),
            };
            drafts.graphql =
                GraphqlBody { query: str_at(&g, "query").into(), variables, operation_name: String::new() };
            (BodyType::Graphql, drafts)
        }
        "" | "none" => (BodyType::None, drafts),
        other => {
            warnings.push(format!("“{label}”: Bruno's {other} body has no match in Reqlo, so it was left empty."));
            (BodyType::None, drafts)
        }
    }
}

fn convert_auth(auth: Option<&Value>, warnings: &mut Vec<String>, label: &str) -> Auth {
    let Some(auth) = auth.filter(|a| a.is_object()) else { return Auth::of(AuthType::Inherit) };
    let part = |kind: &str, key: &str| auth.get(kind).map(|p| str_at(p, key).to_owned()).filter(|s| !s.is_empty());
    match str_at(auth, "mode") {
        "" | "inherit" => Auth::of(AuthType::Inherit),
        "none" => Auth::of(AuthType::None),
        "basic" => Auth {
            username: part("basic", "username"),
            password: part("basic", "password"),
            ..Auth::of(AuthType::Basic)
        },
        "digest" => Auth {
            username: part("digest", "username"),
            password: part("digest", "password"),
            ..Auth::of(AuthType::Digest)
        },
        "bearer" => Auth { token: part("bearer", "token"), ..Auth::of(AuthType::Bearer) },
        "apikey" => Auth {
            key: part("apikey", "key"),
            value: part("apikey", "value"),
            add_to: Some(match part("apikey", "placement").as_deref() {
                Some("queryparams" | "queryParams") => ApiKeyLocation::Query,
                _ => ApiKeyLocation::Header,
            }),
            ..Auth::of(AuthType::ApiKey)
        },
        "awsv4" => {
            let text = |key: &str| part("awsv4", key).unwrap_or_default();
            Auth {
                aws: Some(AwsSigV4 {
                    access_key: text("accessKeyId"),
                    secret_key: text("secretAccessKey"),
                    region: text("region"),
                    service: text("service"),
                    session_token: part("awsv4", "sessionToken"),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn files(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter().map(|(p, t)| (p.to_string(), t.to_string())).collect()
    }

    const CREATE: &str = r#"meta {
  name: Create user
  type: http
  seq: 2
}

post {
  url: {{base}}/users/:org?debug=1
  body: json
  auth: bearer
}

params:query {
  debug: 1
  ~verbose: true
}

params:path {
  org: acme
}

headers {
  Content-Type: application/json
  ~X-Trace: 1
}

auth:bearer {
  token: {{token}}
}

body:json {
  {
    "name": "Ann"
  }
}

vars:post-response {
  userId: res.body.data.id
  when: res.headers.date
}

assert {
  res.status: eq 201
  res.body.data.name: eq "Ann"
  res.body.data: isJson
}

script:post-response {
  bru.setVar("x", 1);
}

tests {
  test("ok", () => expect(res.status).to.equal(201));
}

docs {
  Makes a **user**.
}
"#;

    #[test]
    fn reads_a_bru_file() {
        let blocks = parse_bru(CREATE);
        assert_eq!(field(dict(&blocks, "post"), "url"), "{{base}}/users/:org?debug=1");
        assert_eq!(dict(&blocks, "params:query")[1], ("verbose".into(), "true".into(), false));
        assert_eq!(block_text(&blocks, "body:json"), "{\n  \"name\": \"Ann\"\n}");
        assert_eq!(block_text(&blocks, "docs"), "Makes a **user**.");
    }

    #[test]
    fn converts_a_folder() {
        let converted = parse_folder(&files(&[
            ("bruno.json", r#"{"version": "1", "name": "Shop", "type": "collection"}"#),
            (
                "collection.bru",
                "headers {\n  X-App: reqlo\n}\n\nauth {\n  mode: bearer\n}\n\nauth:bearer {\n  token: {{token}}\n}\n",
            ),
            ("users/folder.bru", "meta {\n  name: People\n  seq: 1\n}\n"),
            ("users/create.bru", CREATE),
            (
                "users/list.bru",
                "meta {\n  name: List\n  seq: 1\n}\n\nget {\n  url: {{base}}/users\n  body: none\n  auth: inherit\n}\n",
            ),
            ("health.bru", "meta {\n  name: Health\n  seq: 1\n}\n\nhead {\n  url: {{base}}/health\n}\n"),
            ("environments/Local.bru", "vars {\n  base: http://localhost:3000\n}\nvars:secret [\n  token\n]\n"),
        ]));
        let Export::Collection(c) = converted.export else { panic!() };
        assert_eq!(c.collection.name, "Shop");
        assert_eq!(c.collection.defaults.headers[0].key, "X-App");
        assert_eq!(c.collection.defaults.auth.kind, AuthType::Bearer);
        let vars: Vec<_> = c.collection.defaults.variables.iter().map(|k| (k.key.as_str(), k.value.as_str())).collect();
        assert_eq!(vars, [("org", "acme")]);
        assert_eq!(c.folders.len(), 1);
        assert_eq!(c.folders[0].name, "People");
        let names: Vec<_> = c.requests.iter().map(|r| (r.name.as_str(), r.folder_id.is_some())).collect();
        assert_eq!(names, [("Health", false), ("List", true), ("Create user", true)]);

        let create = &c.requests[2];
        assert_eq!(create.method, HttpMethod::Post);
        assert_eq!(create.url, "{{base}}/users/{{org}}");
        assert_eq!(create.query_params.len(), 2);
        assert!(!create.query_params[1].enabled);
        assert!(!create.headers[1].enabled);
        assert_eq!(create.auth.token.as_deref(), Some("{{token}}"));
        assert_eq!(create.body_type, BodyType::Json);
        assert!(create.body_drafts.json.contains("\"Ann\""));
        assert_eq!(create.extracts.len(), 1);
        assert_eq!(
            (create.extracts[0].path.as_str(), create.extracts[0].variable_name.as_str()),
            ("data.id", "userId")
        );
        assert_eq!(create.assertions.len(), 2);
        assert_eq!(create.assertions[0].kind, AssertionKind::Status);
        assert_eq!(create.assertions[1].expected, "Ann");
        assert!(!create.post_response_script.enabled);
        assert!(
            create.post_response_script.source.contains("// bru.setVar")
                && create.post_response_script.source.contains("// test(")
        );
        assert_eq!(create.docs, "Makes a **user**.");
        assert_eq!(c.requests[1].auth.kind, AuthType::Inherit);
        assert_eq!(c.requests[0].method, HttpMethod::Head);

        assert_eq!(converted.environments.len(), 1);
        let env = &converted.environments[0];
        assert_eq!(env.name, "Local");
        assert_eq!(env.variables[1].key, "token");
        assert_eq!(env.variables[1].secret, Some(true));
        let w = converted.warnings.join("\n");
        assert!(
            w.contains("res.headers.date")
                && w.contains("isJson")
                && w.contains("1 secret")
                && w.contains("1 script(s)"),
            "{w}"
        );
    }

    #[test]
    fn converts_an_export() {
        let v: Value = serde_json::from_str(
            r#"{"name": "Pets", "version": "1", "brunoConfig": {"name": "Pets"},
                "items": [{"type": "folder", "name": "Cats", "items": [
                  {"type": "graphql-request", "name": "Q", "seq": 1, "request": {"method": "POST", "url": "{{gql}}",
                   "body": {"mode": "graphql", "graphql": {"query": "{ cats { id } }", "variables": ""}},
                   "auth": {"mode": "apikey", "apikey": {"key": "k", "value": "v", "placement": "queryparams"}}}},
                  {"type": "http-request", "name": "Up", "seq": 2, "request": {"method": "POST", "url": "/up",
                   "body": {"mode": "multipartForm", "multipartForm": [{"type": "file", "name": "f", "value": ["/a.png"], "enabled": true}]},
                   "auth": {"mode": "oauth2"}}}
                ]}],
                "environments": [{"name": "Prod", "variables": [{"name": "gql", "value": "https://x/graphql", "enabled": true, "secret": false}]}]}"#,
        )
        .unwrap();
        assert!(looks_like(&v));
        let converted = parse(&v);
        let Export::Collection(c) = converted.export else { panic!() };
        let q = &c.requests[0];
        assert_eq!(q.body_type, BodyType::Graphql);
        assert_eq!(q.body_drafts.graphql.query, "{ cats { id } }");
        assert_eq!(q.auth.add_to, Some(ApiKeyLocation::Query));
        assert_eq!(c.requests[1].body_type, BodyType::FormData);
        assert_eq!(converted.environments[0].variables[0].value, "https://x/graphql");
        let w = converted.warnings.join("\n");
        assert!(w.contains("oauth2 auth") && w.contains("form-data file"), "{w}");
    }
}
