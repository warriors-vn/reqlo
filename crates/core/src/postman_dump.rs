//! Postman's "Export data": a zip (or the folder it unpacks to) of every
//! collection and environment in the account, one JSON file each, and
//! perhaps the globals.

use std::io::Read as _;

use serde_json::Value;

use crate::export::Export;
use crate::model::Kv;
use crate::{postman, postman_env};

/// What a dump holds, converted.
#[derive(Debug, Default)]
pub struct Dump {
    pub collections: Vec<Export>,
    /// Environment names with their variables.
    pub environments: Vec<(String, Vec<Kv>)>,
    pub globals: Vec<Kv>,
    /// What didn't come across, one sentence each.
    pub warnings: Vec<String>,
}

/// A dump read no more than this, so a stray zip can't fill memory.
const MAX_UNPACKED: u64 = 512 << 20;

/// The JSON files in a zip, with their paths inside it.
pub fn unzip(bytes: &[u8]) -> Result<Vec<(String, String)>, String> {
    let mut archive =
        zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| format!("This zip can't be read: {e}"))?;
    let mut files = Vec::new();
    let mut total = 0u64;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| format!("This zip can't be read: {e}"))?;
        let Ok(name) = entry.name().map(|n| n.into_owned()) else { continue };
        if !entry.is_file() || !name.ends_with(".json") || name.starts_with("__MACOSX/") {
            continue;
        }
        total += entry.size();
        if total > MAX_UNPACKED {
            return Err("This zip unpacks to more than 512 MB, too much to import.".into());
        }
        let mut text = String::new();
        if entry.read_to_string(&mut text).is_ok() {
            files.push((name, text));
        }
    }
    Ok(files)
}

/// Whether the files look like a Postman export: at least one collection
/// or environment, and nothing that is neither.
pub fn looks_like(files: &[(String, String)]) -> bool {
    let mut any = false;
    for (path, text) in files {
        match kind(path, text) {
            Kind::Collection(_) | Kind::Variables(_) => any = true,
            Kind::Index => {}
            Kind::Other => return false,
        }
    }
    any
}

enum Kind {
    Collection(Value),
    Variables(postman_env::PostmanVariables),
    /// archive.json, which only lists the ids.
    Index,
    Other,
}

fn kind(path: &str, text: &str) -> Kind {
    if path.rsplit('/').next() == Some("archive.json") {
        return Kind::Index;
    }
    if let Some(vars) = postman_env::read(text) {
        return Kind::Variables(vars);
    }
    match serde_json::from_str::<Value>(text.strip_prefix('\u{feff}').unwrap_or(text)) {
        Ok(v) if postman::looks_like(&v) => Kind::Collection(v),
        _ => Kind::Other,
    }
}

/// Converts every collection, environment and the globals, in path order.
pub fn parse(files: &[(String, String)]) -> Dump {
    let mut files: Vec<&(String, String)> = files.iter().collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut dump = Dump::default();
    for (path, text) in files {
        match kind(path, text) {
            Kind::Collection(v) => {
                let (export, warnings) = postman::parse(&v);
                dump.collections.push(export);
                dump.warnings.extend(warnings);
            }
            Kind::Variables(vars) if vars.globals => {
                for kv in vars.variables {
                    match dump.globals.iter_mut().find(|g| g.key == kv.key) {
                        Some(g) => *g = kv,
                        None => dump.globals.push(kv),
                    }
                }
            }
            Kind::Variables(vars) => dump.environments.push((vars.name, vars.variables)),
            Kind::Index => {}
            Kind::Other => {
                dump.warnings.push(format!("“{path}” isn't a Postman collection or environment, so it was left out."))
            }
        }
    }
    dump
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    const COLLECTION: &str = r#"{"info": {"name": "Shop", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
        "item": [{"name": "Get", "request": {"method": "GET", "url": "{{base}}/x"}}]}"#;
    const ENV: &str = r#"{"name": "Staging", "values": [{"key": "base", "value": "https://s", "enabled": true}],
        "_postman_variable_scope": "environment"}"#;
    const GLOBALS: &str = r#"{"name": "Globals", "values": [{"key": "token", "value": "t", "type": "secret"}], "_postman_variable_scope": "globals"}"#;

    fn zipped(files: &[(&str, &str)]) -> Vec<u8> {
        let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, text) in files {
            out.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            out.write_all(text.as_bytes()).unwrap();
        }
        out.finish().unwrap().into_inner()
    }

    #[test]
    fn reads_a_postman_data_export() {
        let bytes = zipped(&[
            ("archive.json", r#"{"collection": {"a": true}}"#),
            ("collection/a.json", COLLECTION),
            ("environment/b.json", ENV),
            ("globals.json", GLOBALS),
            ("notes.txt", "not json"),
        ]);
        let files = unzip(&bytes).unwrap();
        assert_eq!(files.len(), 4);
        assert!(looks_like(&files));
        let dump = parse(&files);
        assert_eq!(dump.collections.len(), 1);
        let Export::Collection(c) = &dump.collections[0] else { panic!() };
        assert_eq!((c.collection.name.as_str(), c.requests.len()), ("Shop", 1));
        assert_eq!(dump.environments.len(), 1);
        assert_eq!(dump.environments[0].0, "Staging");
        assert_eq!(dump.environments[0].1[0].value, "https://s");
        assert_eq!(dump.globals.len(), 1);
        assert_eq!(dump.globals[0].secret, Some(true));
        assert!(dump.warnings.is_empty(), "{:?}", dump.warnings);
    }

    #[test]
    fn other_files_mean_it_isnt_a_postman_export() {
        let files = vec![("a.json".to_owned(), COLLECTION.to_owned()), ("b.json".to_owned(), "{}".to_owned())];
        assert!(!looks_like(&files));
        assert!(!looks_like(&[]));
        assert!(unzip(b"not a zip").is_err());
    }
}
