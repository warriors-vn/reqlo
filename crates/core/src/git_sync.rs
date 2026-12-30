//! Keeping a folder in step with a collection: the files
//! [`git_export::files`](crate::git_export::files) gives are written there,
//! and request files it no longer gives are taken away.

use std::collections::HashSet;
use std::path::Path;

use crate::git_export::GitFile;

#[derive(Debug, Default, PartialEq)]
pub struct Changes {
    pub written: usize,
    pub removed: usize,
}

/// The id in a `_collection.json`, if it reads as one.
fn collection_id(text: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    Some(v.get("id")?.as_str()?.to_owned())
}

/// The `.json` files under `dir`, relative and `/`-separated, leaving out
/// hidden folders such as `.git`.
fn json_files(root: &Path, dir: &Path, out: &mut Vec<String>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            json_files(root, &path, out)?;
        } else if name.ends_with(".json") {
            let rel = path.strip_prefix(root).unwrap_or(&path);
            out.push(rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/"));
        }
    }
    Ok(())
}

/// The `.json` and `.bru` files under `dir` with their text, relative and
/// `/`-separated, leaving out hidden folders such as `.git` and
/// `node_modules`: what a collection folder (one Reqlo wrote for Git, a
/// Bruno one, a Postman data dump) is read from.
pub fn folder_files(dir: &Path) -> Vec<(String, String)> {
    let mut files = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(at) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&at) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                if !name.starts_with('.') && name != "node_modules" && files.len() < 5000 {
                    stack.push(path);
                }
            } else if name.ends_with(".bru") || name.ends_with(".json") {
                let Ok(text) = std::fs::read_to_string(&path) else { continue };
                let Ok(rel) = path.strip_prefix(dir) else { continue };
                let rel = rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
                files.push((rel, text));
            }
        }
    }
    files
}

/// Removes the folders under `dir` left empty, not `dir` itself.
fn prune_empty(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && !entry.file_name().to_string_lossy().starts_with('.') {
            prune_empty(&path);
            let _ = std::fs::remove_dir(&path);
        }
    }
}

/// Writes `files` (the collection `id`) into `root`, only those that
/// changed, and removes the `.json` files there it doesn't name. Refuses a
/// folder that holds another collection, so a wrong pick can't wipe it.
pub fn apply(root: &Path, id: &str, files: &[GitFile]) -> Result<Changes, String> {
    let marker = root.join("_collection.json");
    if let Ok(text) = std::fs::read_to_string(&marker)
        && collection_id(&text).is_some_and(|other| other != id)
    {
        return Err(format!("{} holds another collection.", root.display()));
    }
    std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let mut changes = Changes::default();
    let wanted: HashSet<&str> = files.iter().map(|f| f.path.as_str()).collect();
    // Only a folder this collection wrote before is tidied, so the first
    // sync into a folder with other JSON in it takes nothing away.
    if marker.exists() {
        let mut present = Vec::new();
        json_files(root, root, &mut present).map_err(|e| e.to_string())?;
        for path in present.iter().filter(|p| !wanted.contains(p.as_str())) {
            std::fs::remove_file(root.join(path)).map_err(|e| e.to_string())?;
            changes.removed += 1;
        }
    }
    for file in files {
        let path = root.join(&file.path);
        if std::fs::read_to_string(&path).is_ok_and(|old| old == file.content) {
            continue;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&path, &file.content).map_err(|e| format!("{}: {e}", path.display()))?;
        changes.written += 1;
    }
    if changes.removed > 0 {
        prune_empty(root);
    }
    Ok(changes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, content: &str) -> GitFile {
        GitFile { path: path.into(), content: content.into() }
    }

    #[test]
    fn writes_changes_and_removes_what_went() {
        let root = std::env::temp_dir().join(format!("reqlo-git-sync-{}", crate::model::new_id()));
        let first = [
            file("_collection.json", r#"{"id":"c1"}"#),
            file("users/_folder.json", "{}"),
            file("users/list.json", "1"),
        ];
        assert_eq!(apply(&root, "c1", &first).unwrap(), Changes { written: 3, removed: 0 });
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".git/x.json"), "keep").unwrap();
        std::fs::write(root.join("README.md"), "keep").unwrap();
        assert_eq!(apply(&root, "c1", &first).unwrap(), Changes::default());

        let second = [file("_collection.json", r#"{"id":"c1"}"#), file("ping.json", "2")];
        assert_eq!(apply(&root, "c1", &second).unwrap(), Changes { written: 1, removed: 2 });
        assert!(!root.join("users").exists());
        assert!(root.join(".git/x.json").exists() && root.join("README.md").exists());

        assert!(apply(&root, "c2", &second).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
