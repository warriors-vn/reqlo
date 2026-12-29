//! `.env` files, as dotenv tools read them, into environment variables.
//!
//! `KEY=value` lines, `export ` before the key allowed, `#` comments and
//! blank lines skipped. A value in single quotes is taken as written; one in
//! double quotes reads `\n`, `\t`, `\"` and `\\`, and either kind may run
//! over several lines. An unquoted value ends at ` #`. `${NAME}` stays as
//! written: it isn't a Reqlo variable.

use crate::model::Kv;

/// What a file gave, and the lines it couldn't read.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Parsed {
    pub pairs: Vec<(String, String)>,
    pub warnings: Vec<String>,
}

pub fn parse(text: &str) -> Parsed {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text).replace("\r\n", "\n");
    let mut out = Parsed::default();
    let mut lines = text.split('\n').enumerate();
    while let Some((ix, line)) = lines.next() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let body = trimmed.strip_prefix("export ").map(str::trim_start).unwrap_or(trimmed);
        let Some((key, rest)) = body.split_once('=') else {
            out.warnings.push(format!("Line {}: no “=” in “{}”, so it was skipped.", ix + 1, clip(trimmed)));
            continue;
        };
        let key = key.trim();
        if !valid_key(key) {
            out.warnings.push(format!("Line {}: “{}” isn't a variable name, so it was skipped.", ix + 1, clip(key)));
            continue;
        }
        let rest = rest.trim_start();
        let value = match rest.chars().next() {
            Some(quote @ ('"' | '\'')) => {
                let mut raw = rest[1..].to_owned();
                // A quote left open goes on over the next lines.
                let mut closed = closing(&raw, quote);
                while closed.is_none() {
                    let Some((_, next)) = lines.next() else { break };
                    raw.push('\n');
                    raw.push_str(next);
                    closed = closing(&raw, quote);
                }
                let Some(end) = closed else {
                    out.warnings.push(format!("Line {}: the {quote} quote isn't closed, so it was skipped.", ix + 1));
                    continue;
                };
                let inner = &raw[..end];
                if quote == '"' { unescape(inner) } else { inner.to_owned() }
            }
            _ => match rest.find(" #") {
                Some(at) => rest[..at].trim_end().to_owned(),
                None => rest.trim_end().to_owned(),
            },
        };
        out.pairs.push((key.to_owned(), value));
    }
    out
}

fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

fn clip(text: &str) -> String {
    match text.char_indices().nth(40) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

/// Where the quote that closes the value is, skipping escaped ones in a
/// double-quoted value.
fn closing(raw: &str, quote: char) -> Option<usize> {
    let mut escaped = false;
    for (i, c) in raw.char_indices() {
        if quote == '"' && c == '\\' && !escaped {
            escaped = true;
            continue;
        }
        if c == quote && !escaped {
            return Some(i);
        }
        escaped = false;
    }
    None
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(other @ ('"' | '\\' | '$')) => out.push(other),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Names that usually hold a credential, masked when imported.
pub fn looks_secret(key: &str) -> bool {
    let key = key.to_ascii_uppercase();
    ["SECRET", "TOKEN", "PASSWORD", "PASSWD", "API_KEY", "APIKEY", "PRIVATE", "CREDENTIAL"]
        .iter()
        .any(|word| key.contains(word))
}

/// Writes `pairs` into `variables`: a key already there gets the new value,
/// a new one is added at the end. Returns how many were added and updated.
pub fn merge(variables: &mut Vec<Kv>, pairs: &[(String, String)]) -> (usize, usize) {
    let (mut added, mut updated) = (0, 0);
    for (key, value) in pairs {
        match variables.iter_mut().find(|v| v.key == *key) {
            Some(existing) => {
                if existing.value != *value || !existing.enabled {
                    existing.value = value.clone();
                    existing.enabled = true;
                    updated += 1;
                }
            }
            None => {
                let mut kv = Kv::new(key, value);
                if looks_secret(key) {
                    kv.secret = Some(true);
                }
                variables.push(kv);
                added += 1;
            }
        }
    }
    (added, updated)
}

/// The environment name a file's name suggests: `.env.staging` is
/// “staging”, `prod.env` is “prod”, a bare `.env` is “.env”.
pub fn environment_name(file_name: &str) -> String {
    let name = file_name.trim();
    if let Some(rest) = name.strip_prefix(".env.").filter(|r| !r.is_empty()) {
        return rest.to_owned();
    }
    if let Some(rest) = name.strip_suffix(".env").filter(|r| !r.is_empty() && !r.ends_with('.')) {
        return rest.to_owned();
    }
    name.to_owned()
}

/// Whether a file's name says it's a `.env` file.
pub fn is_env_file(file_name: &str) -> bool {
    let name = file_name.trim().to_ascii_lowercase();
    name == ".env" || name.starts_with(".env.") || name.ends_with(".env")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_common_forms() {
        let text = "\u{feff}# comment\r\n\
                    BASE_URL=https://api.shop\r\n\
                    export TOKEN = abc123   # the dev one\n\
                    EMPTY=\n\
                    SINGLE='a #b $x'\n\
                    DOUBLE=\"line1\\nline \\\"2\\\"\"\n\
                    MULTI=\"first\n\
                    second\"\n\
                    nonsense\n\
                    BAD KEY=1\n\
                    URL=http://h/#frag\n";
        let parsed = parse(text);
        let pairs: Vec<(&str, &str)> = parsed.pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert_eq!(
            pairs,
            [
                ("BASE_URL", "https://api.shop"),
                ("TOKEN", "abc123"),
                ("EMPTY", ""),
                ("SINGLE", "a #b $x"),
                ("DOUBLE", "line1\nline \"2\""),
                ("MULTI", "first\nsecond"),
                ("URL", "http://h/#frag"),
            ]
        );
        assert_eq!(parsed.warnings.len(), 2, "{:?}", parsed.warnings);
        assert!(parsed.warnings[0].starts_with("Line 9:"), "{:?}", parsed.warnings);
    }

    #[test]
    fn an_open_quote_is_reported() {
        let parsed = parse("A=1\nB=\"never closed\nC=3");
        assert_eq!(parsed.pairs, [("A".to_owned(), "1".to_owned())]);
        assert!(parsed.warnings[0].contains("isn't closed"), "{:?}", parsed.warnings);
    }

    #[test]
    fn merges_into_the_variables_there() {
        let mut vars = vec![Kv::new("baseUrl", "old"), Kv::new("keep", "1")];
        let pairs = [("baseUrl".to_owned(), "new".to_owned()), ("API_TOKEN".to_owned(), "t".to_owned())];
        assert_eq!(merge(&mut vars, &pairs), (1, 1));
        assert_eq!(vars[0].value, "new");
        assert_eq!((vars[2].key.as_str(), vars[2].secret), ("API_TOKEN", Some(true)));
        assert_eq!(merge(&mut vars, &pairs), (0, 0));
    }

    #[test]
    fn names_the_environment_after_the_file() {
        assert_eq!(environment_name(".env.staging"), "staging");
        assert_eq!(environment_name("prod.env"), "prod");
        assert_eq!(environment_name(".env"), ".env");
        assert!(is_env_file(".env.local") && is_env_file("dev.env") && !is_env_file("env.json"));
    }
}
