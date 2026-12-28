//! The URL bar and the Params table show one query: the bar shows the
//! stored base URL with the enabled rows, and text typed into it splits back
//! into a base URL and rows.

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};

use crate::model::Kv;

/// What `encodeURIComponent` escapes.
const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');

/// Splits around `{{var}}` tokens, which pass through untouched: encoding
/// them would send `%7B%7Bvar%7D%7D` instead of the variable's value.
fn pieces(text: &str) -> Vec<(bool, &str)> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let Some(len) = rest[start + 2..].find("}}") else { break };
        let end = start + 2 + len + 2;
        if start > 0 {
            out.push((false, &rest[..start]));
        }
        out.push((true, &rest[start..end]));
        rest = &rest[end..];
    }
    if !rest.is_empty() {
        out.push((false, rest));
    }
    out
}

fn encode(text: &str) -> String {
    pieces(text)
        .into_iter()
        .map(
            |(template, piece)| {
                if template { piece.to_owned() } else { utf8_percent_encode(piece, COMPONENT).to_string() }
            },
        )
        .collect()
}

fn decode(text: &str) -> String {
    if pieces(text).iter().any(|(template, _)| *template) {
        return text.to_owned();
    }
    let spaced = text.replace('+', " ");
    percent_decode_str(&spaced).decode_utf8().map(|s| s.into_owned()).unwrap_or_else(|_| text.to_owned())
}

/// What the URL bar shows: the base URL and the enabled query rows.
pub fn compose(url: &str, params: &[Kv]) -> String {
    let pairs: Vec<String> = params
        .iter()
        .filter(|p| p.enabled && !(p.key.is_empty() && p.value.is_empty()))
        .map(|p| format!("{}={}", encode(&p.key), encode(&p.value)))
        .collect();
    if pairs.is_empty() {
        return url.to_owned();
    }
    let join = if url.contains('?') { '&' } else { '?' };
    format!("{url}{join}{}", pairs.join("&"))
}

/// Text typed into the URL bar as a base URL and query rows. The query
/// becomes the enabled rows, reusing the existing ones' ids by position;
/// disabled rows stay, as they aren't in the URL at all.
pub fn split(text: &str, params: &[Kv]) -> (String, Vec<Kv>) {
    let disabled = || params.iter().filter(|p| !p.enabled).cloned();
    let Some(at) = text.find('?') else {
        return (text.to_owned(), disabled().collect());
    };
    let query = &text[at + 1..];
    let mut existing = params.iter().filter(|p| p.enabled);
    let mut rows: Vec<Kv> = if query.is_empty() { Vec::new() } else { query.split('&').collect() }
        .into_iter()
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            let (key, value) = (decode(key), decode(value));
            match existing.next() {
                Some(prev) => Kv { key, value, ..prev.clone() },
                None => Kv::new(key, value),
            }
        })
        .collect();
    rows.extend(disabled());
    (text[..at].to_owned(), rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kv(key: &str, value: &str, enabled: bool) -> Kv {
        Kv { enabled, ..Kv::new(key, value) }
    }

    #[test]
    fn shows_enabled_rows_in_the_url() {
        let params = [kv("q", "a b&c", true), kv("off", "1", false), kv("t", "{{token}}", true), kv("", "", true)];
        assert_eq!(compose("https://x.io/s", &params), "https://x.io/s?q=a%20b%26c&t={{token}}");
        assert_eq!(compose("https://x.io/s?v=1", &params[..1]), "https://x.io/s?v=1&q=a%20b%26c");
        assert_eq!(compose("https://x.io", &[]), "https://x.io");
    }

    #[test]
    fn splits_typed_text_into_rows() {
        let params = [kv("q", "old", true), kv("off", "1", false)];
        let (url, rows) = split("https://x.io/s?q=a+b%26c&flag&t={{token}}", &params);
        assert_eq!(url, "https://x.io/s");
        let shown: Vec<_> = rows.iter().map(|r| (r.key.as_str(), r.value.as_str(), r.enabled)).collect();
        assert_eq!(shown, [("q", "a b&c", true), ("flag", "", true), ("t", "{{token}}", true), ("off", "1", false)]);
        assert_eq!(rows[0].id, params[0].id);
        let (url, rows) = split("https://x.io/s", &params);
        assert_eq!(url, "https://x.io/s");
        assert_eq!(rows.len(), 1);
        assert_eq!(split("https://x.io/s?", &params).1.len(), 1);
        assert_eq!(split("https://x.io/s?bad=%E0", &[]).1[0].value, "%E0");
    }
}
