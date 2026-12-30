//! Turning a pasted cURL command into a request.
//!
//! Handles the flags people actually paste: `-X`, `-H`, the `-d` family,
//! `--data-urlencode`, `-F`, `-u`, `-b`, `-A`, `-e`, `-G`, `-I` and `--url`,
//! plus the bash quoting browsers use for "Copy as cURL" (`'…'`, `"…"`,
//! `$'…'`, backslash line continuations).

use crate::model::{
    ApiRequest, Auth, AuthType, AwsSigV4, BinaryBody, BodyDrafts, BodyType, FormDataKind, FormDataRow, GraphqlBody,
    HttpMethod, Kv, StoredFile,
};

/// Whether the text is meant as a cURL command, as opposed to a URL.
pub fn looks_like_curl(text: &str) -> bool {
    let t = text.trim_start();
    t.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("curl")) && t[4..].starts_with(char::is_whitespace)
}

/// Flags that take no value, so the token after them is still read: the URL
/// in `curl -L https://…` must not be swallowed as `-L`'s argument.
const SWITCHES: &[&str] = &[
    "--compressed",
    "--location",
    "--insecure",
    "--silent",
    "--show-error",
    "--verbose",
    "--include",
    "--fail",
    "--fail-with-body",
    "--globoff",
    "--http1.0",
    "--http1.1",
    "--http2",
    "--http2-prior-knowledge",
    "--http3",
    "--no-buffer",
    "--progress-bar",
    "--remote-name",
    "--remote-header-name",
    "--location-trusted",
    "--no-keepalive",
    "--tlsv1.2",
    "--tlsv1.3",
    "--ipv4",
    "--ipv6",
    "--raw",
    "--path-as-is",
    "--digest",
    "--basic",
];

/// Short switches that can be bundled, as in `-sSL`.
const SHORT_SWITCHES: &str = "sSLkvifgNOJ#0124";

/// Parses a cURL command. The request's `url` is empty when none was found;
/// the caller decides whether that's worth importing.
pub fn parse(input: &str) -> ApiRequest {
    let tokens = tokenize(&input.replace("\\\r\n", " ").replace("\\\n", " "));

    let mut method = HttpMethod::Get;
    let mut explicit_method = false;
    let mut url = String::new();
    let mut headers: Vec<Kv> = Vec::new();
    let mut data: Vec<String> = Vec::new();
    let mut form: Vec<FormDataRow> = Vec::new();
    let mut auth = Auth::of(AuthType::None);
    let mut url_encode = false;
    // `--data-binary @file`: the body is that file.
    let mut data_file: Option<String> = None;
    let mut get = false;
    let mut insecure = false;
    let mut http_version = crate::model::HttpVersion::Auto;
    let mut digest = false;
    let mut aws: Option<AwsSigV4> = None;

    let mut it = tokens.into_iter().peekable();
    if it.peek().is_some_and(|t| t.eq_ignore_ascii_case("curl")) {
        it.next();
    }
    while let Some(t) = it.next() {
        let mut value = || it.next().unwrap_or_default();
        match t.as_str() {
            "-X" | "--request" => {
                if let Some(m) = HttpMethod::parse(&value()) {
                    method = m;
                    explicit_method = true;
                }
            }
            "-I" | "--head" => {
                method = HttpMethod::Head;
                explicit_method = true;
            }
            "-H" | "--header" => {
                let h = value();
                if let Some((k, v)) = h.split_once(':')
                    && !k.trim().is_empty()
                {
                    push_header(&mut headers, k.trim(), v.trim());
                }
            }
            "-d" | "--data" | "--data-binary" | "--data-ascii" => {
                let v = value();
                match v.strip_prefix('@') {
                    Some(path) if path != "-" => data_file = Some(path.to_string()),
                    _ => data.push(v),
                }
            }
            "--data-raw" => data.push(value()),
            "--json" => {
                data.push(value());
                push_header(&mut headers, "Content-Type", "application/json");
            }
            "--data-urlencode" => {
                data.push(value());
                url_encode = true;
            }
            "-F" | "--form" | "--form-string" => {
                let field = value();
                let (key, v) = field.split_once('=').unwrap_or((&field, ""));
                let row = match v.strip_prefix('@').filter(|_| t != "--form-string") {
                    // `@path;type=image/png;filename=me.png`
                    Some(spec) => {
                        let mut parts = spec.split(';');
                        let mut file = placeholder(parts.next().unwrap_or_default());
                        let mut content_type = None;
                        for part in parts {
                            match part.split_once('=') {
                                Some(("type", ty)) => content_type = Some(ty.to_string()),
                                Some(("filename", name)) => file.name = name.to_string(),
                                _ => {}
                            }
                        }
                        FormDataRow {
                            kind: FormDataKind::File,
                            files: vec![file],
                            content_type,
                            ..FormDataRow::default()
                        }
                    }
                    None => FormDataRow { value: v.to_string(), ..FormDataRow::default() },
                };
                form.push(FormDataRow { key: key.to_string(), ..row });
            }
            "-u" | "--user" => {
                let cred = value();
                let (user, pass) = cred.split_once(':').unwrap_or((&cred, ""));
                auth = Auth {
                    username: Some(user.to_string()),
                    password: Some(pass.to_string()),
                    ..Auth::of(AuthType::Basic)
                };
            }
            // A value without "=" is a cookie-jar file, not a cookie.
            "-b" | "--cookie" => {
                let cookie = value();
                if cookie.contains('=') {
                    push_header(&mut headers, "Cookie", &cookie);
                }
            }
            "-A" | "--user-agent" => push_header(&mut headers, "User-Agent", &value()),
            "-e" | "--referer" => push_header(&mut headers, "Referer", &value()),
            "-G" | "--get" => get = true,
            "--digest" => digest = true,
            // "aws:amz:REGION:SERVICE", the keys in --user.
            "--aws-sigv4" => {
                let spec = value();
                let mut parts = spec.split(':').skip(2);
                aws = Some(AwsSigV4 {
                    region: parts.next().unwrap_or_default().to_owned(),
                    service: parts.next().unwrap_or_default().to_owned(),
                    ..AwsSigV4::default()
                });
            }
            "--basic" => digest = false,
            "--url" => url = value(),
            flag if flag.starts_with('-') && flag.len() > 1 => {
                let bundle = !flag.starts_with("--") && flag[1..].chars().all(|c| SHORT_SWITCHES.contains(c));
                let switch = SWITCHES.contains(&flag) || bundle;
                if flag == "--insecure" || (bundle && flag.contains('k')) {
                    insecure = true;
                }
                match flag {
                    "--http1.0" | "--http1.1" => http_version = crate::model::HttpVersion::Http1,
                    "--http2" | "--http2-prior-knowledge" => http_version = crate::model::HttpVersion::Http2,
                    _ => {}
                }
                // Any other flag is assumed to take a value, unless the next
                // token is plainly another flag.
                if !switch && it.peek().is_some_and(|n| !n.starts_with('-')) {
                    it.next();
                }
            }
            positional if url.is_empty() => {
                if has_scheme(positional) {
                    url = positional.to_string();
                } else if is_bare_host(positional) {
                    // curl defaults a schemeless URL to http; https is the
                    // safer guess today.
                    url = format!("https://{positional}");
                }
            }
            _ => {}
        }
    }

    let mut body_type = BodyType::None;
    let mut body = String::new();
    let mut url_encoded = Vec::new();
    let mut binary = BinaryBody::default();
    let joined = data.join("&");

    if !form.is_empty() {
        body_type = BodyType::FormData;
        if !explicit_method {
            method = HttpMethod::Post;
        }
        // The multipart boundary is made at send time; one copied from the
        // command would be stale and break the upload.
        headers.retain(|h| !h.key.eq_ignore_ascii_case("content-type"));
    } else if let Some(path) = data_file.filter(|_| joined.is_empty()) {
        body_type = BodyType::Binary;
        binary.file = Some(placeholder(&path));
        if !explicit_method {
            method = HttpMethod::Post;
        }
    } else if get && !joined.is_empty() {
        url = append_query(&url, &joined);
    } else if !joined.is_empty() {
        body = joined;
        if !explicit_method {
            method = HttpMethod::Post;
        }
        if url_encode {
            body_type = BodyType::UrlEncoded;
            url_encoded = url_encoded_rows(&body);
        } else {
            body_type = if looks_like_json(&body) { BodyType::Json } else { BodyType::Raw };
        }
    }

    // An explicit Content-Type beats guessing from the body: `{ me }` is a
    // GraphQL query, not JSON.
    if matches!(body_type, BodyType::Raw | BodyType::Json) {
        let content_type = headers
            .iter()
            .find(|h| h.key.eq_ignore_ascii_case("content-type"))
            .map(|h| h.value.to_ascii_lowercase())
            .unwrap_or_default();
        if content_type.contains("xml") {
            body_type = BodyType::Xml;
        } else if content_type.contains("x-www-form-urlencoded") {
            body_type = BodyType::UrlEncoded;
            url_encoded = url_encoded_rows(&body);
        } else if content_type.contains("graphql") {
            body_type = BodyType::Graphql;
        }
    }

    let text_for = |t: BodyType| if body_type == t { body.clone() } else { String::new() };
    let body_drafts = BodyDrafts {
        json: text_for(BodyType::Json),
        raw: text_for(BodyType::Raw),
        xml: text_for(BodyType::Xml),
        form_data: form,
        url_encoded,
        binary,
        graphql: GraphqlBody {
            query: text_for(BodyType::Graphql),
            variables: "{\n  \n}".into(),
            operation_name: String::new(),
        },
    };

    if digest && auth.kind == AuthType::Basic {
        auth.kind = AuthType::Digest;
    }
    if let Some(mut aws) = aws {
        aws.access_key = auth.username.take().unwrap_or_default();
        aws.secret_key = auth.password.take().unwrap_or_default();
        if let Some(i) = headers.iter().position(|h| h.key.eq_ignore_ascii_case("x-amz-security-token")) {
            aws.session_token = Some(headers.remove(i).value);
        }
        auth = Auth { aws: Some(aws), ..Auth::of(AuthType::AwsSigV4) };
    }
    ApiRequest {
        name: if url.is_empty() { "Imported cURL".into() } else { path_of(&url) },
        method,
        url,
        headers,
        body,
        body_type,
        body_drafts,
        auth,
        verify_tls: insecure.then_some(false),
        http_version,
        ..ApiRequest::default()
    }
}

/// A file the command names but the app can't read yet: it shows as "not
/// attached" until the user picks it.
fn placeholder(path: &str) -> StoredFile {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_string();
    StoredFile {
        id: crate::model::new_id(),
        mime_type: crate::file::mime_for(&name).to_string(),
        name,
        ..StoredFile::default()
    }
}

/// Repeated cookies end up in one Cookie header, the way curl sends them.
fn push_header(headers: &mut Vec<Kv>, key: &str, value: &str) {
    if key.eq_ignore_ascii_case("cookie")
        && let Some(existing) = headers.iter_mut().find(|h| h.key.eq_ignore_ascii_case("cookie"))
    {
        existing.value = format!("{}; {value}", existing.value);
        return;
    }
    headers.push(Kv::new(key, value));
}

fn looks_like_json(s: &str) -> bool {
    let t = s.trim();
    (t.starts_with('{') && t.ends_with('}')) || (t.starts_with('[') && t.ends_with(']'))
}

fn has_scheme(s: &str) -> bool {
    let lower = s.get(..8).unwrap_or(s).to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// A host with an optional port and path: `api.example.com/login`,
/// `localhost:3000`. It needs a dotted name ending in letters, or
/// `localhost`, so a stray word isn't mistaken for a URL.
fn is_bare_host(s: &str) -> bool {
    if s.chars().any(char::is_whitespace) {
        return false;
    }
    let host_port = s.split('/').next().unwrap_or_default();
    let (host, port) = match host_port.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (host_port, None),
    };
    if port.is_some_and(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_digit())) {
        return false;
    }
    if host == "localhost" {
        return true;
    }
    let labels: Vec<&str> = host.split('.').collect();
    labels.len() >= 2
        && labels.iter().all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                && !l.starts_with('-')
                && !l.ends_with('-')
        })
        && labels.last().is_some_and(|tld| tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic()))
}

fn append_query(url: &str, data: &str) -> String {
    if url.is_empty() {
        return url.to_string();
    }
    let (base, fragment) = match url.split_once('#') {
        Some((b, f)) => (b, format!("#{f}")),
        None => (url, String::new()),
    };
    let sep = if base.contains('?') { '&' } else { '?' };
    format!("{base}{sep}{data}{fragment}")
}

fn url_encoded_rows(data: &str) -> Vec<Kv> {
    form_urlencoded::parse(data.as_bytes()).map(|(k, v)| Kv::new(k, v)).collect()
}

/// The URL's path, which names the request: `/v1/users`.
fn path_of(url: &str) -> String {
    let Some((_, rest)) = url.split_once("://") else { return url.to_string() };
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    match rest.find('/') {
        Some(i) => rest[i..].to_string(),
        None => "/".into(),
    }
}

/// Splits a command line the way bash would for the quoting cURL commands
/// use: single quotes are literal, double quotes allow `\"`-style escapes,
/// `$'…'` takes C escapes, and a bare backslash escapes the next character.
fn tokenize(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut started = false;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                started = true;
                for c in chars.by_ref() {
                    if c == '\'' {
                        break;
                    }
                    cur.push(c);
                }
            }
            '"' => {
                started = true;
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' if matches!(chars.peek(), Some('"' | '\\' | '$' | '`')) => {
                            cur.extend(chars.next());
                        }
                        c => cur.push(c),
                    }
                }
            }
            '$' if chars.peek() == Some(&'\'') => {
                chars.next();
                started = true;
                while let Some(c) = chars.next() {
                    match c {
                        '\'' => break,
                        '\\' => match chars.next() {
                            Some('n') => cur.push('\n'),
                            Some('t') => cur.push('\t'),
                            Some('r') => cur.push('\r'),
                            Some('u') => {
                                let hex: String = chars.by_ref().take(4).collect();
                                cur.extend(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32));
                            }
                            Some(other) => cur.push(other),
                            None => {}
                        },
                        c => cur.push(c),
                    }
                }
            }
            '\\' => {
                started = true;
                cur.extend(chars.next());
            }
            c if c.is_whitespace() => {
                if started {
                    out.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            c => {
                started = true;
                cur.push(c);
            }
        }
    }
    if started {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(r: &ApiRequest) -> Vec<(&str, &str)> {
        r.headers.iter().map(|h| (h.key.as_str(), h.value.as_str())).collect()
    }

    #[test]
    fn aws_sigv4_takes_the_keys_from_the_user_option() {
        let r = parse(
            "curl --aws-sigv4 'aws:amz:eu-west-1:s3' --user 'AK:SK' -H 'x-amz-security-token: tok' https://b.s3.amazonaws.com/k",
        );
        assert_eq!(r.auth.kind, AuthType::AwsSigV4);
        let aws = r.auth.aws.unwrap();
        assert_eq!(
            (aws.access_key.as_str(), aws.secret_key.as_str(), aws.region.as_str(), aws.service.as_str()),
            ("AK", "SK", "eu-west-1", "s3")
        );
        assert_eq!(aws.session_token.as_deref(), Some("tok"));
        assert!(r.headers.is_empty() && r.auth.username.is_none());
        assert_eq!(r.url, "https://b.s3.amazonaws.com/k");
    }

    #[test]
    fn digest_takes_the_user_option_as_a_digest_login() {
        let r = parse("curl --digest -u 'alice:se:cret' https://x.io/a");
        assert_eq!(
            (r.auth.kind, r.auth.username.as_deref(), r.auth.password.as_deref()),
            (AuthType::Digest, Some("alice"), Some("se:cret"))
        );
        assert_eq!(r.url, "https://x.io/a");
        assert_eq!(parse("curl -u a:b https://x.io --digest").auth.kind, AuthType::Digest);
        assert_eq!(parse("curl --digest -u a:b --basic https://x.io").auth.kind, AuthType::Basic);
    }

    #[test]
    fn insecure_turns_the_certificate_check_off() {
        assert_eq!(parse("curl https://x.io").verify_tls, None);
        assert_eq!(parse("curl -k https://x.io").verify_tls, Some(false));
        assert_eq!(parse("curl -sSk https://x.io").verify_tls, Some(false));
        assert_eq!(parse("curl --insecure https://x.io").verify_tls, Some(false));
        assert_eq!(parse("curl --http1.1 https://x.io").http_version, crate::model::HttpVersion::Http1);
        assert_eq!(parse("curl --http2 https://x.io").http_version, crate::model::HttpVersion::Http2);
        let r = parse("curl -sk https://x.io/a");
        assert_eq!(r.url, "https://x.io/a");
    }

    #[test]
    fn method_and_url() {
        let r = parse("curl https://api.example.com/users");
        assert_eq!(
            (r.method, r.url.as_str(), r.name.as_str()),
            (HttpMethod::Get, "https://api.example.com/users", "/users")
        );
        assert_eq!(parse("curl -X put https://x.io").method, HttpMethod::Put);
        assert_eq!(parse("curl -d a=1 https://x.io").method, HttpMethod::Post);
        assert_eq!(parse("curl -X PATCH -d a=1 https://x.io").method, HttpMethod::Patch);
        assert_eq!(parse("curl -I https://x.io").method, HttpMethod::Head);
        assert_eq!(parse("curl https://x.io").name, "/");
    }

    #[test]
    fn no_url() {
        let r = parse("curl -X GET");
        assert_eq!((r.url.as_str(), r.name.as_str()), ("", "Imported cURL"));
    }

    #[test]
    fn headers_and_quotes() {
        let r = parse(r#"curl -H 'X-Test: 1' -H "X-Other: 2" -H 'bad' 'https://api.example.com/x?y=1 2'"#);
        assert_eq!(headers(&r), [("X-Test", "1"), ("X-Other", "2")]);
        assert_eq!(r.url, "https://api.example.com/x?y=1 2");
    }

    #[test]
    fn line_continuations() {
        let r = parse("curl -X POST \\\n  -H \"Content-Type: application/json\" \\\r\n  https://api.example.com/x");
        assert_eq!(r.method, HttpMethod::Post);
        assert_eq!(headers(&r), [("Content-Type", "application/json")]);
        assert_eq!(r.url, "https://api.example.com/x");
    }

    #[test]
    fn switches_do_not_swallow_the_url() {
        for cmd in [
            "curl -L https://x.io/a",
            "curl --compressed https://x.io/a",
            "curl -sSL https://x.io/a",
            "curl --max-time 30 https://x.io/a",
        ] {
            assert_eq!(parse(cmd).url, "https://x.io/a", "{cmd}");
        }
        assert_eq!(parse("curl -b cookies.txt https://x.io/a").url, "https://x.io/a");
    }

    #[test]
    fn schemeless_hosts() {
        assert_eq!(parse("curl api.example.com/login").url, "https://api.example.com/login");
        assert_eq!(parse("curl localhost:3000/health").url, "https://localhost:3000/health");
        assert_eq!(parse("curl hello").url, "");
        assert_eq!(parse("curl 1.2.3.4").url, "");
    }

    #[test]
    fn body_types() {
        let json = parse(r#"curl https://x.io -d '{"a":1}'"#);
        assert_eq!((json.body_type, json.body_drafts.json.as_str()), (BodyType::Json, r#"{"a":1}"#));
        assert_eq!(parse("curl https://x.io -d hello").body_type, BodyType::Raw);
        let xml = parse("curl https://x.io -H 'Content-Type: text/xml' -d '<a/>'");
        assert_eq!((xml.body_type, xml.body_drafts.xml.as_str()), (BodyType::Xml, "<a/>"));
        let gql = parse("curl https://x.io -H 'content-type: application/graphql' -d '{ me }'");
        assert_eq!((gql.body_type, gql.body_drafts.graphql.query.as_str()), (BodyType::Graphql, "{ me }"));
        let form = parse("curl https://x.io -H 'Content-Type: application/x-www-form-urlencoded' -d 'a=1&b=two+words'");
        assert_eq!(form.body_type, BodyType::UrlEncoded);
        let rows: Vec<_> = form.body_drafts.url_encoded.iter().map(|k| (k.key.as_str(), k.value.as_str())).collect();
        assert_eq!(rows, [("a", "1"), ("b", "two words")]);
        let enc = parse("curl https://x.io --data-urlencode 'q=a%20b' --data-urlencode n=2");
        assert_eq!((enc.body_type, enc.body_drafts.url_encoded.len()), (BodyType::UrlEncoded, 2));
        assert_eq!(enc.body_drafts.url_encoded[0].value, "a b");
        let j = parse(r#"curl https://x.io --json '{"a":1}'"#);
        assert_eq!((j.body_type, headers(&j)), (BodyType::Json, vec![("Content-Type", "application/json")]));
    }

    #[test]
    fn multipart_form() {
        let r =
            parse("curl https://x.io -H 'Content-Type: multipart/form-data; boundary=x' -F name=Ann -F avatar=@me.png");
        assert_eq!((r.method, r.body_type), (HttpMethod::Post, BodyType::FormData));
        assert!(r.headers.is_empty());
        let rows: Vec<_> = r.body_drafts.form_data.iter().map(|f| (f.key.as_str(), f.kind, f.value.as_str())).collect();
        assert_eq!(rows, [("name", FormDataKind::Text, "Ann"), ("avatar", FormDataKind::File, "")]);
        let file = &r.body_drafts.form_data[1].files[0];
        assert_eq!((file.name.as_str(), file.mime_type.as_str(), file.path.as_deref()), ("me.png", "image/png", None));
        let typed = parse("curl https://x.io -F 'doc=@/tmp/a.bin;type=text/csv;filename=report.csv'");
        let row = &typed.body_drafts.form_data[0];
        assert_eq!((row.content_type.as_deref(), row.files[0].name.as_str()), (Some("text/csv"), "report.csv"));
    }

    #[test]
    fn auth_cookies_agent_referer() {
        let r = parse("curl -u alice:se:cret https://x.io");
        assert_eq!(
            (r.auth.kind, r.auth.username.as_deref(), r.auth.password.as_deref()),
            (AuthType::Basic, Some("alice"), Some("se:cret"))
        );
        assert_eq!(parse("curl https://x.io").auth.kind, AuthType::None);
        let c = parse("curl -H 'cookie: a=1' -b b=2 --cookie 'c=3' -A bot/1 -e https://ref.io https://x.io");
        assert_eq!(headers(&c), [("cookie", "a=1; b=2; c=3"), ("User-Agent", "bot/1"), ("Referer", "https://ref.io")]);
    }

    #[test]
    fn data_from_a_file_is_a_binary_body() {
        let r = parse("curl --data-binary @./dump/payload.bin https://x.io");
        assert_eq!((r.method, r.body_type), (HttpMethod::Post, BodyType::Binary));
        assert_eq!(r.body_drafts.binary.file.as_ref().map(|f| f.name.as_str()), Some("payload.bin"));
        assert_eq!(parse("curl --data-raw @literal https://x.io").body, "@literal");
    }

    #[test]
    fn get_moves_data_to_the_query() {
        let r = parse("curl -G https://x.io/s?x=0 -d q=rust -d page=2");
        assert_eq!((r.method, r.url.as_str()), (HttpMethod::Get, "https://x.io/s?x=0&q=rust&page=2"));
        assert_eq!(r.body_type, BodyType::None);
        assert_eq!(parse("curl --url https://x.io/u").url, "https://x.io/u");
    }

    #[test]
    fn browser_copy_as_curl() {
        let r = parse(
            "curl 'https://x.io/api' \\\n  -H 'accept: */*' \\\n  --data-raw $'{\"note\":\"it\\'s\\nfine \\u00e9\"}'",
        );
        assert_eq!(r.body_drafts.json, "{\"note\":\"it's\nfine é\"}");
        let r = parse(r#"curl "https://x.io" -d "{\"a\":\"\$b\"}""#);
        assert_eq!(r.body, r#"{"a":"$b"}"#);
    }

    #[test]
    fn detects_curl() {
        assert!(looks_like_curl("  curl https://x.io"));
        assert!(looks_like_curl("CURL\thttps://x.io"));
        assert!(!looks_like_curl("curly"));
        assert!(!looks_like_curl("https://x.io/curl"));
    }
}
