//! Code that sends a request the way Reqlo would: a cURL command, a
//! JavaScript `fetch` call or a Python `requests` call, with variables
//! filled in and auth applied.

use crate::model::{BodyType, FormDataKind, HttpMethod, StoredFile};
use crate::resolve::{Parts, graphql_payload};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lang {
    #[default]
    Curl,
    Fetch,
    Python,
}

impl Lang {
    pub const ALL: [Lang; 3] = [Self::Curl, Self::Fetch, Self::Python];

    pub fn label(self) -> &'static str {
        match self {
            Self::Curl => "cURL",
            Self::Fetch => "JavaScript (fetch)",
            Self::Python => "Python (requests)",
        }
    }

    /// The syntax-highlighting language of the code.
    pub fn highlight(self) -> &'static str {
        match self {
            Self::Curl => "bash",
            Self::Fetch => "javascript",
            Self::Python => "python",
        }
    }
}

/// What goes in the request body, in a form each language writes its own way.
#[derive(Debug, Clone, PartialEq)]
enum Body {
    None,
    Text(String),
    /// Read from disk when the code runs.
    File(Source),
    Multipart(Vec<(String, Part)>),
}

#[derive(Debug, Clone, PartialEq)]
enum Part {
    Text(String),
    File { source: Source, content_type: Option<String> },
}

/// A file the code reads: its path when Reqlo knows it, otherwise its name.
#[derive(Debug, Clone, PartialEq)]
struct Source {
    path: String,
    name: String,
}

impl Source {
    fn of(file: &StoredFile) -> Self {
        Self { path: file.path.clone().unwrap_or_else(|| file.name.clone()), name: file.name.clone() }
    }
}

struct Request {
    method: HttpMethod,
    url: String,
    headers: Vec<(String, String)>,
    body: Body,
    follow_redirects: bool,
    timeout_ms: u64,
}

fn request(parts: &Parts) -> Request {
    let drafts = &parts.drafts;
    let mut headers = parts.headers.clone();
    let has_type = headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
    let mut add_type = |content_type: &str| {
        if !has_type && !content_type.is_empty() {
            headers.push(("Content-Type".into(), content_type.to_owned()));
        }
    };
    let auto = parts.body_type.auto_content_type().unwrap_or_default();
    let body = match parts.body_type {
        BodyType::None => Body::None,
        BodyType::Json => {
            add_type(auto);
            Body::Text(drafts.json.clone())
        }
        BodyType::Raw => {
            add_type(auto);
            Body::Text(drafts.raw.clone())
        }
        BodyType::Xml => {
            add_type(auto);
            Body::Text(drafts.xml.clone())
        }
        BodyType::Graphql => {
            add_type(auto);
            Body::Text(graphql_payload(drafts))
        }
        BodyType::UrlEncoded => {
            add_type(auto);
            let rows = drafts.url_encoded.iter().filter(|r| r.enabled && !r.key.trim().is_empty());
            Body::Text(
                form_urlencoded::Serializer::new(String::new())
                    .extend_pairs(rows.map(|r| (r.key.as_str(), r.value.as_str())))
                    .finish(),
            )
        }
        BodyType::Binary => match &drafts.binary.file {
            Some(file) => {
                add_type(if file.mime_type.is_empty() { "application/octet-stream" } else { &file.mime_type });
                Body::File(Source::of(file))
            }
            None => Body::None,
        },
        BodyType::FormData => {
            // Each tool writes its own boundary, so a Content-Type here would
            // break the body.
            headers.retain(|(k, _)| !k.eq_ignore_ascii_case("content-type"));
            let mut out = Vec::new();
            for row in drafts.form_data.iter().filter(|r| r.enabled && !r.key.trim().is_empty()) {
                match row.kind {
                    FormDataKind::Text => out.push((row.key.clone(), Part::Text(row.value.clone()))),
                    FormDataKind::File => out.extend(row.files.iter().map(|file| {
                        let content_type = row
                            .content_type
                            .clone()
                            .filter(|t| !t.is_empty())
                            .or_else(|| (!file.mime_type.is_empty()).then(|| file.mime_type.clone()));
                        (row.key.clone(), Part::File { source: Source::of(file), content_type })
                    })),
                }
            }
            Body::Multipart(out)
        }
    };
    Request {
        method: parts.method,
        // Encoded as the HTTP client would, so a space doesn't stop curl.
        url: url::Url::parse(&parts.url).map(String::from).unwrap_or_else(|_| parts.url.clone()),
        headers,
        body,
        follow_redirects: parts.follow_redirects,
        timeout_ms: parts.timeout_ms,
    }
}

pub fn generate(lang: Lang, parts: &Parts) -> String {
    let request = request(parts);
    match lang {
        Lang::Curl => curl(&request),
        Lang::Fetch => fetch(&request),
        Lang::Python => python(&request),
    }
}

/// A single-quoted shell word.
fn sh(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// A double-quoted string literal that JavaScript and Python both read.
fn lit(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

fn curl(r: &Request) -> String {
    let mut args = Vec::new();
    if r.method != HttpMethod::Get {
        args.push(if r.method == HttpMethod::Head { "--head".to_owned() } else { format!("-X {}", r.method.as_str()) });
    }
    if r.follow_redirects {
        args.push("-L".into());
    }
    if r.timeout_ms > 0 {
        args.push(format!("--max-time {}", seconds(r.timeout_ms)));
    }
    for (k, v) in &r.headers {
        args.push(format!("-H {}", sh(&format!("{k}: {v}"))));
    }
    match &r.body {
        Body::None => {}
        Body::Text(text) => args.push(format!("--data-raw {}", sh(text))),
        Body::File(source) => args.push(format!("--data-binary {}", sh(&format!("@{}", source.path)))),
        Body::Multipart(fields) => {
            for (name, part) in fields {
                args.push(match part {
                    // --form-string: a value starting with @ or < stays text.
                    Part::Text(value) => format!("--form-string {}", sh(&format!("{name}={value}"))),
                    Part::File { source, content_type } => {
                        let mut spec = format!("{name}=@{}", source.path);
                        if let Some(t) = content_type {
                            spec.push_str(&format!(";type={t}"));
                        }
                        format!("-F {}", sh(&spec))
                    }
                });
            }
        }
    }
    let mut out = format!("curl {}", sh(&r.url));
    for arg in args {
        out.push_str(" \\\n  ");
        out.push_str(&arg);
    }
    out.push('\n');
    out
}

/// "1.5" for 1500 ms, "30" for 30000.
fn seconds(ms: u64) -> String {
    if ms % 1000 == 0 { (ms / 1000).to_string() } else { format!("{}", ms as f64 / 1000.0) }
}

/// The body as pretty JSON when it is JSON, so the code reads well.
fn as_json(r: &Request, text: &str) -> Option<String> {
    let json_type = r.headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("content-type") && v.contains("json"));
    let value: serde_json::Value = serde_json::from_str(text).ok().filter(|_| json_type)?;
    serde_json::to_string_pretty(&value).ok()
}

fn indent(text: &str, by: &str) -> String {
    text.replace('\n', &format!("\n{by}"))
}

fn fetch(r: &Request) -> String {
    let mut pre = Vec::new();
    let mut options = vec![format!("method: {}", lit(r.method.as_str()))];
    if !r.headers.is_empty() {
        let lines: Vec<_> = r.headers.iter().map(|(k, v)| format!("    {}: {},", lit(k), lit(v))).collect();
        options.push(format!("headers: {{\n{}\n  }}", lines.join("\n")));
    }
    let blob = |source: &Source, content_type: Option<&str>| match content_type {
        Some(t) => format!("await openAsBlob({}, {{ type: {} }})", lit(&source.path), lit(t)),
        None => format!("await openAsBlob({})", lit(&source.path)),
    };
    let mut reads_files = false;
    match &r.body {
        Body::None => {}
        Body::Text(text) => options.push(match as_json(r, text) {
            Some(json) => format!("body: JSON.stringify({})", indent(&json, "  ")),
            None => format!("body: {}", lit(text)),
        }),
        Body::File(source) => {
            reads_files = true;
            options.push(format!("body: {}", blob(source, None)));
        }
        Body::Multipart(fields) => {
            pre.push("const form = new FormData();".to_owned());
            for (name, part) in fields {
                pre.push(match part {
                    Part::Text(value) => format!("form.append({}, {});", lit(name), lit(value)),
                    Part::File { source, content_type } => {
                        reads_files = true;
                        format!(
                            "form.append({}, {}, {});",
                            lit(name),
                            blob(source, content_type.as_deref()),
                            lit(&source.name)
                        )
                    }
                });
            }
            pre.push(String::new());
            options.push("body: form".into());
        }
    }
    if !r.follow_redirects {
        options.push("redirect: \"manual\"".into());
    }
    if r.timeout_ms > 0 {
        options.push(format!("signal: AbortSignal.timeout({})", r.timeout_ms));
    }

    let mut out = String::new();
    if reads_files {
        out.push_str("import { openAsBlob } from \"node:fs\";\n\n");
    }
    for line in pre {
        out.push_str(&line);
        out.push('\n');
    }
    out.push_str(&format!("const response = await fetch({}, {{\n", lit(&r.url)));
    for option in options {
        out.push_str(&format!("  {option},\n"));
    }
    out.push_str("});\n\nconsole.log(response.status, await response.text());\n");
    out
}

fn python(r: &Request) -> String {
    let mut args = vec![lit(&r.url)];
    if !r.headers.is_empty() {
        let lines: Vec<_> = r.headers.iter().map(|(k, v)| format!("        {}: {},", lit(k), lit(v))).collect();
        args.push(format!("headers={{\n{}\n    }}", lines.join("\n")));
    }
    match &r.body {
        Body::None => {}
        Body::Text(text) => args.push(format!("data={}", lit(text))),
        Body::File(source) => args.push(format!("data=open({}, \"rb\")", lit(&source.path))),
        Body::Multipart(fields) => {
            // A list keeps the order and allows a name twice; (None, value)
            // sends a plain text field.
            let lines: Vec<_> = fields
                .iter()
                .map(|(name, part)| match part {
                    Part::Text(value) => format!("        ({}, (None, {})),", lit(name), lit(value)),
                    Part::File { source, content_type } => format!(
                        "        ({}, ({}, open({}, \"rb\"){})),",
                        lit(name),
                        lit(&source.name),
                        lit(&source.path),
                        content_type.as_deref().map(|t| format!(", {}", lit(t))).unwrap_or_default()
                    ),
                })
                .collect();
            args.push(format!("files=[\n{}\n    ]", lines.join("\n")));
        }
    }
    // requests follows redirects for every method but HEAD.
    if r.follow_redirects == (r.method == HttpMethod::Head) {
        args.push(format!("allow_redirects={}", if r.follow_redirects { "True" } else { "False" }));
    }
    if r.timeout_ms > 0 {
        args.push(format!("timeout={}", seconds(r.timeout_ms)));
    }
    let mut out = format!("import requests\n\nresponse = requests.{}(\n", r.method.as_str().to_lowercase());
    for arg in args {
        out.push_str(&format!("    {arg},\n"));
    }
    out.push_str(")\n\nprint(response.status_code, response.text)\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inherit::Ancestors;
    use crate::model::{ApiRequest, Auth, AuthType, BinaryBody, FormDataRow, Kv};
    use crate::resolve::resolve_parts;
    use crate::template::VarMap;

    fn parts(request: &ApiRequest) -> Parts {
        let vars: VarMap = [("host".to_owned(), "api.example.com".to_owned())].into_iter().collect();
        resolve_parts(request, &Ancestors::default(), &vars, 0)
    }

    fn json_post() -> ApiRequest {
        let mut request = ApiRequest {
            method: HttpMethod::Post,
            url: "https://{{host}}/users".into(),
            headers: vec![Kv::new("X-Note", "it's")],
            body_type: BodyType::Json,
            auth: Auth { kind: AuthType::Bearer, token: Some("t0k".into()), ..Auth::default() },
            ..ApiRequest::default()
        };
        request.body_drafts.json = r#"{"name": "Ann"}"#.into();
        request
    }

    #[test]
    fn curl_quotes_for_the_shell() {
        assert_eq!(
            generate(Lang::Curl, &parts(&json_post())),
            "curl 'https://api.example.com/users' \\\n  -X POST \\\n  -L \\\n  -H 'X-Note: it'\\''s' \\\n  \
             -H 'Authorization: Bearer t0k' \\\n  -H 'Content-Type: application/json' \\\n  \
             --data-raw '{\"name\": \"Ann\"}'\n"
        );
    }

    #[test]
    fn fetch_writes_json_bodies_as_objects() {
        assert_eq!(
            generate(Lang::Fetch, &parts(&json_post())),
            r#"const response = await fetch("https://api.example.com/users", {
  method: "POST",
  headers: {
    "X-Note": "it's",
    "Authorization": "Bearer t0k",
    "Content-Type": "application/json",
  },
  body: JSON.stringify({
    "name": "Ann"
  }),
});

console.log(response.status, await response.text());
"#
        );
    }

    #[test]
    fn python_sends_the_body_as_is() {
        assert_eq!(
            generate(Lang::Python, &parts(&json_post())),
            r#"import requests

response = requests.post(
    "https://api.example.com/users",
    headers={
        "X-Note": "it's",
        "Authorization": "Bearer t0k",
        "Content-Type": "application/json",
    },
    data="{\"name\": \"Ann\"}",
)

print(response.status_code, response.text)
"#
        );
    }

    #[test]
    fn multipart_leaves_the_boundary_to_the_tool() {
        let file = StoredFile {
            name: "me.png".into(),
            mime_type: "image/png".into(),
            path: Some("/tmp/me.png".into()),
            ..StoredFile::default()
        };
        let mut request = ApiRequest {
            method: HttpMethod::Post,
            url: "https://x.test/up".into(),
            headers: vec![Kv::new("Content-Type", "multipart/form-data")],
            body_type: BodyType::FormData,
            follow_redirects: Some(false),
            ..ApiRequest::default()
        };
        request.body_drafts.form_data = vec![
            FormDataRow { key: "note".into(), value: "@not-a-file".into(), ..FormDataRow::default() },
            FormDataRow { key: "pic".into(), kind: FormDataKind::File, files: vec![file], ..FormDataRow::default() },
        ];
        let p = parts(&request);
        assert_eq!(
            generate(Lang::Curl, &p),
            "curl 'https://x.test/up' \\\n  -X POST \\\n  --form-string 'note=@not-a-file' \\\n  \
             -F 'pic=@/tmp/me.png;type=image/png'\n"
        );
        let js = generate(Lang::Fetch, &p);
        assert!(js.starts_with("import { openAsBlob } from \"node:fs\";\n\nconst form = new FormData();\n"));
        assert!(
            js.contains(
                "form.append(\"pic\", await openAsBlob(\"/tmp/me.png\", { type: \"image/png\" }), \"me.png\");"
            )
        );
        assert!(js.contains("  body: form,\n  redirect: \"manual\",\n"));
        assert!(!js.contains("headers"));
        let py = generate(Lang::Python, &p);
        assert!(py.contains("        (\"note\", (None, \"@not-a-file\")),\n"));
        assert!(py.contains("        (\"pic\", (\"me.png\", open(\"/tmp/me.png\", \"rb\"), \"image/png\")),\n"));
        assert!(py.contains("    allow_redirects=False,\n"));
    }

    #[test]
    fn binary_reads_the_file_and_get_drops_the_body() {
        let mut request = ApiRequest {
            method: HttpMethod::Put,
            url: "https://x.test/blob".into(),
            body_type: BodyType::Binary,
            timeout_ms: 1500,
            ..ApiRequest::default()
        };
        request.body_drafts.binary = BinaryBody {
            file: Some(StoredFile { name: "a.bin".into(), path: Some("/d/a.bin".into()), ..StoredFile::default() }),
        };
        let curl = generate(Lang::Curl, &parts(&request));
        assert!(curl.contains("--max-time 1.5"));
        assert!(curl.contains("-H 'Content-Type: application/octet-stream'"));
        assert!(curl.contains("--data-binary '@/d/a.bin'"));
        assert!(generate(Lang::Python, &parts(&request)).contains("    data=open(\"/d/a.bin\", \"rb\"),\n"));

        request.method = HttpMethod::Get;
        let curl = generate(Lang::Curl, &parts(&request));
        assert_eq!(curl, "curl 'https://x.test/blob' \\\n  -L \\\n  --max-time 1.5\n");
    }
}
