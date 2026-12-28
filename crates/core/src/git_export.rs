//! A collection as a tree of small JSON files, one per request and a
//! `_folder.json` per folder, so it can live in Git and diff by request.
//! The layout matches the web build's Git export.

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use serde_json::json;

use crate::export::CollectionExport;
use crate::model::Folder;

#[derive(Debug, Clone, PartialEq)]
pub struct GitFile {
    /// Relative, `/`-separated.
    pub path: String,
    pub content: String,
}

/// Lowercase ASCII words joined by `-`, as the web build names files.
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
    // Depth first, parents before children, as the web build writes them.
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
}
