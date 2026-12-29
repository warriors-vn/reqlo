//! Insomnia v4 exports: a flat `resources` list linked by `parentId` into
//! workspaces, folders (request groups) and requests. The base environment
//! becomes collection variables, and `{{ _.name }}` becomes `{{name}}`.

use std::collections::HashMap;

use serde_json::Value;

use crate::export::Export;
use crate::import::{array, collection, kv, looks_like_json, str_at, text};
use crate::model::{
    ApiKeyLocation, ApiRequest, Auth, AuthType, AwsSigV4, BodyDrafts, BodyType, Collection, Folder, FormDataKind,
    FormDataRow, GraphqlBody, HttpMethod, Kv, RequestDefaults, new_id,
};

pub fn looks_like(v: &Value) -> bool {
    str_at(v, "_type") == "export" && v.get("resources").is_some_and(Value::is_array)
}

struct Ctx<'a> {
    collection_id: String,
    children: HashMap<&'a str, Vec<&'a Value>>,
    folders: Vec<Folder>,
    requests: Vec<ApiRequest>,
    warnings: Vec<String>,
}

pub fn parse(v: &Value) -> (Export, Vec<String>) {
    let resources = array(v, "resources");
    let by_id: HashMap<&str, &Value> = resources.iter().map(|r| (str_at(r, "_id"), r)).collect();
    let mut children: HashMap<&str, Vec<&Value>> = HashMap::new();
    for r in resources {
        let parent = str_at(r, "parentId");
        if !parent.is_empty() {
            children.entry(parent).or_default().push(r);
        }
    }
    for list in children.values_mut() {
        list.sort_by(|a, b| sort_key(a).total_cmp(&sort_key(b)));
    }

    // A root is a parent that is a workspace or isn't in the export at all:
    // exporting just a folder keeps its old parentId, and its contents
    // shouldn't vanish for want of the workspace.
    let mut roots: Vec<&str> = Vec::new();
    for r in resources {
        let parent = str_at(r, "parentId");
        let is_root = match by_id.get(parent) {
            None => !parent.is_empty(),
            Some(p) => str_at(p, "_type") == "workspace",
        };
        if is_root && !roots.contains(&parent) && is_content(r) {
            roots.push(parent);
        }
    }
    let named: Vec<&Value> = roots.iter().filter_map(|id| by_id.get(id).copied()).collect();

    let mut ctx =
        Ctx { collection_id: new_id(), children, folders: Vec::new(), requests: Vec::new(), warnings: Vec::new() };
    if roots.len() == 1 {
        walk(&mut ctx, roots[0], None);
    } else {
        for (index, root) in roots.iter().enumerate() {
            let Some(workspace) = by_id.get(root) else {
                walk(&mut ctx, root, None);
                continue;
            };
            let folder = Folder {
                id: new_id(),
                collection_id: ctx.collection_id.clone(),
                parent_folder_id: None,
                name: name_or(workspace, "Untitled workspace"),
                position: index as f64,
                ..Folder::default()
            };
            let id = folder.id.clone();
            ctx.folders.push(folder);
            walk(&mut ctx, root, Some(id));
        }
        if named.len() > 1 {
            ctx.warnings.push(format!("This export has {} workspaces; each became a top-level folder.", named.len()));
        }
    }

    // The base environment of each workspace: its top-level values.
    let mut variables: Vec<Kv> = Vec::new();
    for env in resources.iter().filter(|r| str_at(r, "_type") == "environment") {
        let is_base = by_id.get(str_at(env, "parentId")).is_some_and(|p| str_at(p, "_type") == "workspace");
        let Some(data) = env.get("data").and_then(Value::as_object).filter(|_| is_base) else { continue };
        for (key, value) in data {
            if !variables.iter().any(|k| &k.key == key) {
                variables.push(Kv::new(key.clone(), text(value)));
            }
        }
    }
    let sub_envs = resources
        .iter()
        .filter(|r| str_at(r, "_type") == "environment")
        .filter(|r| by_id.get(str_at(r, "parentId")).is_some_and(|p| str_at(p, "_type") == "environment"))
        .count();
    if sub_envs > 0 {
        ctx.warnings.push(format!(
            "{sub_envs} sub-environment(s) weren't imported; only the base environment's values became collection \
             variables. Add the others as Reqlo environments."
        ));
    }

    let name = match named.as_slice() {
        [only] if roots.len() == 1 => name_or(only, "Imported from Insomnia"),
        _ => "Imported from Insomnia".into(),
    };
    let collection_doc = Collection {
        id: ctx.collection_id.clone(),
        name,
        defaults: RequestDefaults { variables, ..RequestDefaults::default() },
        ..Collection::default()
    };
    (collection(collection_doc, ctx.folders, ctx.requests), ctx.warnings)
}

fn is_content(r: &Value) -> bool {
    matches!(str_at(r, "_type"), "request" | "request_group")
}

fn sort_key(r: &Value) -> f64 {
    r.get("metaSortKey").and_then(Value::as_f64).unwrap_or(0.0)
}

fn name_or(r: &Value, fallback: &str) -> String {
    match str_at(r, "name") {
        "" => fallback.into(),
        n => n.into(),
    }
}

fn walk(ctx: &mut Ctx, parent: &str, folder_id: Option<String>) {
    let children = ctx.children.get(parent).cloned().unwrap_or_default();
    for (index, child) in children.into_iter().filter(|c| is_content(c)).enumerate() {
        if str_at(child, "_type") == "request_group" {
            let folder = Folder {
                id: new_id(),
                collection_id: ctx.collection_id.clone(),
                parent_folder_id: folder_id.clone(),
                name: name_or(child, "Untitled folder"),
                position: index as f64,
                docs: str_at(child, "description").trim().into(),
                ..Folder::default()
            };
            let id = folder.id.clone();
            ctx.folders.push(folder);
            walk(ctx, str_at(child, "_id"), Some(id));
        } else {
            let request = convert_request(ctx, child, folder_id.clone(), index);
            ctx.requests.push(request);
        }
    }
}

/// `{{ _.name }}` and `{{ name }}` as Reqlo writes them.
/// Insomnia's `{% uuid %}` and `{% now %}` tags as Reqlo's dynamic
/// variables; other tags have no match and stay as they are.
fn tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find("{%") {
        out.push_str(&rest[..open]);
        let Some(close) = rest[open..].find("%}").map(|i| i + open) else {
            out.push_str(&rest[open..]);
            return out;
        };
        let inner = rest[open + 2..close].trim();
        let mut words = inner.split_whitespace();
        let arg = |w: Option<&str>| w.map(|a| a.trim_matches(|c| c == '\'' || c == '"').to_string());
        let name = match (words.next(), arg(words.next()).as_deref()) {
            (Some("uuid"), None | Some("v4")) => Some("$guid"),
            (Some("now"), Some("unix")) => Some("$timestamp"),
            (Some("now"), None | Some("iso-8601")) => Some("$isoTimestamp"),
            _ => None,
        };
        match name {
            Some(name) => out.push_str(&format!("{{{{{name}}}}}")),
            None => out.push_str(&rest[open..close + 2]),
        }
        rest = &rest[close + 2..];
    }
    out.push_str(rest);
    out
}

fn template(s: &str) -> String {
    let s = tags(s);
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(open) = rest.find("{{") {
        out.push_str(&rest[..open]);
        let after = &rest[open + 2..];
        let Some(close) = after.find("}}") else {
            out.push_str(&rest[open..]);
            return out;
        };
        let inner = after[..close].trim();
        let name = inner.strip_prefix("_.").unwrap_or(inner);
        if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || "_.-".contains(c)) {
            out.push_str(&format!("{{{{{name}}}}}"));
        } else {
            out.push_str(&rest[open..open + 2 + close + 2]);
        }
        rest = &after[close + 2..];
    }
    out.push_str(rest);
    out
}

fn rows(list: &[Value]) -> Vec<Kv> {
    list.iter()
        .filter(|r| !str_at(r, "name").is_empty())
        .map(|r| {
            kv(&template(str_at(r, "name")), template(&text(r.get("value").unwrap_or(&Value::Null))), !disabled(r))
        })
        .collect()
}

fn disabled(r: &Value) -> bool {
    r.get("disabled").and_then(Value::as_bool).unwrap_or(false)
}

fn convert_request(ctx: &mut Ctx, r: &Value, folder_id: Option<String>, position: usize) -> ApiRequest {
    let name = name_or(r, "Untitled request");
    let method_text = str_at(r, "method");
    let method = match method_text {
        "" => HttpMethod::Get,
        m => HttpMethod::parse(&m.to_uppercase()).unwrap_or_else(|| {
            ctx.warnings.push(format!("“{name}”: the {m} method isn't supported, so it became GET."));
            HttpMethod::Get
        }),
    };
    let (body_type, body, body_drafts) = convert_body(r.get("body"), &mut ctx.warnings, &name);
    let auth = convert_auth(r.get("authentication"), &mut ctx.warnings, &name);
    ApiRequest {
        collection_id: Some(ctx.collection_id.clone()),
        folder_id,
        position: position as f64,
        method,
        url: template(str_at(r, "url")),
        headers: rows(array(r, "headers")),
        query_params: rows(array(r, "parameters")),
        body,
        body_type,
        body_drafts,
        auth,
        name,
        docs: str_at(r, "description").trim().into(),
        ..ApiRequest::default()
    }
}

fn convert_body(body: Option<&Value>, warnings: &mut Vec<String>, label: &str) -> (BodyType, String, BodyDrafts) {
    let mut drafts = BodyDrafts::default();
    let Some(body) = body else { return (BodyType::None, String::new(), drafts) };
    let mime = str_at(body, "mimeType");
    let body_text = template(str_at(body, "text"));
    match mime {
        "" if str_at(body, "fileName").is_empty() => (BodyType::None, String::new(), drafts),
        "application/x-www-form-urlencoded" => {
            drafts.url_encoded = rows(array(body, "params"));
            (BodyType::UrlEncoded, String::new(), drafts)
        }
        "multipart/form-data" => {
            let mut files = 0;
            drafts.form_data = array(body, "params")
                .iter()
                .map(|p| {
                    let is_file = str_at(p, "type") == "file";
                    files += usize::from(is_file);
                    FormDataRow {
                        key: template(str_at(p, "name")),
                        enabled: !disabled(p),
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
                    "“{label}”: attach the {files} form-data file(s) again; Insomnia exports don't include files."
                ));
            }
            (BodyType::FormData, String::new(), drafts)
        }
        "application/graphql" => {
            // The text is JSON of {query, variables}, variables an object or
            // already a string depending on the version.
            match serde_json::from_str::<Value>(&body_text)
                .ok()
                .filter(|g| g.get("query").is_some_and(Value::is_string))
            {
                Some(g) => {
                    let variables = match g.get("variables") {
                        None | Some(Value::Null) => "{\n  \n}".to_owned(),
                        Some(Value::String(s)) => s.clone(),
                        Some(other) => serde_json::to_string_pretty(other).unwrap_or_default(),
                    };
                    drafts.graphql =
                        GraphqlBody { query: str_at(&g, "query").into(), variables, operation_name: String::new() };
                }
                None => {
                    warnings.push(format!("“{label}”: the GraphQL body couldn't be read, so it was left empty."));
                    drafts.graphql = GraphqlBody { variables: "{\n  \n}".into(), ..GraphqlBody::default() };
                }
            }
            (BodyType::Graphql, String::new(), drafts)
        }
        "application/octet-stream" | "" => {
            warnings.push(format!("“{label}”: choose the body file again; Insomnia exports don't include files."));
            (BodyType::Binary, String::new(), drafts)
        }
        _ => {
            let kind = if mime == "application/json" || (mime == "text/plain" && looks_like_json(&body_text)) {
                BodyType::Json
            } else if mime == "application/xml" || mime == "text/xml" {
                BodyType::Xml
            } else {
                BodyType::Raw
            };
            match kind {
                BodyType::Json => drafts.json = body_text.clone(),
                BodyType::Xml => drafts.xml = body_text.clone(),
                _ => drafts.raw = body_text.clone(),
            }
            (kind, body_text, drafts)
        }
    }
}

fn convert_auth(auth: Option<&Value>, warnings: &mut Vec<String>, label: &str) -> Auth {
    let Some(auth) = auth.filter(|a| a.is_object()) else { return Auth::of(AuthType::None) };
    let field = |key: &str| Some(template(str_at(auth, key)));
    if auth.get("disabled").and_then(Value::as_bool).unwrap_or(false) {
        return Auth::of(AuthType::None);
    }
    match str_at(auth, "type") {
        "" | "none" => Auth::of(AuthType::None),
        "basic" => Auth { username: field("username"), password: field("password"), ..Auth::of(AuthType::Basic) },
        "digest" => Auth { username: field("username"), password: field("password"), ..Auth::of(AuthType::Digest) },
        "bearer" => Auth { token: field("token"), ..Auth::of(AuthType::Bearer) },
        "iam" => {
            let text = |key: &str| field(key).unwrap_or_default();
            Auth {
                aws: Some(AwsSigV4 {
                    access_key: text("accessKeyId"),
                    secret_key: text("secretAccessKey"),
                    region: text("region"),
                    service: text("service"),
                    session_token: field("sessionToken").filter(|t| !t.is_empty()),
                }),
                ..Auth::of(AuthType::AwsSigV4)
            }
        }
        "apikey" => Auth {
            key: field("key"),
            value: field("value"),
            add_to: Some(if str_at(auth, "addTo") == "queryParams" {
                ApiKeyLocation::Query
            } else {
                ApiKeyLocation::Header
            }),
            ..Auth::of(AuthType::ApiKey)
        },
        other => {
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

    const SHOP: &str = r#"{
      "_type": "export", "__export_format": 4,
      "resources": [
        {"_id": "wrk_1", "_type": "workspace", "name": "Shop"},
        {"_id": "env_1", "_type": "environment", "parentId": "wrk_1", "data": {"base": "https://api.shop", "n": 2}},
        {"_id": "env_2", "_type": "environment", "parentId": "env_1", "data": {"base": "https://staging"}},
        {"_id": "fld_1", "_type": "request_group", "parentId": "wrk_1", "name": "Users", "metaSortKey": 2},
        {"_id": "req_2", "_type": "request", "parentId": "fld_1", "name": "Create", "method": "post",
         "url": "{{ _.base }}/users", "metaSortKey": 1,
         "headers": [{"name": "X-Trace", "value": "1", "disabled": true}, {"name": "", "value": "x"}],
         "body": {"mimeType": "application/json", "text": "{\"name\": \"{{ _.who }}\"}"},
         "authentication": {"type": "bearer", "token": "{{ _.token }}"}},
        {"_id": "req_1", "_type": "request", "parentId": "wrk_1", "name": "Health", "method": "GET",
         "url": "https://api.shop/health", "metaSortKey": 1,
         "parameters": [{"name": "verbose", "value": "1"}],
         "authentication": {"type": "apikey", "key": "k", "value": "v", "addTo": "queryParams"}},
        {"_id": "req_3", "_type": "request", "parentId": "fld_1", "name": "Upload", "method": "POST",
         "url": "https://api.shop/up", "metaSortKey": 0,
         "body": {"mimeType": "multipart/form-data", "params": [{"name": "note", "value": "hi"}, {"name": "f", "type": "file", "fileName": "/a.png"}]},
         "authentication": {"type": "oauth1"}}
      ]
    }"#;

    #[test]
    fn converts_the_tree_in_sort_order() {
        let (c, warnings) = parse_text(SHOP);
        assert_eq!(c.collection.name, "Shop");
        assert_eq!(c.folders.len(), 1);
        assert_eq!(c.folders[0].name, "Users");
        let names: Vec<_> = c.requests.iter().map(|r| r.name.as_str()).collect();
        // Health sorts before the folder at the root; Upload before Create inside it.
        assert_eq!(names, ["Health", "Upload", "Create"]);
        let create = &c.requests[2];
        assert_eq!(create.folder_id.as_deref(), Some(c.folders[0].id.as_str()));
        assert_eq!(create.method, HttpMethod::Post);
        assert_eq!(create.url, "{{base}}/users");
        assert_eq!(create.headers.len(), 1);
        assert!(!create.headers[0].enabled);
        assert_eq!(create.body_type, BodyType::Json);
        assert_eq!(create.body_drafts.json, "{\"name\": \"{{who}}\"}");
        assert_eq!(create.auth.token.as_deref(), Some("{{token}}"));

        let health = &c.requests[0];
        assert_eq!(health.folder_id, None);
        assert_eq!(health.query_params[0].key, "verbose");
        assert_eq!(health.auth.kind, AuthType::ApiKey);
        assert_eq!(health.auth.add_to, Some(ApiKeyLocation::Query));

        let upload = &c.requests[1];
        assert_eq!(upload.body_type, BodyType::FormData);
        assert_eq!(upload.body_drafts.form_data[1].kind, FormDataKind::File);
        assert_eq!(upload.auth.kind, AuthType::None);

        let vars: Vec<_> = c.collection.defaults.variables.iter().map(|k| (k.key.as_str(), k.value.as_str())).collect();
        assert_eq!(vars, [("base", "https://api.shop"), ("n", "2")]);
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert!(warnings.iter().any(|w| w.contains("oauth1")));
        assert!(warnings.iter().any(|w| w.contains("form-data file")));
        assert!(warnings.iter().any(|w| w.contains("sub-environment")));
    }

    #[test]
    fn keeps_a_folder_exported_without_its_workspace() {
        let (c, _) = parse_text(
            r#"{"_type": "export", "resources": [
              {"_id": "fld_1", "_type": "request_group", "parentId": "wrk_gone", "name": "Orders"},
              {"_id": "req_1", "_type": "request", "parentId": "fld_1", "name": "List", "url": "/orders"}
            ]}"#,
        );
        assert_eq!(c.collection.name, "Imported from Insomnia");
        assert_eq!(c.folders[0].name, "Orders");
        assert_eq!(c.requests[0].method, HttpMethod::Get);
    }

    #[test]
    fn reads_graphql_bodies_of_either_vintage() {
        let (c, warnings) = parse_text(
            r#"{"_type": "export", "resources": [
              {"_id": "wrk", "_type": "workspace", "name": "G"},
              {"_id": "a", "_type": "request", "parentId": "wrk", "name": "A", "metaSortKey": 0,
               "body": {"mimeType": "application/graphql", "text": "{\"query\": \"{ me { id } }\", \"variables\": {\"x\": 1}}"}},
              {"_id": "b", "_type": "request", "parentId": "wrk", "name": "B", "metaSortKey": 1,
               "body": {"mimeType": "application/graphql", "text": "{\"query\": \"{ me }\", \"variables\": \"{}\"}"}},
              {"_id": "c", "_type": "request", "parentId": "wrk", "name": "C", "metaSortKey": 2,
               "body": {"mimeType": "application/graphql", "text": "not json"}}
            ]}"#,
        );
        assert_eq!(c.requests[0].body_drafts.graphql.query, "{ me { id } }");
        assert_eq!(c.requests[0].body_drafts.graphql.variables, "{\n  \"x\": 1\n}");
        assert_eq!(c.requests[1].body_drafts.graphql.variables, "{}");
        assert_eq!(c.requests[2].body_type, BodyType::Graphql);
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn rewrites_insomnia_templates() {
        assert_eq!(template("{{ _.base }}/a/{{id}}?q={{ _.q-1 }}"), "{{base}}/a/{{id}}?q={{q-1}}");
        assert_eq!(template("{% uuid 'v4' %} {{ bad name }} {{ open"), "{{$guid}} {{ bad name }} {{ open");
        assert_eq!(
            template("{% now 'unix' %}|{% now 'iso-8601' %}|{% now 'millis' %}|{% faker 'x' %}|{% open"),
            "{{$timestamp}}|{{$isoTimestamp}}|{% now 'millis' %}|{% faker 'x' %}|{% open"
        );
    }
}
