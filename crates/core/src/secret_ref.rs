//! Variables whose value names a secret kept in a password manager, read
//! through its own command-line tool when a request needs it:
//!
//! * `op://vault/item/field`: 1Password, `op read`.
//! * `bw://item/field`: Bitwarden, `bw get`; the field is `password`,
//!   `username`, `totp`, `notes`, `uri` or a custom field's name, and
//!   `password` when left out. The `bw` session must be unlocked.
//! * `vault://path#field`: HashiCorp Vault, `vault kv get -field`.
//!
//! What is read stays in memory for a few minutes, never on disk.

use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::template::VarMap;

/// How long a secret read is reused before it is read again.
const KEEP_FOR: Duration = Duration::from_secs(5 * 60);

static CACHE: Mutex<Option<HashMap<String, (String, Instant)>>> = Mutex::new(None);

/// What to run to read one reference.
#[derive(Debug, PartialEq, Eq)]
struct Lookup {
    /// `op`, `bw` or `vault`, or what `REQLO_OP_BIN`, `REQLO_BW_BIN` or
    /// `REQLO_VAULT_BIN` names instead.
    tool: &'static str,
    args: Vec<String>,
    /// A Bitwarden custom field, read out of the item's JSON.
    custom_field: Option<String>,
}

const BW_FIELDS: &[&str] = &["password", "username", "totp", "notes", "uri"];

/// The lookup for `value` if it is a reference.
fn lookup(value: &str) -> Option<Lookup> {
    let value = value.trim();
    if value.starts_with("op://") && value.len() > 5 {
        return Some(Lookup {
            tool: "op",
            args: vec!["read".into(), "--no-newline".into(), value.into()],
            custom_field: None,
        });
    }
    if let Some(rest) = value.strip_prefix("bw://").filter(|r| !r.is_empty()) {
        let (item, field) = match rest.rsplit_once('/') {
            Some((item, field)) if !item.is_empty() && !field.is_empty() => (item, field),
            _ => (rest.trim_end_matches('/'), "password"),
        };
        return Some(if BW_FIELDS.contains(&field) {
            Lookup { tool: "bw", args: vec!["get".into(), field.into(), item.into()], custom_field: None }
        } else {
            Lookup {
                tool: "bw",
                args: vec!["get".into(), "item".into(), item.into()],
                custom_field: Some(field.into()),
            }
        });
    }
    if let Some(rest) = value.strip_prefix("vault://") {
        let (path, field) = rest.rsplit_once('#')?;
        if path.is_empty() || field.is_empty() {
            return None;
        }
        return Some(Lookup {
            tool: "vault",
            args: vec!["kv".into(), "get".into(), format!("-field={field}"), path.into()],
            custom_field: None,
        });
    }
    None
}

/// Whether `value` names a secret to read.
pub fn is_reference(value: &str) -> bool {
    lookup(value).is_some()
}

/// The password manager a reference reads from, for showing it.
pub fn source_name(value: &str) -> Option<&'static str> {
    lookup(value).map(|l| match l.tool {
        "op" => "1Password",
        "bw" => "Bitwarden",
        _ => "Vault",
    })
}

fn cached(reference: &str) -> Option<String> {
    let mut cache = CACHE.lock().ok()?;
    let map = cache.get_or_insert_with(HashMap::new);
    match map.get(reference) {
        Some((value, at)) if at.elapsed() < KEEP_FOR => Some(value.clone()),
        Some(_) => {
            map.remove(reference);
            None
        }
        None => None,
    }
}

/// Forgets every secret read, so the next use reads it again.
pub fn forget() {
    if let Ok(mut cache) = CACHE.lock() {
        *cache = None;
    }
}

/// `text` with every secret read lately put out of sight, for what is kept
/// on disk such as History.
pub fn mask(text: &str) -> String {
    let Ok(cache) = CACHE.lock() else { return text.to_owned() };
    let mut secrets: Vec<&str> =
        cache.iter().flat_map(|m| m.values()).map(|(v, _)| v.as_str()).filter(|v| v.len() >= 4).collect();
    // A secret inside a longer one goes after it.
    secrets.sort_by_key(|v| std::cmp::Reverse(v.len()));
    let mut out = text.to_owned();
    for secret in secrets {
        if out.contains(secret) {
            out = out.replace(secret, "••••");
        }
        let encoded = url_encoded(secret);
        if encoded != secret && out.contains(&encoded) {
            out = out.replace(&encoded, "••••");
        }
    }
    out
}

/// How `text` reads in a URL's query.
fn url_encoded(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The references among `vars` not read lately, each once.
pub fn unread(vars: &VarMap) -> Vec<String> {
    let mut refs: Vec<String> =
        vars.values().filter(|v| is_reference(v) && cached(v.trim()).is_none()).map(|v| v.trim().to_owned()).collect();
    refs.sort();
    refs.dedup();
    refs
}

/// Puts what was read in place of each reference among `vars`. A reference
/// not read yet is left as it is.
pub fn fill(vars: &mut VarMap) {
    for value in vars.values_mut() {
        if is_reference(value)
            && let Some(secret) = cached(value.trim())
        {
            *value = secret;
        }
    }
}

fn program(tool: &str) -> String {
    let var = match tool {
        "op" => "REQLO_OP_BIN",
        "bw" => "REQLO_BW_BIN",
        _ => "REQLO_VAULT_BIN",
    };
    std::env::var(var).ok().filter(|p| !p.is_empty()).unwrap_or_else(|| tool.to_owned())
}

/// Reads one reference with its tool, blocking until it answers.
pub fn read(reference: &str) -> Result<String, String> {
    let reference = reference.trim();
    if let Some(value) = cached(reference) {
        return Ok(value);
    }
    let lookup = lookup(reference).ok_or_else(|| format!("{reference} is not a secret reference"))?;
    let program = program(lookup.tool);
    let output =
        Command::new(&program).args(&lookup.args).stdin(Stdio::null()).output().map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => {
                format!("Couldn't read {reference}: the `{program}` command isn't installed")
            }
            _ => format!("Couldn't read {reference}: {e}"),
        })?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        let said = said.trim();
        let said = if said.is_empty() {
            format!("`{program}` failed")
        } else {
            said.lines().last().unwrap_or(said).to_owned()
        };
        return Err(format!("Couldn't read {reference}: {said}"));
    }
    let text =
        String::from_utf8(output.stdout).map_err(|_| format!("Couldn't read {reference}: the answer isn't text"))?;
    let value = match &lookup.custom_field {
        None => text.strip_suffix('\n').map(|t| t.strip_suffix('\r').unwrap_or(t)).unwrap_or(&text).to_owned(),
        Some(field) => custom_field(&text, field)
            .ok_or_else(|| format!("Couldn't read {reference}: the item has no field “{field}”"))?,
    };
    if let Ok(mut cache) = CACHE.lock() {
        cache.get_or_insert_with(HashMap::new).insert(reference.to_owned(), (value.clone(), Instant::now()));
    }
    Ok(value)
}

/// A custom field's value in a Bitwarden item's JSON.
fn custom_field(item: &str, field: &str) -> Option<String> {
    let item: serde_json::Value = serde_json::from_str(item).ok()?;
    item.get("fields")?.as_array()?.iter().find(|f| f.get("name").and_then(|n| n.as_str()) == Some(field)).map(|f| {
        f.get("value")
            .map(|v| {
                v.as_str().map(str::to_owned).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() })
            })
            .unwrap_or_default()
    })
}

/// Reads every reference, stopping at the first that fails.
pub fn read_all(references: &[String]) -> Result<(), String> {
    references.iter().try_for_each(|r| read(r).map(drop))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_and_what_reads_them() {
        assert_eq!(
            lookup("op://Dev/Stripe/api key").unwrap().args,
            ["read", "--no-newline", "op://Dev/Stripe/api key"]
        );
        assert_eq!(lookup("bw://GitHub").unwrap().args, ["get", "password", "GitHub"]);
        assert_eq!(lookup("bw://GitHub/username").unwrap().args, ["get", "username", "GitHub"]);
        let custom = lookup("bw://Team/Staging/API key").unwrap();
        assert_eq!(
            (custom.args, custom.custom_field.as_deref()),
            (vec!["get".into(), "item".into(), "Team/Staging".into()], Some("API key"))
        );
        assert_eq!(lookup("vault://secret/app#password").unwrap().args, ["kv", "get", "-field=password", "secret/app"]);
        for not in ["op://", "bw://", "vault://secret/app", "vault://#x", "https://x.io", "{{token}}", ""] {
            assert!(!is_reference(not), "{not}");
        }
        assert_eq!(source_name(" bw://x "), Some("Bitwarden"));
        assert_eq!(
            custom_field(r#"{"fields":[{"name":"API key","value":"k-1"},{"name":"n","value":null}]}"#, "API key")
                .as_deref(),
            Some("k-1")
        );
    }

    #[cfg(unix)]
    #[test]
    fn reads_through_the_tool_and_fills_variables() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("reqlo-secret-ref-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("vault");
        std::fs::write(
            &fake,
            "#!/bin/sh\ncount=$(cat \"$0.n\" 2>/dev/null || echo 0); echo $((count+1)) > \"$0.n\"\n\
             [ \"$4\" = secret/app ] || { echo 'No value found at secret/other' >&2; exit 2; }\n\
             printf 's3cr3t-%s\\n' \"$3\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        // SAFETY: only this test reads REQLO_VAULT_BIN.
        unsafe { std::env::set_var("REQLO_VAULT_BIN", &fake) };

        let mut vars = VarMap::new();
        vars.insert("token".into(), "vault://secret/app#password".into());
        vars.insert("plain".into(), "hello".into());
        assert_eq!(unread(&vars), ["vault://secret/app#password"]);
        read_all(&unread(&vars)).unwrap();
        assert!(unread(&vars).is_empty());
        fill(&mut vars);
        assert_eq!((vars["token"].as_str(), vars["plain"].as_str()), ("s3cr3t--field=password", "hello"));
        read("vault://secret/app#password").unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("vault.n")).unwrap().trim(), "1", "read once, then reused");
        assert_eq!(mask("https://x.io/?k=s3cr3t--field=password&q=1"), "https://x.io/?k=••••&q=1");
        assert_eq!(mask("k=s3cr3t--field%3Dpassword"), "k=••••");

        let e = read("vault://secret/other#password").unwrap_err();
        assert_eq!(e, "Couldn't read vault://secret/other#password: No value found at secret/other");
        unsafe { std::env::set_var("REQLO_VAULT_BIN", dir.join("missing")) };
        assert!(read("vault://secret/x#y").unwrap_err().contains("isn't installed"));
        forget();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
