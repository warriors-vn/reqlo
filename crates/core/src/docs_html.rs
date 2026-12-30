//! A collection as one self-contained HTML page of API docs: a contents
//! list, then each request with its URL, parameters, headers, body, example
//! responses, its own docs and a curl call. It needs no network, so it can
//! be mailed or put on any static host. Give it an already redacted export.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use crate::export::CollectionExport;
use crate::inherit::{Ancestors, apply_defaults};
use crate::model::{ApiKeyLocation, ApiRequest, Auth, AuthType, BodyType, FormDataKind, Kv, OAuth2GrantType, Protocol};
use crate::resolve::resolve_parts;
use crate::snippet::{self, Lang};
use crate::template::{VarMap, referenced_names};

/// The page, as HTML.
pub fn build(e: &CollectionExport) -> String {
    let c = &e.collection;
    let title = if c.name.trim().is_empty() { "API" } else { c.name.trim() };
    let tree = Tree::of(e);

    let mut toc = String::new();
    let mut body = String::new();
    tree.write(None, e, &mut toc, &mut body, 2);

    let mut intro = String::new();
    if !c.docs.trim().is_empty() {
        intro.push_str(&markdown(&c.docs));
    }
    let defaults = &c.defaults;
    let variables: Vec<&Kv> = defaults.variables.iter().filter(|v| v.enabled && !v.key.trim().is_empty()).collect();
    if !variables.is_empty() {
        intro.push_str("<h3>Variables</h3><p class=\"muted\">Written as <code>{{name}}</code> below.</p>");
        intro.push_str(&table(&variables, ("Name", "Value")));
    }
    if let Some(auth) = auth_text(&defaults.auth) {
        let _ = write!(intro, "<h3>Auth</h3><p>{auth}</p>");
    }

    let count = e.requests.len();
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="generator" content="Reqlo">
<title>{title_html}</title>
<style>{STYLE}</style>
</head>
<body>
<nav>
  <div class="brand">{title_html}</div>
  <input id="q" type="search" placeholder="Search {count} request{plural}" autocomplete="off">
  <ul class="toc">{toc}</ul>
</nav>
<main>
  <header><h1>{title_html}</h1>{intro}</header>
  {body}
  <p id="none" class="muted" hidden>Nothing matches.</p>
  <footer class="muted">Made with Reqlo. Secrets were left out; <code>{{{{variables}}}}</code> stay as written.</footer>
</main>
<script>{SCRIPT}</script>
</body>
</html>
"#,
        title_html = esc(title),
        plural = if count == 1 { "" } else { "s" },
    )
}

/// Folders and requests by container, each list in sidebar order.
struct Tree<'a> {
    folders: Vec<&'a crate::model::Folder>,
    requests: Vec<&'a ApiRequest>,
}

impl<'a> Tree<'a> {
    fn of(e: &'a CollectionExport) -> Self {
        let mut folders: Vec<_> = e.folders.iter().collect();
        folders.sort_by(|a, b| a.position.total_cmp(&b.position).then(a.created_at.cmp(&b.created_at)));
        let mut requests: Vec<_> = e.requests.iter().collect();
        requests.sort_by(|a, b| a.position.total_cmp(&b.position).then(a.created_at.cmp(&b.created_at)));
        Self { folders, requests }
    }

    fn write(&self, parent: Option<&str>, e: &CollectionExport, toc: &mut String, body: &mut String, level: usize) {
        for f in self.folders.iter().filter(|f| f.parent_folder_id.as_deref() == parent) {
            let name = if f.name.trim().is_empty() { "Untitled folder" } else { f.name.trim() };
            let h = level.min(4);
            let _ = write!(
                toc,
                "<li class=\"folder\"><a href=\"#f-{id}\">{name}</a><ul>",
                id = esc(&f.id),
                name = esc(name)
            );
            let _ = write!(body, "<section class=\"folder\" id=\"f-{}\"><h{h}>{}</h{h}>", esc(&f.id), esc(name));
            if !f.docs.trim().is_empty() {
                body.push_str(&markdown(&f.docs));
            }
            if let Some(auth) = auth_text(&f.defaults.auth) {
                let _ = write!(body, "<p class=\"muted\">Auth for everything here: {auth}</p>");
            }
            self.write(Some(&f.id), e, toc, body, level + 1);
            body.push_str("</section>");
            toc.push_str("</ul></li>");
        }
        for r in self.requests.iter().filter(|r| r.folder_id.as_deref() == parent) {
            let name = if r.name.trim().is_empty() { "Untitled request" } else { r.name.trim() };
            let (tag, class) = badge(r);
            let _ = write!(
                toc,
                "<li class=\"req\"><a href=\"#r-{id}\"><span class=\"m {class}\">{tag}</span>{name}</a></li>",
                id = esc(&r.id),
                name = esc(name)
            );
            body.push_str(&request(r, name, e, level.min(5)));
        }
    }
}

fn badge(r: &ApiRequest) -> (&'static str, String) {
    match r.protocol {
        Protocol::Websocket => ("WS", "ws".into()),
        Protocol::Grpc => ("gRPC", "grpc".into()),
        Protocol::Http => (r.method.as_str(), r.method.as_str().to_ascii_lowercase()),
    }
}

fn request(r: &ApiRequest, name: &str, e: &CollectionExport, h: usize) -> String {
    let ancestors = Ancestors::of(
        r.collection_id.as_deref(),
        r.folder_id.as_deref(),
        std::slice::from_ref(&e.collection),
        &e.folders,
    );
    // What is actually sent: defaults from the collection and folders in.
    let full = apply_defaults(r, &ancestors);
    let (tag, class) = badge(r);
    let mut out = String::new();
    let _ = write!(
        out,
        "<article class=\"req\" id=\"r-{id}\"><h{h}>{name}</h{h}>\
         <div class=\"url\"><span class=\"m {class}\">{tag}</span><code>{url}</code></div>",
        id = esc(&r.id),
        name = esc(name),
        url = esc(r.url.trim()),
    );
    if !r.docs.trim().is_empty() {
        out.push_str(&markdown(&r.docs));
    }
    let rows = |list: &'_ [Kv]| -> Vec<Kv> {
        list.iter().filter(|k| k.enabled && !k.key.trim().is_empty()).cloned().collect()
    };
    let query = rows(&full.query_params);
    if !query.is_empty() {
        out.push_str("<h6>Query parameters</h6>");
        out.push_str(&table(&query.iter().collect::<Vec<_>>(), ("Name", "Value")));
    }
    let headers = rows(&full.headers);
    if !headers.is_empty() {
        out.push_str("<h6>Headers</h6>");
        out.push_str(&table(&headers.iter().collect::<Vec<_>>(), ("Name", "Value")));
    }
    if let Some(auth) = auth_text(&full.auth) {
        let from = if r.auth.kind == AuthType::Inherit { " <span class=\"muted\">(inherited)</span>" } else { "" };
        let _ = write!(out, "<h6>Auth</h6><p>{auth}{from}</p>");
    }
    match r.protocol {
        Protocol::Http => {
            out.push_str(&body(&full));
            out.push_str(&examples(r));
            let curl = curl(&full);
            if !curl.is_empty() {
                let _ = write!(out, "<details><summary>curl</summary><pre><code>{}</code></pre></details>", esc(&curl));
            }
        }
        Protocol::Websocket => {
            let drafts: Vec<_> = r.websocket.message_drafts.iter().filter(|d| !d.body.trim().is_empty()).collect();
            if !drafts.is_empty() {
                out.push_str("<h6>Messages</h6>");
                for d in drafts {
                    let _ = write!(out, "<pre><code>{}</code></pre>", esc(&d.body));
                }
            }
        }
        Protocol::Grpc => {
            if !r.grpc.method.is_empty() {
                let _ = write!(out, "<h6>Method</h6><p><code>{}</code></p>", esc(&r.grpc.method));
            }
        }
    }
    out.push_str("</article>");
    out
}

fn body(r: &ApiRequest) -> String {
    if !r.method.allows_body() {
        return String::new();
    }
    let d = &r.body_drafts;
    let code = |kind: &str, text: &str| {
        if text.trim().is_empty() {
            String::new()
        } else {
            format!("<h6>Body <span class=\"muted\">{kind}</span></h6><pre><code>{}</code></pre>", esc(text))
        }
    };
    match r.body_type {
        BodyType::None => String::new(),
        BodyType::Json => code("JSON", &d.json),
        BodyType::Xml => code("XML", &d.xml),
        BodyType::Raw => code("text", &d.raw),
        BodyType::Graphql => {
            let mut out = code("GraphQL", &d.graphql.query);
            let vars = d.graphql.variables.trim();
            if !vars.trim_matches(|c: char| c == '{' || c == '}' || c.is_whitespace()).is_empty() {
                let _ = write!(out, "<h6>Variables</h6><pre><code>{}</code></pre>", esc(vars));
            }
            out
        }
        BodyType::UrlEncoded => {
            let rows: Vec<&Kv> = d.url_encoded.iter().filter(|k| k.enabled && !k.key.trim().is_empty()).collect();
            if rows.is_empty() {
                return String::new();
            }
            format!("<h6>Body <span class=\"muted\">form, URL-encoded</span></h6>{}", table(&rows, ("Field", "Value")))
        }
        BodyType::FormData => {
            let rows: Vec<_> = d.form_data.iter().filter(|f| f.enabled && !f.key.trim().is_empty()).collect();
            if rows.is_empty() {
                return String::new();
            }
            let mut out = String::from(
                "<h6>Body <span class=\"muted\">multipart form</span></h6><table><tr><th>Field</th><th>Value</th></tr>",
            );
            for f in rows {
                let value = match f.kind {
                    FormDataKind::File => "<span class=\"muted\">a file</span>".to_owned(),
                    FormDataKind::Text => format!("<code>{}</code>", esc(&f.value)),
                };
                let _ = write!(out, "<tr><td><code>{}</code></td><td>{value}</td></tr>", esc(&f.key));
            }
            out + "</table>"
        }
        BodyType::Binary => "<h6>Body</h6><p class=\"muted\">A file, sent as it is.</p>".into(),
    }
}

fn examples(r: &ApiRequest) -> String {
    let mock = &r.mock;
    let mut list: Vec<(String, u16, &str, &str)> =
        mock.examples.iter().map(|x| (x.name.clone(), x.status, x.content_type.as_str(), x.body.as_str())).collect();
    if list.is_empty() && (!mock.body.trim().is_empty() || mock.enabled) {
        list.push((String::new(), mock.status, mock.content_type.as_str(), mock.body.as_str()));
    }
    if list.is_empty() {
        return String::new();
    }
    let mut out = String::from("<h6>Example responses</h6>");
    for (name, status, content_type, body) in list {
        let class = match status {
            200..=299 => "ok",
            300..=399 => "redirect",
            _ => "err",
        };
        let label = if name.trim().is_empty() { String::new() } else { format!(" {}", esc(name.trim())) };
        let kind = if content_type.is_empty() {
            String::new()
        } else {
            format!(" <span class=\"muted\">{}</span>", esc(content_type))
        };
        let _ = write!(
            out,
            "<div class=\"example\"><div><span class=\"status {class}\">{status}</span>{label}{kind}</div>"
        );
        if !body.trim().is_empty() {
            let _ = write!(out, "<pre><code>{}</code></pre>", esc(&pretty(body)));
        }
        out.push_str("</div>");
    }
    out
}

/// JSON laid out on lines; anything else as written.
fn pretty(body: &str) -> String {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .filter(|v| v.is_object() || v.is_array())
        .and_then(|v| serde_json::to_string_pretty(&v).ok())
        .unwrap_or_else(|| body.to_owned())
}

/// A curl call with every `{{variable}}` left in place.
fn curl(r: &ApiRequest) -> String {
    if r.url.trim().is_empty() {
        return String::new();
    }
    let mut r = r.clone();
    // A token signed at send time can't be shown; say where it goes.
    if r.auth.kind == AuthType::Jwt {
        let j = r.auth.jwt.clone().unwrap_or_default();
        let header = if j.name.trim().is_empty() { "Authorization" } else { j.name.trim() };
        let value = format!("{} <signed JWT>", j.prefix.trim()).trim().to_owned();
        r.auth = Auth::of(AuthType::None);
        if j.add_to == ApiKeyLocation::Query {
            let name = if j.name.trim().is_empty() { "token" } else { j.name.trim() };
            r.query_params.push(Kv::new(name, "<signed JWT>"));
        } else {
            r.headers.push(Kv::new(header, &value));
        }
    }
    let text = serde_json::to_string(&r).unwrap_or_default();
    let vars: VarMap = referenced_names(&text)
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|n| (n.clone(), format!("{{{{{n}}}}}")))
        .collect();
    let mut parts = resolve_parts(&r, &Ancestors::default(), &vars, 0);
    // "{{baseUrl}}/users" got a scheme to send; the docs keep it as written.
    if !r.url.contains("://") {
        for scheme in ["https://", "http://"] {
            if let Some(rest) = parts.url.strip_prefix(scheme)
                && rest.starts_with("{{")
            {
                parts.url = rest.to_owned();
            }
        }
    }
    unescape_placeholders(&snippet::generate(Lang::Curl, &parts))
}

/// The query string came out percent-encoded, `{{user}}` as
/// `%7B%7Buser%7D%7D`; put the braces back so the call reads as written.
fn unescape_placeholders(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("%7B%7B") {
        let Some(len) = rest[start..].find("%7D%7D") else { break };
        let name = &rest[start + 6..start + len];
        out.push_str(&rest[..start]);
        if name.chars().all(|c| c.is_ascii_alphanumeric() || "%_-.".contains(c)) {
            let _ = write!(out, "{{{{{}}}}}", name.replace("%24", "$"));
        } else {
            out.push_str(&rest[start..start + len + 6]);
        }
        rest = &rest[start + len + 6..];
    }
    out.push_str(rest);
    out
}

/// What the auth is, without its secrets.
fn auth_text(a: &Auth) -> Option<String> {
    let code = |v: &str| format!("<code>{}</code>", esc(v));
    let opt = |v: &Option<String>| v.as_deref().unwrap_or("").trim().to_owned();
    Some(match a.kind {
        AuthType::Inherit | AuthType::None => return None,
        AuthType::Basic | AuthType::Digest => {
            let user = opt(&a.username);
            let who = if user.is_empty() { String::new() } else { format!(", user {}", code(&user)) };
            format!("{}{who}", a.kind.label())
        }
        AuthType::Bearer => {
            let token = opt(&a.token);
            if token.contains("{{") { format!("Bearer token {}", code(&token)) } else { "Bearer token".into() }
        }
        AuthType::ApiKey => {
            let place = if a.add_to == Some(ApiKeyLocation::Query) { "query parameter" } else { "header" };
            format!("API key in the {place} {}", code(&opt(&a.key)))
        }
        AuthType::Oauth2 => {
            let o = a.oauth2.clone().unwrap_or_default();
            let grant = match o.grant_type {
                OAuth2GrantType::ClientCredentials => "client credentials",
                OAuth2GrantType::AuthorizationCode => "authorization code with PKCE",
            };
            let url = if o.token_url.trim().is_empty() {
                String::new()
            } else {
                format!(", token URL {}", code(o.token_url.trim()))
            };
            format!("OAuth 2.0, {grant}{url}")
        }
        AuthType::AwsSigV4 => {
            let aws = a.aws.clone().unwrap_or_default();
            format!("AWS Signature V4, region {}, service {}", code(&aws.region), code(&aws.service))
        }
        AuthType::Jwt => {
            let j = a.jwt.clone().unwrap_or_default();
            let place = if j.add_to == ApiKeyLocation::Query {
                format!("the query parameter {}", code(if j.name.trim().is_empty() { "token" } else { j.name.trim() }))
            } else {
                format!("the {} header", code(if j.name.trim().is_empty() { "Authorization" } else { j.name.trim() }))
            };
            format!("A JWT signed with {} for each call, sent in {place}", j.algorithm.as_str())
        }
    })
}

fn table(rows: &[&Kv], (a, b): (&str, &str)) -> String {
    let mut out = format!("<table><tr><th>{a}</th><th>{b}</th></tr>");
    for k in rows {
        let value = if k.is_secret() && !k.value.contains("{{") {
            "<span class=\"muted\">secret</span>".to_owned()
        } else {
            format!("<code>{}</code>", esc(&k.value))
        };
        let _ = write!(out, "<tr><td><code>{}</code></td><td>{value}</td></tr>", esc(k.key.trim()));
    }
    out + "</table>"
}

/// Markdown as HTML; HTML written in it is shown as text, not run.
fn markdown(text: &str) -> String {
    let html = ::markdown::to_html_with_options(text, &::markdown::Options::gfm())
        .unwrap_or_else(|_| format!("<p>{}</p>", esc(text)));
    format!("<div class=\"doc\">{html}</div>")
}

pub(crate) fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

const STYLE: &str = r##"
:root{--bg:#fff;--fg:#1d1d1f;--muted:#6e6e73;--line:#e5e5ea;--soft:#f5f5f7;--code:#f2f2f5;--accent:#2563eb}
@media (prefers-color-scheme:dark){:root{--bg:#141416;--fg:#ececf1;--muted:#9a9aa3;--line:#2c2c31;--soft:#1c1c20;--code:#222228;--accent:#7aa2ff}}
*{box-sizing:border-box}
body{margin:0;display:flex;background:var(--bg);color:var(--fg);font:15px/1.55 system-ui,-apple-system,"Segoe UI",Roboto,sans-serif}
nav{position:sticky;top:0;height:100vh;width:290px;flex:none;overflow:auto;padding:20px 14px;border-right:1px solid var(--line);background:var(--soft)}
.brand{font-weight:650;font-size:16px;margin:0 6px 12px}
#q{width:100%;padding:7px 10px;border:1px solid var(--line);border-radius:8px;background:var(--bg);color:var(--fg);font:inherit;margin-bottom:12px}
.toc,.toc ul{list-style:none;margin:0;padding:0}
.toc ul{padding-left:12px}
.toc a{display:flex;gap:8px;align-items:baseline;padding:3px 6px;border-radius:6px;color:inherit;text-decoration:none;font-size:14px}
.toc a:hover{background:var(--line)}
.toc .folder>a{font-weight:600;margin-top:6px}
main{flex:1;min-width:0;max-width:980px;padding:32px 44px 80px}
h1{font-size:30px;margin:0 0 8px}
h2,h3,h4,h5{margin:32px 0 8px}
h6{font-size:13px;text-transform:uppercase;letter-spacing:.04em;color:var(--muted);margin:18px 0 6px}
section.folder{margin-top:8px}
article.req{border-top:1px solid var(--line);padding-top:8px;margin-top:28px}
.url{display:flex;gap:10px;align-items:center;background:var(--code);border-radius:8px;padding:8px 12px;overflow:auto}
.url code{background:none;padding:0;white-space:nowrap}
.m{font:600 11px/1 ui-monospace,SFMono-Regular,Menlo,monospace;padding:3px 6px;border-radius:5px;color:#fff;background:#6b7280;flex:none;min-width:44px;text-align:center}
.m.get{background:#16a34a}.m.post{background:#d97706}.m.put{background:#2563eb}.m.patch{background:#7c3aed}.m.delete{background:#dc2626}.m.ws{background:#0891b2}.m.grpc{background:#475569}
code,pre{font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:13px}
code{background:var(--code);padding:1px 5px;border-radius:4px}
pre{background:var(--code);padding:12px 14px;border-radius:8px;overflow:auto;margin:6px 0}
pre code{background:none;padding:0}
table{border-collapse:collapse;width:100%;margin:4px 0;font-size:14px}
th,td{text-align:left;padding:6px 10px;border-bottom:1px solid var(--line);vertical-align:top;word-break:break-word}
th{font-weight:600;color:var(--muted);font-size:13px}
.muted{color:var(--muted)}
.example{margin:8px 0}
.status{font:600 12px ui-monospace,monospace;padding:2px 6px;border-radius:5px;background:var(--line)}
.status.ok{background:#dcfce7;color:#166534}.status.redirect{background:#e0e7ff;color:#3730a3}.status.err{background:#fee2e2;color:#991b1b}
details{margin-top:12px}summary{cursor:pointer;color:var(--muted);font-size:14px}
.doc a,footer a{color:var(--accent)}
footer{margin-top:60px;font-size:13px}
[hidden]{display:none!important}
@media (max-width:760px){body{display:block}nav{position:static;width:auto;height:auto;border-right:0;border-bottom:1px solid var(--line)}main{padding:20px}}
"##;

const SCRIPT: &str = r##"
(function(){
  var q=document.getElementById('q'),none=document.getElementById('none');
  var reqs=[].slice.call(document.querySelectorAll('article.req'));
  q.addEventListener('input',function(){
    var t=q.value.trim().toLowerCase(),shown=0;
    reqs.forEach(function(a){
      var hit=!t||a.textContent.toLowerCase().indexOf(t)>=0;
      a.hidden=!hit;if(hit)shown++;
      var link=document.querySelector('.toc a[href="#'+a.id+'"]');
      if(link)link.parentNode.hidden=!hit;
    });
    [].slice.call(document.querySelectorAll('section.folder')).reverse().forEach(function(s){
      var any=s.querySelector('article.req:not([hidden])');
      s.hidden=!!t&&!any;
      var link=document.querySelector('.toc a[href="#'+s.id+'"]');
      if(link)link.parentNode.hidden=!!t&&!any;
    });
    none.hidden=shown>0;
  });
})();
"##;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Collection, Folder, HttpMethod, JwtAuth, MockConfig, MockExample, RequestDefaults};

    fn export() -> CollectionExport {
        let collection = Collection {
            id: "c".into(),
            name: "Shop <API>".into(),
            docs: "# Hello\n\nUse **care**. <script>alert(1)</script>".into(),
            defaults: RequestDefaults {
                variables: vec![Kv::new("baseUrl", "https://shop.example.com")],
                auth: Auth { token: Some("{{token}}".into()), ..Auth::of(AuthType::Bearer) },
                ..RequestDefaults::default()
            },
            ..Collection::default()
        };
        let folder = Folder { id: "f".into(), collection_id: "c".into(), name: "Orders".into(), ..Folder::default() };
        let list = ApiRequest {
            id: "r1".into(),
            collection_id: Some("c".into()),
            folder_id: Some("f".into()),
            name: "List orders".into(),
            url: "{{baseUrl}}/orders".into(),
            query_params: vec![Kv::new("page", "1")],
            mock: MockConfig {
                examples: vec![MockExample {
                    name: "Found".into(),
                    status: 200,
                    content_type: "application/json".into(),
                    body: r#"{"items":[]}"#.into(),
                    ..MockExample::default()
                }],
                ..MockConfig::default()
            },
            ..ApiRequest::default()
        };
        let mut create = ApiRequest {
            id: "r2".into(),
            collection_id: Some("c".into()),
            name: "Create order".into(),
            method: HttpMethod::Post,
            url: "{{baseUrl}}/orders".into(),
            body_type: BodyType::Json,
            auth: Auth { jwt: Some(JwtAuth::default()), ..Auth::of(AuthType::Jwt) },
            position: 1.0,
            ..ApiRequest::default()
        };
        create.body_drafts.json = r#"{"sku":"a&b"}"#.into();
        CollectionExport {
            schema: String::new(),
            version: 1,
            exported_at: 0,
            collection,
            folders: vec![folder],
            requests: vec![create, list],
        }
    }

    #[test]
    fn lists_every_request_with_its_details() {
        let html = build(&export());
        assert!(html.starts_with("<!DOCTYPE html>"));
        assert!(html.contains("<title>Shop &lt;API&gt;</title>"));
        // Markdown renders; HTML inside it doesn't run.
        assert!(html.contains("<h1>Hello</h1>") && html.contains("<strong>care</strong>"));
        assert!(!html.contains("<script>alert"));
        // Folder first, then the loose request; both in the contents.
        let (folder, list, create) =
            (html.find("id=\"f-f\"").unwrap(), html.find("id=\"r-r1\"").unwrap(), html.find("id=\"r-r2\"").unwrap());
        assert!(folder < list && list < create);
        assert!(html.contains("href=\"#r-r1\"") && html.contains("<span class=\"m get\">GET</span>"));
        assert!(html.contains("<code>{{baseUrl}}/orders</code>"));
        assert!(html.contains("<code>page</code>"));
        assert!(html.contains("Bearer token <code>{{token}}</code> <span class=\"muted\">(inherited)</span>"));
        assert!(html.contains("<span class=\"status ok\">200</span> Found"));
        assert!(html.contains("&quot;items&quot;: []"));
        assert!(html.contains("{&quot;sku&quot;:&quot;a&amp;b&quot;}"));
        assert!(html.contains("A JWT signed with HS256"));
    }

    #[test]
    fn curl_keeps_variables_as_written() {
        let e = export();
        let html = build(&e);
        assert!(html.contains("curl"), "{html}");
        let r = apply_defaults(
            &e.requests[1],
            &Ancestors::of(Some("c"), Some("f"), std::slice::from_ref(&e.collection), &e.folders),
        );
        let call = curl(&r);
        assert!(call.contains("'{{baseUrl}}/orders?page=1'"), "{call}");
        assert!(call.contains("Authorization: Bearer {{token}}"), "{call}");
        let mut odd = e.requests[1].clone();
        odd.url = "http://h/x?u={{user}}&g={{$guid}}".into();
        let call = curl(&odd);
        assert!(call.contains("'http://h/x?u={{user}}&g={{$guid}}&page=1'"), "{call}");
        let jwt = curl(&e.requests[0]);
        assert!(jwt.contains("Authorization: Bearer <signed JWT>"), "{jwt}");
    }
}
