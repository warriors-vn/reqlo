//! The cookie jar: what servers set with `Set-Cookie`, kept per workspace and
//! sent back the way a browser would (RFC 6265, without a public suffix
//! list).

use serde::{Deserialize, Serialize};
use url::Url;

use crate::model::Millis;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cookie {
    pub name: String,
    pub value: String,
    /// Lowercase, without a leading dot.
    pub domain: String,
    /// Set without a Domain attribute: sent to that exact host only.
    pub host_only: bool,
    pub path: String,
    /// `None` lasts until the jar is cleared: there is no browser session
    /// to end.
    pub expires: Option<Millis>,
    pub secure: bool,
    pub http_only: bool,
    /// When it was first set, which orders the Cookie header.
    pub created: Millis,
}

impl Cookie {
    pub fn is_expired(&self, now: Millis) -> bool {
        self.expires.is_some_and(|e| e <= now)
    }

    fn matches(&self, url: &Url, now: Millis) -> bool {
        let Some(host) = url.host_str() else { return false };
        let host = host.to_ascii_lowercase();
        let domain_ok = if self.host_only { host == self.domain } else { domain_matches(&host, &self.domain) };
        domain_ok
            && path_matches(url.path(), &self.path)
            && (!self.secure || url.scheme() == "https" || is_loopback(&host))
            && !self.is_expired(now)
    }

    fn same_slot(&self, other: &Cookie) -> bool {
        self.name == other.name && self.domain == other.domain && self.path == other.path
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Jar {
    pub cookies: Vec<Cookie>,
}

impl Jar {
    /// Keeps what one `Set-Cookie` header value says, from a response to
    /// `url`. A cookie that is already expired removes the one it names.
    pub fn store(&mut self, header: &str, url: &Url, now: Millis) {
        let Some(cookie) = parse(header, url, now) else { return };
        let slot = self.cookies.iter().position(|c| c.same_slot(&cookie));
        match slot {
            _ if cookie.is_expired(now) => {
                if let Some(i) = slot {
                    self.cookies.remove(i);
                }
            }
            // In place, keeping when it was first set.
            Some(i) => self.cookies[i] = Cookie { created: self.cookies[i].created, ..cookie },
            None => self.cookies.push(cookie),
        }
    }

    /// The Cookie header for a request to `url`: longer paths first, then
    /// the oldest, as browsers send them.
    pub fn header_for(&self, url: &Url, now: Millis) -> Option<String> {
        let mut matching: Vec<&Cookie> = self.cookies.iter().filter(|c| c.matches(url, now)).collect();
        if matching.is_empty() {
            return None;
        }
        matching.sort_by(|a, b| b.path.len().cmp(&a.path.len()).then(a.created.cmp(&b.created)));
        Some(matching.iter().map(|c| format!("{}={}", c.name, c.value)).collect::<Vec<_>>().join("; "))
    }

    /// Drops the expired ones; whether anything was dropped.
    pub fn purge(&mut self, now: Millis) -> bool {
        let before = self.cookies.len();
        self.cookies.retain(|c| !c.is_expired(now));
        self.cookies.len() != before
    }

    /// The domains in the jar, sorted, each once.
    pub fn domains(&self) -> Vec<String> {
        let mut domains: Vec<String> = self.cookies.iter().map(|c| c.domain.clone()).collect();
        domains.sort();
        domains.dedup();
        domains
    }

    pub fn remove(&mut self, name: &str, domain: &str, path: &str) {
        self.cookies.retain(|c| !(c.name == name && c.domain == domain && c.path == path));
    }

    pub fn remove_domain(&mut self, domain: &str) {
        self.cookies.retain(|c| c.domain != domain);
    }

    /// Adds a cookie written by hand, or puts it in place of `replacing`
    /// (its name, domain and path before the edit). One already in the new
    /// slot is overwritten; an edit keeps when the cookie was first set.
    pub fn put(&mut self, cookie: Cookie, replacing: Option<(&str, &str, &str)>) {
        let created = replacing
            .and_then(|(n, d, p)| self.cookies.iter().find(|c| c.name == n && c.domain == d && c.path == p))
            .map(|c| c.created);
        if let Some((n, d, p)) = replacing {
            self.remove(n, d, p);
        }
        let cookie = Cookie { created: created.unwrap_or(cookie.created), ..cookie };
        match self.cookies.iter().position(|c| c.same_slot(&cookie)) {
            Some(i) => self.cookies[i] = Cookie { created: self.cookies[i].created.min(cookie.created), ..cookie },
            None => self.cookies.push(cookie),
        }
    }
}

/// A cookie as someone types it in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Draft {
    pub name: String,
    pub value: String,
    /// A host (`api.example.com`) or a URL to take it from.
    pub domain: String,
    pub path: String,
    pub expires: Option<Millis>,
    pub secure: bool,
    pub http_only: bool,
    /// Sent to the domain's subdomains too.
    pub subdomains: bool,
}

/// What's wrong with a [`Draft`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftError {
    /// No name, or one with `=`, `;`, spaces or control characters.
    Name,
    /// `;` or control characters in the value.
    Value,
    Domain,
    /// Not starting with `/`.
    Path,
}

impl Draft {
    pub fn from_cookie(cookie: &Cookie) -> Self {
        Self {
            name: cookie.name.clone(),
            value: cookie.value.clone(),
            domain: cookie.domain.clone(),
            path: cookie.path.clone(),
            expires: cookie.expires,
            secure: cookie.secure,
            http_only: cookie.http_only,
            subdomains: !cookie.host_only,
        }
    }

    pub fn build(&self, now: Millis) -> Result<Cookie, DraftError> {
        let name = self.name.trim();
        let bad_name = |c: char| c.is_control() || c.is_whitespace() || "=;,".contains(c);
        if name.is_empty() || name.contains(bad_name) {
            return Err(DraftError::Name);
        }
        let value = self.value.trim();
        if value.contains(|c: char| c.is_control() || c == ';') {
            return Err(DraftError::Value);
        }
        let domain = self.domain.trim();
        let domain = match Url::parse(domain) {
            Ok(url) if url.host_str().is_some() => url.host_str().unwrap_or_default().to_owned(),
            _ => domain.trim_start_matches('.').to_owned(),
        }
        .to_ascii_lowercase();
        let domain = domain.trim_matches(['[', ']']).to_owned();
        if domain.is_empty() || domain.contains(|c: char| c.is_whitespace() || "/;,?#@".contains(c)) {
            return Err(DraftError::Domain);
        }
        let path = match self.path.trim() {
            "" => "/",
            p if p.starts_with('/') => p,
            _ => return Err(DraftError::Path),
        };
        Ok(Cookie {
            name: name.to_owned(),
            value: value.to_owned(),
            host_only: !self.subdomains,
            domain,
            path: path.to_owned(),
            expires: self.expires,
            secure: self.secure,
            http_only: self.http_only,
            created: now,
        })
    }
}

/// One `Set-Cookie` value, as a response to `url` set it; `None` when it is
/// malformed or names a domain the response may not set cookies for.
pub fn parse(header: &str, url: &Url, now: Millis) -> Option<Cookie> {
    let host = url.host_str()?.to_ascii_lowercase();
    let mut parts = header.split(';');
    let (name, value) = parts.next()?.split_once('=')?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let mut cookie = Cookie {
        name: name.to_owned(),
        value: value.trim().to_owned(),
        domain: host.clone(),
        host_only: true,
        path: default_path(url.path()),
        expires: None,
        secure: false,
        http_only: false,
        created: now,
    };
    let mut max_age = None;
    let mut expires = None;
    for attribute in parts {
        let (key, value) = attribute.split_once('=').unwrap_or((attribute, ""));
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "domain" => {
                let domain = value.trim_start_matches('.').to_ascii_lowercase();
                if domain.is_empty() {
                    continue;
                }
                // A response may set a cookie for its own host or a parent
                // of it, never for a bare top-level domain.
                if !domain_matches(&host, &domain) || (!domain.contains('.') && domain != host) {
                    return None;
                }
                cookie.domain = domain;
                cookie.host_only = false;
            }
            "path" if value.starts_with('/') => cookie.path = value.to_owned(),
            "max-age" => {
                if let Ok(seconds) = value.parse::<i64>() {
                    max_age = Some(now.saturating_add(seconds.max(0).saturating_mul(1000)));
                }
            }
            "expires" => expires = parse_date(value),
            "secure" => cookie.secure = true,
            "httponly" => cookie.http_only = true,
            _ => {}
        }
    }
    // Max-Age wins over Expires.
    cookie.expires = max_age.or(expires);
    Some(cookie)
}

fn domain_matches(host: &str, domain: &str) -> bool {
    host == domain
        || (host.ends_with(domain)
            && host[..host.len() - domain.len()].ends_with('.')
            && host.parse::<std::net::IpAddr>().is_err())
}

fn path_matches(request: &str, cookie: &str) -> bool {
    request == cookie
        || (request.starts_with(cookie) && (cookie.ends_with('/') || request[cookie.len()..].starts_with('/')))
}

/// The directory of the request path: where a cookie with no Path applies.
fn default_path(path: &str) -> String {
    match path.rfind('/') {
        Some(0) | None => "/".to_owned(),
        Some(i) => path[..i].to_owned(),
    }
}

fn is_loopback(host: &str) -> bool {
    host == "localhost"
        || host.ends_with(".localhost")
        || host.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// An HTTP date in any of the forms servers send (RFC 6265 §5.1.1), as
/// milliseconds since the epoch.
pub fn parse_date(text: &str) -> Option<Millis> {
    let (mut time, mut day, mut month, mut year) = (None, None, None, None);
    let tokens = text.split(|c: char| !(c.is_ascii_alphanumeric() || c == ':')).filter(|t| !t.is_empty());
    for token in tokens {
        if time.is_none() && token.contains(':') {
            let mut hms = token.split(':').map(|p| p.parse::<i64>().ok());
            if let (Some(Some(h)), Some(Some(m)), Some(Some(s))) = (hms.next(), hms.next(), hms.next()) {
                time = Some((h, m, s));
                continue;
            }
        }
        let digits = token.chars().take_while(char::is_ascii_digit).count();
        if day.is_none() && (1..=2).contains(&digits) && digits == token.len() {
            day = token.parse::<i64>().ok();
            continue;
        }
        if month.is_none() && token.len() >= 3 {
            const MONTHS: [&str; 12] =
                ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
            let prefix = token[..3].to_ascii_lowercase();
            if let Some(i) = MONTHS.iter().position(|m| *m == prefix) {
                month = Some(i as i64 + 1);
                continue;
            }
        }
        if year.is_none() && (2..=4).contains(&digits) {
            year = token[..digits].parse::<i64>().ok();
        }
    }
    let (h, m, s) = time?;
    let (day, month, mut year) = (day?, month?, year?);
    year += match year {
        0..=69 => 2000,
        70..=99 => 1900,
        _ => 0,
    };
    if !(1..=31).contains(&day) || year < 1601 || h > 23 || m > 59 || s > 59 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    Some((((days * 24 + h) * 60 + m) * 60 + s) * 1000)
}

/// Days since 1970-01-01 (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Millis = 1_700_000_000_000;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    fn jar(sets: &[(&str, &str)]) -> Jar {
        let mut jar = Jar::default();
        for (from, header) in sets {
            jar.store(header, &url(from), NOW);
        }
        jar
    }

    #[test]
    fn reads_the_dates_servers_send() {
        let expected = Some(784_111_777_000);
        assert_eq!(parse_date("Sun, 06 Nov 1994 08:49:37 GMT"), expected);
        assert_eq!(parse_date("Sunday, 06-Nov-94 08:49:37 GMT"), expected);
        assert_eq!(parse_date("Sun Nov  6 08:49:37 1994"), expected);
        assert_eq!(parse_date("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
        assert_eq!(parse_date("not a date"), None);
    }

    #[test]
    fn a_cookie_goes_back_to_its_host_and_path() {
        let jar = jar(&[("https://api.example.com/v1/login", "session=abc; Path=/v1; HttpOnly")]);
        assert_eq!(jar.header_for(&url("https://api.example.com/v1/users"), NOW).as_deref(), Some("session=abc"));
        assert_eq!(jar.header_for(&url("https://api.example.com/v10"), NOW), None);
        assert_eq!(jar.header_for(&url("https://api.example.com/"), NOW), None);
        assert_eq!(jar.header_for(&url("https://www.example.com/v1"), NOW), None);
        assert!(jar.cookies[0].http_only && jar.cookies[0].host_only);
    }

    #[test]
    fn no_path_means_the_request_directory() {
        let jar = jar(&[("https://x.test/auth/login", "a=1")]);
        assert_eq!(jar.cookies[0].path, "/auth");
        let jar = Jar::default().tap_store("b=2", "https://x.test/login");
        assert_eq!(jar.cookies[0].path, "/");
    }

    #[test]
    fn a_domain_cookie_reaches_subdomains_but_not_other_sites() {
        let jar = jar(&[("https://login.example.com/", "sso=1; Domain=.example.com; Path=/")]);
        assert_eq!(jar.header_for(&url("https://api.example.com/x"), NOW).as_deref(), Some("sso=1"));
        assert_eq!(jar.header_for(&url("https://example.com/"), NOW).as_deref(), Some("sso=1"));
        assert_eq!(jar.header_for(&url("https://badexample.com/"), NOW), None);
        // Not for a sibling's or a top-level domain.
        assert!(parse("a=1; Domain=other.com", &url("https://example.com/"), NOW).is_none());
        assert!(parse("a=1; Domain=com", &url("https://example.com/"), NOW).is_none());
        assert!(parse("a=1; Domain=localhost", &url("http://localhost:8080/"), NOW).is_some());
    }

    #[test]
    fn secure_cookies_need_https_except_on_loopback() {
        let jar = jar(&[("https://x.test/", "s=1; Secure; Path=/"), ("http://localhost/", "l=1; Secure; Path=/")]);
        assert_eq!(jar.header_for(&url("http://x.test/"), NOW), None);
        assert_eq!(jar.header_for(&url("https://x.test/"), NOW).as_deref(), Some("s=1"));
        assert_eq!(jar.header_for(&url("http://localhost:3000/"), NOW).as_deref(), Some("l=1"));
    }

    #[test]
    fn a_new_value_replaces_the_old_and_an_expired_one_deletes_it() {
        let mut jar = jar(&[("https://x.test/", "a=1; Path=/"), ("https://x.test/", "b=2; Path=/")]);
        jar.store("a=3; Path=/", &url("https://x.test/"), NOW + 5);
        assert_eq!(jar.header_for(&url("https://x.test/"), NOW).as_deref(), Some("a=3; b=2"));
        jar.store("a=; Max-Age=0; Path=/", &url("https://x.test/"), NOW);
        jar.store("b=; Expires=Thu, 01 Jan 1970 00:00:00 GMT; Path=/", &url("https://x.test/"), NOW);
        assert!(jar.cookies.is_empty());
    }

    #[test]
    fn expiry_counts_from_max_age_first() {
        let jar = jar(&[("https://x.test/", "a=1; Max-Age=60; Expires=Thu, 01 Jan 1970 00:00:00 GMT; Path=/")]);
        assert_eq!(jar.cookies[0].expires, Some(NOW + 60_000));
        assert_eq!(jar.header_for(&url("https://x.test/"), NOW + 61_000), None);
        let mut jar = jar;
        assert!(jar.purge(NOW + 61_000));
        assert!(jar.cookies.is_empty());
    }

    #[test]
    fn longer_paths_go_first() {
        let jar = jar(&[("https://x.test/", "a=1; Path=/"), ("https://x.test/", "b=2; Path=/api")]);
        assert_eq!(jar.header_for(&url("https://x.test/api/x"), NOW).as_deref(), Some("b=2; a=1"));
    }

    #[test]
    fn rejects_what_is_not_a_cookie() {
        assert!(parse("novalue", &url("https://x.test/"), NOW).is_none());
        assert!(parse("=1", &url("https://x.test/"), NOW).is_none());
    }

    impl Jar {
        fn tap_store(mut self, header: &str, from: &str) -> Self {
            self.store(header, &url(from), NOW);
            self
        }
    }

    #[test]
    fn a_cookie_typed_in_is_checked_and_sent() {
        let draft = Draft {
            name: "session".into(),
            value: "abc".into(),
            domain: "https://API.example.com/login".into(),
            path: String::new(),
            subdomains: true,
            ..Draft::default()
        };
        let cookie = draft.build(5).unwrap();
        assert_eq!((cookie.domain.as_str(), cookie.path.as_str(), cookie.host_only), ("api.example.com", "/", false));
        let mut jar = Jar::default();
        jar.put(cookie, None);
        let url = Url::parse("https://v2.api.example.com/x").unwrap();
        assert_eq!(jar.header_for(&url, 10).as_deref(), Some("session=abc"));

        assert_eq!(Draft { name: "a b".into(), ..draft.clone() }.build(0), Err(DraftError::Name));
        assert_eq!(Draft { value: "x;y".into(), ..draft.clone() }.build(0), Err(DraftError::Value));
        assert_eq!(Draft { domain: " ".into(), ..draft.clone() }.build(0), Err(DraftError::Domain));
        assert_eq!(Draft { path: "x".into(), ..draft.clone() }.build(0), Err(DraftError::Path));
    }

    #[test]
    fn an_edit_takes_the_old_cookies_place() {
        let mut jar = Jar::default();
        let draft = Draft { name: "a".into(), value: "1".into(), domain: "x.io".into(), ..Draft::default() };
        jar.put(draft.build(1).unwrap(), None);
        let renamed = Draft { name: "b".into(), value: "2".into(), ..draft };
        jar.put(renamed.build(9).unwrap(), Some(("a", "x.io", "/")));
        assert_eq!(jar.cookies.len(), 1);
        assert_eq!((jar.cookies[0].name.as_str(), jar.cookies[0].created), ("b", 1));
    }
}
