//! What changed in one file of a synced folder since the last commit, told
//! by field (`url`, `headers[0].value`, `body`) rather than by line, since
//! each file is one request, folder or collection as JSON.

use std::path::Path;

use serde_json::Value;

use crate::compare::{LineDiff, diff_lines};
use crate::git_cli::{self, Change, ChangeKind};

/// Fields every save rewrites, which say nothing about the request.
const NOISE: [&str; 1] = ["updatedAt"];
/// Nesting past this depth is compared as a whole.
const MAX_DEPTH: usize = 12;
/// Field differences past this many are counted, not listed.
const MAX_FIELDS: usize = 200;

#[derive(Debug, Clone, PartialEq)]
pub struct FileDiff {
    /// The committed file this one came from, when the request was renamed
    /// and its file with it.
    pub renamed_from: Option<String>,
    /// The new file of a request renamed since, for its old file.
    pub renamed_to: Option<String>,
    pub state: State,
}

impl FileDiff {
    /// Whether nothing but the save time differs.
    pub fn is_same(&self) -> bool {
        matches!(&self.state, State::Fields { fields, more } if fields.is_empty() && *more == 0)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum State {
    /// Not in the last commit.
    New,
    /// Gone since the last commit.
    Deleted,
    Fields {
        fields: Vec<Field>,
        more: usize,
    },
    /// Not JSON on one side: by line.
    Lines(Vec<LineDiff>),
}

/// One field that differs; None for a side that hasn't it.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub path: String,
    pub before: Option<String>,
    pub after: Option<String>,
    /// For text over several lines, the lines that changed.
    pub lines: Option<Vec<LineDiff>>,
}

/// The file at `path` (relative to `dir`) against the last commit. `changes`
/// are the folder's, to find the file a renamed request was committed as.
pub fn diff(dir: &Path, path: &str, changes: &[Change]) -> Result<FileDiff, String> {
    let now = std::fs::read_to_string(dir.join(path)).ok();
    let mut before = git_cli::committed(dir, path)?;
    let mut renamed_from = None;
    if before.is_none()
        && let Some(id) = now.as_deref().and_then(id_of)
    {
        for c in changes.iter().filter(|c| c.kind == ChangeKind::Deleted) {
            if let Some(text) = git_cli::committed(dir, &c.path)?
                && id_of(&text).as_deref() == Some(id.as_str())
            {
                before = Some(text);
                renamed_from = Some(c.path.clone());
                break;
            }
        }
    }
    let mut now = now;
    let mut renamed_to = None;
    if now.is_none()
        && let Some(id) = before.as_deref().and_then(id_of)
    {
        for c in changes.iter().filter(|c| c.kind == ChangeKind::Added) {
            if let Ok(text) = std::fs::read_to_string(dir.join(&c.path))
                && id_of(&text).as_deref() == Some(id.as_str())
            {
                now = Some(text);
                renamed_to = Some(c.path.clone());
                break;
            }
        }
    }
    let state = match (before, now) {
        (None, _) => State::New,
        (Some(_), None) => State::Deleted,
        (Some(before), Some(now)) => compare(&before, &now),
    };
    Ok(FileDiff { renamed_from, renamed_to, state })
}

fn id_of(text: &str) -> Option<String> {
    let v: Value = serde_json::from_str(text).ok()?;
    Some(v.get("id")?.as_str()?.to_owned())
}

/// Two versions of one file.
pub fn compare(before: &str, now: &str) -> State {
    match (serde_json::from_str::<Value>(before), serde_json::from_str::<Value>(now)) {
        (Ok(mut a), Ok(mut b)) => {
            for v in [&mut a, &mut b] {
                if let Value::Object(map) = v {
                    for k in NOISE {
                        map.remove(k);
                    }
                }
            }
            let mut fields = Vec::new();
            walk(Some(&a), Some(&b), String::new(), 0, &mut fields);
            let more = fields.len().saturating_sub(MAX_FIELDS);
            fields.truncate(MAX_FIELDS);
            State::Fields { fields, more }
        }
        _ => State::Lines(diff_lines(before, now)),
    }
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() { key.to_owned() } else { format!("{path}.{key}") }
}

fn shown(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        v => v.to_string(),
    }
}

fn walk(a: Option<&Value>, b: Option<&Value>, path: String, depth: usize, out: &mut Vec<Field>) {
    // A row's own id (a header's, a form field's) is Reqlo's bookkeeping.
    if a == b || path.ends_with("].id") {
        return;
    }
    if depth <= MAX_DEPTH {
        match (a, b) {
            (Some(Value::Object(x)), Some(Value::Object(y))) => {
                let mut keys: Vec<&String> = x.keys().collect();
                keys.extend(y.keys().filter(|k| !x.contains_key(*k)));
                for k in keys {
                    walk(x.get(k), y.get(k), join(&path, k), depth + 1, out);
                }
                return;
            }
            (Some(Value::Array(x)), Some(Value::Array(y))) => {
                for i in 0..x.len().max(y.len()) {
                    walk(x.get(i), y.get(i), format!("{path}[{i}]"), depth + 1, out);
                }
                return;
            }
            // A field that came or went: its leaves, so a new header reads
            // as its name and value.
            (None, Some(v @ (Value::Object(_) | Value::Array(_))))
            | (Some(v @ (Value::Object(_) | Value::Array(_))), None)
                if !is_empty(v) =>
            {
                let added = a.is_none();
                let side = |item| if added { (None, Some(item)) } else { (Some(item), None) };
                match v {
                    Value::Object(m) => {
                        for (k, item) in m {
                            let (l, r) = side(item);
                            walk(l, r, join(&path, k), depth + 1, out);
                        }
                    }
                    Value::Array(items) => {
                        for (i, item) in items.iter().enumerate() {
                            let (l, r) = side(item);
                            walk(l, r, format!("{path}[{i}]"), depth + 1, out);
                        }
                    }
                    _ => {}
                }
                return;
            }
            _ => {}
        }
    }
    let (before, after) = (a.map(shown), b.map(shown));
    let lines = match (&before, &after) {
        (Some(l), Some(r)) if l.contains('\n') || r.contains('\n') => Some(diff_lines(l, r)),
        _ => None,
    };
    out.push(Field { path, before, after, lines });
}

fn is_empty(v: &Value) -> bool {
    match v {
        Value::Object(m) => m.is_empty(),
        Value::Array(a) => a.is_empty(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(state: State) -> Vec<(String, Option<String>, Option<String>)> {
        let State::Fields { fields, .. } = state else { panic!("{state:?}") };
        fields.into_iter().map(|f| (f.path, f.before, f.after)).collect()
    }

    #[test]
    fn tells_fields_not_lines() {
        let before = r#"{"id":"r1","url":"http://a/users","headers":[],"body":"{\n  \"a\": 1\n}","updatedAt":1,"auth":{"type":"inherit"}}"#;
        let now = r#"{"id":"r1","url":"http://a/users/7","headers":[{"id":"h1","key":"X-Trace","value":"on"}],"body":"{\n  \"a\": 2\n}","updatedAt":2,"auth":{"type":"inherit"}}"#;
        let got = fields(compare(before, now));
        let s = |v: &str| Some(v.to_owned());
        assert_eq!(
            got,
            [
                ("url".into(), s("http://a/users"), s("http://a/users/7")),
                ("headers[0].key".into(), None, s("X-Trace")),
                ("headers[0].value".into(), None, s("on")),
                ("body".into(), s("{\n  \"a\": 1\n}"), s("{\n  \"a\": 2\n}")),
            ]
        );
        let State::Fields { fields, .. } = compare(before, now) else { panic!() };
        let lines = fields[3].lines.as_ref().unwrap();
        assert_eq!(
            lines.iter().map(|l| (l.left.trim(), l.right.trim())).collect::<Vec<_>>(),
            [("", "\"a\": 2"), ("\"a\": 1", "")]
        );
        assert!(matches!(compare("a\nb", "a\nc"), State::Lines(_)));
    }

    #[test]
    fn a_renamed_request_is_compared_with_its_old_file() {
        let root = std::env::temp_dir().join(format!("reqlo-git-diff-{}", crate::model::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            assert!(
                std::process::Command::new("git").arg("-C").arg(&root).args(args).output().unwrap().status.success()
            )
        };
        git(&["init", "-q"]);
        git(&["config", "user.name", "T"]);
        git(&["config", "user.email", "t@example.invalid"]);
        git(&["config", "commit.gpgsign", "false"]);
        std::fs::write(root.join("old.json"), r#"{"id":"r1","name":"Old","url":"/a"}"#).unwrap();
        std::fs::write(root.join("gone.json"), r#"{"id":"r2"}"#).unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-qm", "one"]);
        std::fs::remove_file(root.join("old.json")).unwrap();
        std::fs::remove_file(root.join("gone.json")).unwrap();
        std::fs::write(root.join("new.json"), r#"{"id":"r1","name":"New","url":"/a"}"#).unwrap();
        std::fs::write(root.join("fresh.json"), r#"{"id":"r3"}"#).unwrap();
        let changes = git_cli::status(&root).unwrap().repo.unwrap().changes;
        let d = diff(&root, "new.json", &changes).unwrap();
        assert_eq!(d.renamed_from.as_deref(), Some("old.json"));
        assert_eq!(fields(d.state), [("name".into(), Some("Old".into()), Some("New".into()))]);
        assert_eq!(diff(&root, "fresh.json", &changes).unwrap().state, State::New);
        assert_eq!(diff(&root, "gone.json", &changes).unwrap().state, State::Deleted);
        let d = diff(&root, "old.json", &changes).unwrap();
        assert_eq!((d.renamed_to.as_deref(), fields(d.state).len()), (Some("new.json"), 1));
        let _ = std::fs::remove_dir_all(&root);
    }
}
