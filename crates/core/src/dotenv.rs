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

/// A file's pairs as variables; names that look like credentials are
/// secret.
pub fn variables(pairs: &[(String, String)]) -> Vec<Kv> {
    pairs
        .iter()
        .map(|(key, value)| {
            let mut kv = Kv::new(key, value);
            if looks_secret(key) {
                kv.secret = Some(true);
            }
            kv
        })
        .collect()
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

/// Variables as a `.env` file that [`parse`] reads back the same. A
/// disabled variable is written commented out; a key a `.env` file can't
/// hold is left out and counted.
pub fn write(title: &str, variables: &[Kv]) -> (String, usize) {
    let mut out = format!("# {}, exported from Reqlo\n", title.replace('\n', " "));
    let mut skipped = 0;
    for v in variables.iter().filter(|v| !v.key.trim().is_empty()) {
        let key = v.key.trim();
        if !valid_key(key) {
            skipped += 1;
            continue;
        }
        if !v.enabled {
            if v.value.contains('\n') {
                skipped += 1;
                continue;
            }
            out.push_str("# ");
        }
        out.push_str(key);
        out.push('=');
        out.push_str(&quote(&v.value));
        out.push('\n');
    }
    (out, skipped)
}

/// A value as written after `=`: bare when that reads back the same,
/// in double quotes otherwise.
fn quote(value: &str) -> String {
    let bare = value.chars().all(|c| !c.is_whitespace() && !matches!(c, '"' | '\'' | '\\' | '#'));
    if bare {
        return value.to_owned();
    }
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_what_it_reads_back() {
        let mut off = Kv::new("OFF", "1");
        off.enabled = false;
        let vars = [
            Kv::new("PLAIN", "https://api.shop/x?a=1"),
            Kv::new("EMPTY", ""),
            Kv::new("SPACE", "two words"),
            Kv::new("HASH", "a #b"),
            Kv::new("QUOTES", "say \"hi\" it's"),
            Kv::new("SLASH", "C:\\dir\\n"),
            Kv::new("LINES", "one\ntwo\tend"),
            Kv::new("DOLLAR", "${HOME}"),
            Kv::new("BAD KEY", "x"),
            off,
        ];
        let (text, skipped) = write("dev", &vars);
        assert_eq!(skipped, 1);
        assert!(text.starts_with("# dev, exported from Reqlo\n"));
        assert!(text.contains("\n# OFF=1\n"));
        let parsed = parse(&text);
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        let want: Vec<(String, String)> = vars[..8].iter().map(|v| (v.key.clone(), v.value.clone())).collect();
        assert_eq!(parsed.pairs, want);
    }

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
        assert_eq!(crate::model::merge_variables(&mut vars, &variables(&pairs)), (1, 1));
        assert_eq!(vars[0].value, "new");
        assert_eq!((vars[2].key.as_str(), vars[2].secret), ("API_TOKEN", Some(true)));
        assert_eq!(crate::model::merge_variables(&mut vars, &variables(&pairs)), (0, 0));
    }

    #[test]
    fn names_the_environment_after_the_file() {
        assert_eq!(environment_name(".env.staging"), "staging");
        assert_eq!(environment_name("prod.env"), "prod");
        assert_eq!(environment_name(".env"), ".env");
        assert!(is_env_file(".env.local") && is_env_file("dev.env") && !is_env_file("env.json"));
    }
}
