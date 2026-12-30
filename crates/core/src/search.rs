//! Search across a whole workspace: every request's URL, params, headers,
//! body, scripts, checks and docs, and the variables and docs of its
//! collections, folders and environments. Case is ignored. Secret values
//! (masked rows, passwords, tokens) are never searched, so a hit can't
//! show them.

use crate::model::{ApiRequest, Collection, Environment, Folder, Kv, RequestDefaults};

/// What a hit is in, to open it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Request(String),
    Collection(String),
    Folder(String),
    Environment(String),
}

/// Where in it the text was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Name,
    Url,
    Param(String),
    Header(String),
    Variable(String),
    Body,
    Auth,
    PreScript,
    PostScript,
    Check,
    Extract,
    Message,
    Docs,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub target: Target,
    pub place: Place,
    /// The line it was found on, cut down around it when long.
    pub snippet: String,
    /// Where the match sits in `snippet`, in bytes.
    pub at: std::ops::Range<usize>,
}

/// At most this many hits come back.
pub const MAX_HITS: usize = 200;
/// How many characters a snippet keeps either side of the match.
const AROUND: usize = 40;

/// The line `query` is first found on in `text`, ignoring case, cut down
/// around it, with where it sits.
fn find(text: &str, query: &str) -> Option<(String, std::ops::Range<usize>)> {
    // Lowercasing can change a character's length, so each byte of the
    // lowercased text keeps where its character starts in `text`.
    let mut lower = String::with_capacity(text.len());
    let mut from = Vec::with_capacity(text.len() + 1);
    for (i, c) in text.char_indices() {
        let before = lower.len();
        lower.extend(c.to_lowercase());
        from.resize(from.len() + lower.len() - before, i);
    }
    from.push(text.len());
    let needle = query.to_lowercase();
    let pos = lower.find(&needle)?;
    let (start, mut end) = (from[pos], from[pos + needle.len()]);
    if end <= start {
        // It ended inside one character's lowercase form: take that character.
        end = start + text[start..].chars().next().map_or(0, char::len_utf8);
    }
    let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[end..].find('\n').map_or(text.len(), |i| end + i);
    let before: Vec<(usize, char)> = text[line_start..start].char_indices().collect();
    let cut_start = if before.len() > AROUND { line_start + before[before.len() - AROUND].0 } else { line_start };
    let cut_end = text[end..line_end].char_indices().nth(AROUND).map_or(line_end, |(i, _)| end + i);
    let lead = if cut_start > line_start { "…" } else { "" };
    let tail = if cut_end < line_end { "…" } else { "" };
    let raw = &text[cut_start..cut_end];
    let trimmed = raw.trim_start();
    let shift = raw.len() - trimmed.len();
    let snippet = format!("{lead}{}{tail}", trimmed.trim_end());
    let from = lead.len() + (start - cut_start).saturating_sub(shift);
    Some((snippet, from..from + (end - start)))
}

struct Search<'a> {
    query: &'a str,
    hits: Vec<Hit>,
}

impl Search<'_> {
    /// Adds a hit when `text` holds the query; says whether it did.
    fn look(&mut self, target: &Target, place: Place, text: &str) -> bool {
        if self.hits.len() >= MAX_HITS || text.is_empty() {
            return false;
        }
        let Some((snippet, at)) = find(text, self.query) else { return false };
        self.hits.push(Hit { target: target.clone(), place, snippet, at });
        true
    }

    fn rows(&mut self, target: &Target, rows: &[Kv], place: fn(String) -> Place) {
        for kv in rows {
            // One hit a row: the key's when both match.
            if !self.look(target, place(kv.key.clone()), &kv.key) && kv.secret != Some(true) {
                let _ = self.look(target, place(kv.key.clone()), &kv.value);
            }
        }
    }

    fn defaults(&mut self, target: &Target, d: &RequestDefaults) {
        self.rows(target, &d.variables, Place::Variable);
        self.rows(target, &d.headers, Place::Header);
        self.rows(target, &d.query_params, Place::Param);
    }

    fn request(&mut self, r: &ApiRequest) {
        let t = Target::Request(r.id.clone());
        self.look(&t, Place::Name, &r.name);
        self.look(&t, Place::Url, &r.url);
        self.rows(&t, &r.query_params, Place::Param);
        self.rows(&t, &r.headers, Place::Header);
        let d = &r.body_drafts;
        // One body hit: the first of its drafts and form rows that has it.
        let texts = [&r.body, &d.json, &d.raw, &d.xml, &d.graphql.query, &d.graphql.variables];
        let form = d.url_encoded.iter().map(|kv| format!("{}={}", kv.key, kv.value));
        let form = form.chain(d.form_data.iter().map(|row| format!("{}={}", row.key, row.value)));
        let _ = texts.into_iter().any(|text| self.look(&t, Place::Body, text))
            || form.into_iter().any(|text| self.look(&t, Place::Body, &text));
        let a = &r.auth;
        for text in [&a.username, &a.key].into_iter().flatten() {
            self.look(&t, Place::Auth, text);
        }
        self.look(&t, Place::PreScript, &r.pre_request_script.source);
        self.look(&t, Place::PostScript, &r.post_response_script.source);
        for c in &r.assertions {
            self.look(&t, Place::Check, &format!("{} {}", c.path, c.expected));
        }
        for e in &r.extracts {
            self.look(&t, Place::Extract, &format!("{} → {}", e.path, e.variable_name));
        }
        for m in &r.websocket.message_drafts {
            self.look(&t, Place::Message, &m.body);
        }
        self.look(&t, Place::Docs, &r.docs);
    }
}

/// Every place `query` shows up, collections first, then folders,
/// requests and environments.
pub fn search(
    query: &str,
    collections: &[Collection],
    folders: &[Folder],
    requests: &[ApiRequest],
    environments: &[Environment],
) -> Vec<Hit> {
    let query = query.trim();
    if query.is_empty() {
        return Vec::new();
    }
    let mut s = Search { query, hits: Vec::new() };
    for c in collections {
        let t = Target::Collection(c.id.clone());
        s.look(&t, Place::Name, &c.name);
        s.defaults(&t, &c.defaults);
        s.look(&t, Place::Docs, &c.docs);
    }
    for f in folders {
        let t = Target::Folder(f.id.clone());
        s.look(&t, Place::Name, &f.name);
        s.defaults(&t, &f.defaults);
        s.look(&t, Place::Docs, &f.docs);
    }
    for r in requests {
        s.request(r);
    }
    for e in environments {
        let t = Target::Environment(e.id.clone());
        s.look(&t, Place::Name, &e.name);
        s.rows(&t, &e.variables, Place::Variable);
    }
    s.hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippets_cut_around_the_match() {
        let (s, at) = find("first line\n   let token = pm.response.json().TOKEN;\nlast", "token").unwrap();
        assert_eq!(s, "let token = pm.response.json().TOKEN;");
        assert_eq!(&s[at], "token");
        let long = format!("{}needle{}", "a".repeat(100), "b".repeat(100));
        let (s, at) = find(&long, "NEEDLE").unwrap();
        assert!(s.starts_with('…') && s.ends_with('…'));
        assert_eq!(&s[at], "needle");
        let (s, at) = find("Đăng nhập İstanbul xong", "xong").unwrap();
        assert_eq!(&s[at], "xong");
    }

    #[test]
    fn finds_everywhere_but_secrets() {
        let mut r = ApiRequest { name: "Login".into(), url: "{{host}}/login".into(), ..Default::default() };
        r.headers.push(Kv::new("X-Host", "abc"));
        r.post_response_script.source = "pm.environment.set('host', 1)".into();
        let mut secret = Kv::new("pass", "host-secret");
        secret.secret = Some(true);
        let env = Environment {
            name: "Dev".into(),
            variables: vec![Kv::new("host", "localhost"), secret],
            ..Default::default()
        };
        let hits = search("HOST", &[], &[], std::slice::from_ref(&r), std::slice::from_ref(&env));
        let places: Vec<&Place> = hits.iter().map(|h| &h.place).collect();
        assert_eq!(
            places,
            [&Place::Url, &Place::Header("X-Host".into()), &Place::PostScript, &Place::Variable("host".into())]
        );
        assert!(hits.iter().all(|h| !h.snippet.contains("secret")));
        assert!(search("  ", &[], &[], &[r], &[env]).is_empty());
    }
}
