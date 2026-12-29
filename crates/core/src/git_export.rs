//! A collection as a tree of small JSON files, one per request and a
//! `_folder.json` per folder, so it can live in Git and diff by request.

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use serde_json::json;

use crate::export::CollectionExport;
use crate::model::{ApiRequest, Collection, Folder, new_id};

#[derive(Debug, Clone, PartialEq)]
pub struct GitFile {
    /// Relative, `/`-separated.
    pub path: String,
    pub content: String,
}

/// Lowercase ASCII words joined by `-`, for file names.
fn slugify(value: &str) -> String {
    let mut out = String::new();
    for c in value.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-');
    if out.is_empty() { "untitled".into() } else { out.into() }
}

/// `base`, or `base-2`, `base-3`… if that's taken; marks the result taken.
fn dedupe(base: String, used: &mut HashSet<String>) -> String {
    let mut name = base.clone();
    let mut i = 2;
    while used.contains(&name) {
        name = format!("{base}-{i}");
        i += 1;
    }
    used.insert(name.clone());
    name
}

fn pretty(value: &impl Serialize) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default() + "\n"
}

pub fn files(export: &CollectionExport) -> Vec<GitFile> {
    let c = &export.collection;
    let mut files = vec![GitFile {
        path: "_collection.json".into(),
        content: pretty(&json!({
            "id": c.id, "name": c.name, "position": c.position, "createdAt": c.created_at, "defaults": c.defaults,
            "docs": c.docs,
        })),
    }];

    let mut children: HashMap<Option<&str>, Vec<&Folder>> = HashMap::new();
    for f in &export.folders {
        children.entry(f.parent_folder_id.as_deref()).or_default().push(f);
    }
    for list in children.values_mut() {
        list.sort_by(|a, b| a.position.total_cmp(&b.position).then(a.created_at.cmp(&b.created_at)));
    }
    let mut dirs: HashMap<&str, String> = HashMap::new();
    // Depth first, parents before children.
    let mut order: Vec<(&Folder, String)> = Vec::new();
    fn assign<'a>(
        parent: Option<&str>,
        parent_path: &str,
        children: &HashMap<Option<&str>, Vec<&'a Folder>>,
        dirs: &mut HashMap<&'a str, String>,
        order: &mut Vec<(&'a Folder, String)>,
    ) {
        let mut used = HashSet::new();
        for folder in children.get(&parent).map(Vec::as_slice).unwrap_or_default() {
            let name = dedupe(slugify(&folder.name), &mut used);
            let path = if parent_path.is_empty() { name } else { format!("{parent_path}/{name}") };
            dirs.insert(folder.id.as_str(), path.clone());
            order.push((folder, path.clone()));
            assign(Some(&folder.id), &path, children, dirs, order);
        }
    }
    assign(None, "", &children, &mut dirs, &mut order);
    for (f, path) in order {
        files.push(GitFile {
            path: format!("{path}/_folder.json"),
            content: pretty(&json!({
                "id": f.id, "name": f.name, "position": f.position, "createdAt": f.created_at, "defaults": f.defaults,
                "docs": f.docs,
            })),
        });
    }

    let mut requests: Vec<_> = export.requests.iter().collect();
    requests.sort_by(|a, b| a.position.total_cmp(&b.position).then(a.created_at.cmp(&b.created_at)));
    let mut used: HashMap<String, HashSet<String>> = HashMap::new();
    for r in requests {
        let dir = r.folder_id.as_deref().and_then(|id| dirs.get(id)).cloned().unwrap_or_default();
        let name = dedupe(slugify(&r.name), used.entry(dir.clone()).or_default());
        let path = if dir.is_empty() { format!("{name}.json") } else { format!("{dir}/{name}.json") };
        files.push(GitFile { path, content: pretty(r) });
    }
    files
}

/// Whether `paths` look like a folder [`files`] wrote: a `_collection.json`
/// at the top.
pub fn looks_like(paths: &[(String, String)]) -> bool {
    paths.iter().any(|(p, _)| p == "_collection.json")
}

/// Reads back a folder [`files`] wrote, maybe edited since: a folder that
/// moved in the tree, a request file copied or written by hand, a JSON
/// field changed. Where a file sits says which folder it's in. Gives the
/// collection and a warning for each file it couldn't read.
pub fn read(paths: &[(String, String)]) -> Result<(CollectionExport, Vec<String>), String> {
    let mut warnings = Vec::new();
    let parse = |path: &str, text: &str| -> Result<serde_json::Value, String> {
        serde_json::from_str::<serde_json::Value>(text)
            .map_err(|e| format!("{path} isn't valid JSON ({e}), so it was skipped."))
            .and_then(|v| {
                if v.is_object() { Ok(v) } else { Err(format!("{path} isn't a JSON object, so it was skipped.")) }
            })
    };
    let (_, text) = paths
        .iter()
        .find(|(p, _)| p == "_collection.json")
        .ok_or("There's no _collection.json at the top of this folder.")?;
    let mut collection: Collection =
        serde_json::from_value(parse("_collection.json", text)?).map_err(|e| format!("_collection.json: {e}"))?;
    if collection.id.trim().is_empty() {
        collection.id = new_id();
    }
    let mut sorted: Vec<&(String, String)> = paths.iter().filter(|(p, _)| p.ends_with(".json")).collect();
    // Parents' _folder.json before their children's.
    sorted.sort_by_key(|(p, _)| (p.matches('/').count(), p.clone()));

    let mut folders: Vec<Folder> = Vec::new();
    let mut dirs: HashMap<String, String> = HashMap::new();
    let mut seen: HashSet<String> = HashSet::new();
    let parent_of = |path: &str| path.rsplit_once('/').map(|(d, _)| d.to_owned()).unwrap_or_default();
    for (path, text) in sorted.iter().filter(|(p, _)| p.ends_with("/_folder.json")) {
        let dir = parent_of(path);
        let value = match parse(path, text) {
            Ok(v) => v,
            Err(e) => {
                warnings.push(e);
                continue;
            }
        };
        let mut folder: Folder = match serde_json::from_value(value) {
            Ok(f) => f,
            Err(e) => {
                warnings.push(format!("{path}: {e}"));
                continue;
            }
        };
        if folder.id.trim().is_empty() || !seen.insert(folder.id.clone()) {
            folder.id = new_id();
            seen.insert(folder.id.clone());
        }
        folder.collection_id.clone_from(&collection.id);
        folder.parent_folder_id = dirs.get(&parent_of(&dir)).cloned();
        if folder.name.trim().is_empty() {
            folder.name = dir.rsplit('/').next().unwrap_or(&dir).to_owned();
        }
        dirs.insert(dir, folder.id.clone());
        folders.push(folder);
    }

    let mut requests: Vec<ApiRequest> = Vec::new();
    for (path, text) in sorted.iter().filter(|(p, _)| {
        let name = p.rsplit('/').next().unwrap_or(p);
        !name.starts_with('_')
    }) {
        let value = match parse(path, text) {
            Ok(v) => v,
            Err(e) => {
                warnings.push(e);
                continue;
            }
        };
        let mut request: ApiRequest = match serde_json::from_value(value) {
            Ok(r) => r,
            Err(e) => {
                warnings.push(format!("{path}: {e}"));
                continue;
            }
        };
        let dir = parent_of(path);
        if !dir.is_empty() && !dirs.contains_key(&dir) {
            warnings.push(format!("{path} is in a folder with no _folder.json, so it went to the collection's top."));
        }
        // A copied file keeps its original's id: give the copy its own.
        if request.id.trim().is_empty() || !seen.insert(request.id.clone()) {
            request.id = new_id();
            seen.insert(request.id.clone());
        }
        request.collection_id = Some(collection.id.clone());
        request.folder_id = dirs.get(&dir).cloned();
        if request.name.trim().is_empty() {
            request.name = path.rsplit('/').next().unwrap_or(path).trim_end_matches(".json").to_owned();
        }
        requests.push(request);
    }
    let export = CollectionExport {
        schema: "reqlo.collection".into(),
        version: 1,
        exported_at: crate::model::now_ms(),
        collection,
        folders,
        requests,
    };
    Ok((export, warnings))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ApiRequest, Collection};

    fn folder(id: &str, parent: Option<&str>, name: &str, position: f64) -> Folder {
        Folder {
            id: id.into(),
            parent_folder_id: parent.map(Into::into),
            name: name.into(),
            position,
            ..Folder::default()
        }
    }

    fn request(name: &str, folder: Option<&str>, position: f64) -> ApiRequest {
        ApiRequest { name: name.into(), folder_id: folder.map(Into::into), position, ..ApiRequest::default() }
    }

    #[test]
    fn lays_out_one_file_per_request() {
        let export = CollectionExport {
            schema: "reqlo.collection".into(),
            version: 1,
            exported_at: 0,
            collection: Collection { id: "c".into(), name: "Shop".into(), ..Collection::default() },
            folders: vec![
                folder("b", None, "Orders", 1.0),
                folder("a", None, "User Accounts!", 0.0),
                folder("n", Some("a"), "Admin", 0.0),
                folder("d", None, "orders", 2.0),
            ],
            requests: vec![
                request("Get user", Some("a"), 1.0),
                request("Get user", Some("a"), 2.0),
                request("", None, 0.0),
                request("Ban", Some("n"), 0.0),
                request("Health check", None, 1.0),
            ],
        };
        let paths: Vec<_> = files(&export).into_iter().map(|f| f.path).collect();
        assert_eq!(
            paths,
            [
                "_collection.json",
                "user-accounts/_folder.json",
                "user-accounts/admin/_folder.json",
                "orders/_folder.json",
                "orders-2/_folder.json",
                "untitled.json",
                "user-accounts/admin/ban.json",
                "user-accounts/get-user.json",
                "health-check.json",
                "user-accounts/get-user-2.json",
            ]
        );
        let collection: serde_json::Value = serde_json::from_str(&files(&export)[0].content).unwrap();
        assert_eq!(collection["name"], "Shop");
        assert!(collection.get("defaults").is_some());
    }

    #[test]
    fn reads_back_what_it_wrote() {
        let mut export = CollectionExport {
            schema: "reqlo.collection".into(),
            version: 1,
            exported_at: 0,
            collection: Collection {
                id: "c".into(),
                name: "Shop".into(),
                docs: "# Shop".into(),
                ..Collection::default()
            },
            folders: vec![folder("a", None, "Users", 0.0), folder("n", Some("a"), "Admin", 0.0)],
            requests: vec![
                request("Get user", Some("a"), 1.0),
                request("Ban", Some("n"), 0.0),
                request("Health", None, 1.0),
            ],
        };
        for (i, r) in export.requests.iter_mut().enumerate() {
            r.id = format!("r{i}");
            r.collection_id = Some("c".into());
        }
        for f in &mut export.folders {
            f.collection_id = "c".into();
        }
        let written: Vec<(String, String)> = files(&export).into_iter().map(|f| (f.path, f.content)).collect();
        let (back, warnings) = read(&written).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(back.collection, export.collection);
        assert_eq!(back.folders, export.folders);
        let mut requests = back.requests.clone();
        requests.sort_by(|a, b| a.id.cmp(&b.id));
        assert_eq!(requests, export.requests);

        // Edited in the repo: Ban moved to the top, Health copied, a bad file.
        let mut edited: Vec<(String, String)> = written
            .iter()
            .map(
                |(p, t)| {
                    if p == "users/admin/ban.json" { ("ban.json".into(), t.clone()) } else { (p.clone(), t.clone()) }
                },
            )
            .collect();
        let health = written.iter().find(|(p, _)| p == "health.json").unwrap().1.clone();
        edited.push(("users/health-copy.json".into(), health));
        edited.push(("broken.json".into(), "{".into()));
        let (back, warnings) = read(&edited).unwrap();
        assert_eq!(warnings.len(), 1);
        let ban = back.requests.iter().find(|r| r.name == "Ban").unwrap();
        assert_eq!((ban.id.as_str(), ban.folder_id.as_deref()), ("r1", None));
        let copies: Vec<_> = back.requests.iter().filter(|r| r.name == "Health").collect();
        assert_eq!(copies.len(), 2);
        assert_ne!(copies[0].id, copies[1].id);
        assert!(read(&[("x.json".into(), "{}".into())]).is_err());
    }
}
