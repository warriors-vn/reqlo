//! HAR 1.2, as a browser's devtools save it. A HAR is a flat list of
//! captured calls with no names or folders, so each origin becomes a folder
//! and each request is named by its method and path.

use std::collections::HashMap;

use serde_json::Value;
use url::Url;

use crate::export::Export;
use crate::import::{array, collection, kv, looks_like_json, str_at};
use crate::model::{
    ApiRequest, Auth, AuthType, BodyDrafts, BodyType, Collection, Folder, FormDataKind, FormDataRow, HttpMethod, Kv,
    MockExample, new_id,
};

/// Browser-internal traffic that gets captured with a page but isn't an API
/// call anyone can send again.
const SKIPPED_SCHEMES: &[&str] = &[
    "data",
    "chrome-extension",
    "moz-extension",
    "safari-extension",
    "ms-browser-extension",
    "about",
    "chrome",
    "devtools",
    "blob",
];

pub fn looks_like(v: &Value) -> bool {
    v.get("log").and_then(|l| l.get("entries")).is_some_and(Value::is_array)
}

pub fn parse(v: &Value) -> (Export, Vec<String>) {
    let collection_id = new_id();
    let mut folders: Vec<Folder> = Vec::new();
    let mut requests: Vec<ApiRequest> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut by_origin: HashMap<String, (String, usize)> = HashMap::new();
    let mut skipped = 0;

    let entries = v.get("log").map(|l| array(l, "entries")).unwrap_or_default();
    for entry in entries {
        let request = entry.get("request").cloned().unwrap_or_default();
        let Some(url) = Url::parse(str_at(&request, "url")).ok().filter(|u| !SKIPPED_SCHEMES.contains(&u.scheme()))
        else {
            skipped += 1;
            continue;
        };
        let origin = url.origin().ascii_serialization();
        let (folder_id, next) = by_origin.entry(origin.clone()).or_insert_with(|| {
            let folder = Folder {
                id: new_id(),
                collection_id: collection_id.clone(),
                name: origin.clone(),
                position: folders.len() as f64,
                ..Folder::default()
            };
            let id = folder.id.clone();
            folders.push(folder);
            (id, 0)
        });
        let position = *next;
        *next += 1;
        let mut r = convert_request(&request, &url, &mut warnings);
        if let Some(example) = entry.get("response").and_then(recorded_example) {
            r.mock.content_type = example.content_type.clone();
            r.mock.examples.push(example);
        }
        r.collection_id = Some(collection_id.clone());
        r.folder_id = Some(folder_id.clone());
        r.position = position as f64;
        requests.push(r);
    }

    if skipped > 0 {
        let what = if skipped == 1 { "entry was" } else { "entries were" };
        warnings.push(format!("{skipped} {what} skipped: no usable URL, or a browser-internal or data: URL."));
    }
    if !requests.is_empty() {
        warnings.push(
            "HAR files often hold live cookies and auth headers from a real browsing session. Review these requests \
             before you share the collection."
                .into(),
        );
    }
    let doc = Collection { id: collection_id, name: "Imported from HAR".into(), ..Collection::default() };
    (collection(doc, folders, requests), warnings)
}

/// The response a call got, as a mock example to answer with: only when the
/// HAR kept its text (not base64, which is binary or compressed).
fn recorded_example(response: &Value) -> Option<MockExample> {
    let status = response.get("status").and_then(Value::as_u64).filter(|s| (100..600).contains(s))? as u16;
    let content = response.get("content")?;
    if str_at(content, "encoding") == "base64" {
        return None;
    }
    let body = content.get("text").and_then(Value::as_str)?.to_owned();
    let content_type = str_at(content, "mimeType").to_owned();
    Some(MockExample { name: format!("Recorded {status}"), status, content_type, body, ..MockExample::default() })
}

fn rows(list: &[Value]) -> Vec<Kv> {
    list.iter()
        .filter(|r| !str_at(r, "name").is_empty())
        .map(|r| kv(str_at(r, "name"), str_at(r, "value").into(), true))
        .collect()
}

fn convert_request(request: &Value, url: &Url, warnings: &mut Vec<String>) -> ApiRequest {
    let method_text = str_at(request, "method").to_uppercase();
    let method = HttpMethod::parse(&method_text).unwrap_or(HttpMethod::Get);
    let path = match url.path() {
        "" => "/",
        p => p,
    };
    let name = format!("{} {path}", method.as_str());
    if !method_text.is_empty() && HttpMethod::parse(&method_text).is_none() {
        warnings.push(format!("“{name}”: the {method_text} method isn't supported, so it became GET."));
    }
    // HTTP/2 pseudo-headers (:authority, :method…) aren't header fields.
    let headers: Vec<Kv> = rows(array(request, "headers")).into_iter().filter(|h| !h.key.starts_with(':')).collect();
    let mut query_params = rows(array(request, "queryString"));
    if query_params.is_empty() {
        query_params =
            url.query_pairs().filter(|(k, _)| !k.is_empty()).map(|(k, v)| kv(&k, v.into_owned(), true)).collect();
    }
    let (body_type, body, body_drafts) = convert_body(request.get("postData"), warnings, &name);
    ApiRequest {
        name,
        method,
        // The query is kept as rows, so sending doesn't add it twice.
        url: format!("{}{}", url.origin().ascii_serialization(), url.path()),
        headers,
        query_params,
        body,
        body_type,
        body_drafts,
        auth: Auth::of(AuthType::None),
        ..ApiRequest::default()
    }
}

fn convert_body(post: Option<&Value>, warnings: &mut Vec<String>, label: &str) -> (BodyType, String, BodyDrafts) {
    let mut drafts = BodyDrafts::default();
    let Some(post) = post else { return (BodyType::None, String::new(), drafts) };
    let mime = str_at(post, "mimeType").split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let params = array(post, "params");
    match mime.as_str() {
        "" => (BodyType::None, String::new(), drafts),
        "application/x-www-form-urlencoded" if !params.is_empty() => {
            drafts.url_encoded = rows(params);
            (BodyType::UrlEncoded, String::new(), drafts)
        }
        "multipart/form-data" => {
            let mut files = 0;
            drafts.form_data = params
                .iter()
                .map(|p| {
                    let is_file = !str_at(p, "fileName").is_empty();
                    files += usize::from(is_file);
                    FormDataRow {
                        key: str_at(p, "name").into(),
                        enabled: true,
                        kind: if is_file { FormDataKind::File } else { FormDataKind::Text },
                        value: if is_file { String::new() } else { str_at(p, "value").into() },
                        ..FormDataRow::default()
                    }
                })
                .collect();
            if files > 0 {
                warnings.push(format!(
                    "“{label}”: attach the {files} form-data file(s) again; HAR captures don't include files."
                ));
            }
            (BodyType::FormData, String::new(), drafts)
        }
        _ => {
            let text = str_at(post, "text").to_owned();
            let kind = if mime == "application/json"
                || mime.ends_with("+json")
                || (mime.starts_with("text/") && looks_like_json(&text))
            {
                BodyType::Json
            } else if mime == "application/xml" || mime == "text/xml" {
                BodyType::Xml
            } else {
                BodyType::Raw
            };
            match kind {
                BodyType::Json => drafts.json = text.clone(),
                BodyType::Xml => drafts.xml = text.clone(),
                _ => drafts.raw = text.clone(),
            }
            (kind, text, drafts)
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
    fn groups_entries_by_origin() {
        let (c, warnings) = parse_text(
            r#"{"log": {"version": "1.2", "entries": [
              {"request": {"method": "GET", "url": "https://api.shop/users?page=2&q=a%20b",
                "headers": [{"name": ":authority", "value": "api.shop"}, {"name": "Accept", "value": "*/*"}],
                "queryString": []}},
              {"request": {"method": "post", "url": "https://api.shop/users",
                "postData": {"mimeType": "application/json; charset=utf-8", "text": "{\"a\":1}"}}},
              {"request": {"method": "POST", "url": "http://localhost:8080/login",
                "postData": {"mimeType": "application/x-www-form-urlencoded", "params": [{"name": "u", "value": "me"}]}}},
              {"request": {"method": "POST", "url": "http://localhost:8080/up",
                "postData": {"mimeType": "multipart/form-data", "params": [{"name": "f", "fileName": "a.png"}, {"name": "n", "value": "x"}]}}},
              {"request": {"method": "GET", "url": "data:image/png;base64,AAAA"}},
              {"request": {"method": "GET", "url": "chrome-extension://abc/x.js"}},
              {"request": {}}
            ]}}"#,
        );
        let names: Vec<_> = c.folders.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["https://api.shop", "http://localhost:8080"]);
        assert_eq!(c.requests.len(), 4);

        let list = &c.requests[0];
        assert_eq!(list.name, "GET /users");
        assert_eq!(list.url, "https://api.shop/users");
        assert_eq!(list.headers.len(), 1);
        let query: Vec<_> = list.query_params.iter().map(|k| (k.key.as_str(), k.value.as_str())).collect();
        assert_eq!(query, [("page", "2"), ("q", "a b")]);

        let create = &c.requests[1];
        assert_eq!(create.method, HttpMethod::Post);
        assert_eq!(create.body_type, BodyType::Json);
        assert_eq!(create.position, 1.0);

        let login = &c.requests[2];
        assert_eq!(login.folder_id.as_deref(), Some(c.folders[1].id.as_str()));
        assert_eq!(login.body_type, BodyType::UrlEncoded);
        assert_eq!(login.body_drafts.url_encoded[0].key, "u");

        let up = &c.requests[3];
        assert_eq!(up.body_drafts.form_data[0].kind, FormDataKind::File);

        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert!(warnings[1].starts_with("3 entries were skipped"));
        assert!(warnings[2].contains("cookies"));
        assert!(c.requests.iter().all(|r| r.mock.examples.is_empty()), "no response, no example");
    }

    #[test]
    fn a_kept_response_becomes_an_example() {
        let (c, _) = parse_text(
            r#"{"log": {"entries": [
              {"request": {"method": "GET", "url": "https://api.shop/users/7"},
               "response": {"status": 200, "content": {"mimeType": "application/json", "text": "{\"id\":7}"}}},
              {"request": {"method": "GET", "url": "https://api.shop/logo.png"},
               "response": {"status": 200, "content": {"mimeType": "image/png", "text": "iVBO", "encoding": "base64"}}}
            ]}}"#,
        );
        let example = &c.requests[0].mock.examples[0];
        assert_eq!(
            (example.name.as_str(), example.status, example.body.as_str()),
            ("Recorded 200", 200, r#"{"id":7}"#)
        );
        assert!(!c.requests[0].mock.enabled, "sending still goes to the server");
        assert!(c.requests[1].mock.examples.is_empty());
    }
}
