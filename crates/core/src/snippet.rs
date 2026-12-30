//! Code that sends a request the way Reqlo would, in the languages and
//! clients people reach for most, with variables filled in and auth applied.

use crate::model::{AwsSigV4, BodyType, FormDataKind, HttpMethod, HttpVersion, StoredFile};
use crate::resolve::{Parts, graphql_payload};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lang {
    #[default]
    Curl,
    Fetch,
    Axios,
    Python,
    Go,
    Rust,
    Java,
    CSharp,
    Php,
    Kotlin,
    Swift,
    Ruby,
    PowerShell,
    Dart,
}

impl Lang {
    pub const ALL: [Lang; 14] = [
        Self::Curl,
        Self::Fetch,
        Self::Axios,
        Self::Python,
        Self::Go,
        Self::Rust,
        Self::Java,
        Self::Kotlin,
        Self::Swift,
        Self::Dart,
        Self::CSharp,
        Self::Php,
        Self::Ruby,
        Self::PowerShell,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Curl => "cURL",
            Self::Fetch => "JavaScript (fetch)",
            Self::Axios => "JavaScript (Axios)",
            Self::Python => "Python (requests)",
            Self::Go => "Go (net/http)",
            Self::Rust => "Rust (reqwest)",
            Self::Java => "Java (OkHttp)",
            Self::CSharp => "C# (HttpClient)",
            Self::Php => "PHP (cURL)",
            Self::Kotlin => "Kotlin (OkHttp)",
            Self::Swift => "Swift (URLSession)",
            Self::Ruby => "Ruby (Net::HTTP)",
            Self::PowerShell => "PowerShell (Invoke-WebRequest)",
            Self::Dart => "Dart (http)",
        }
    }

    /// A name short enough for a tab.
    pub fn short_label(self) -> &'static str {
        match self {
            Self::Curl => "cURL",
            Self::Fetch => "fetch",
            Self::Axios => "Axios",
            Self::Python => "Python",
            Self::Go => "Go",
            Self::Rust => "Rust",
            Self::Java => "Java",
            Self::CSharp => "C#",
            Self::Php => "PHP",
            Self::Kotlin => "Kotlin",
            Self::Swift => "Swift",
            Self::Ruby => "Ruby",
            Self::PowerShell => "PowerShell",
            Self::Dart => "Dart",
        }
    }

    /// The syntax-highlighting language of the code.
    pub fn highlight(self) -> &'static str {
        match self {
            Self::Curl => "bash",
            Self::Fetch | Self::Axios => "javascript",
            Self::Python => "python",
            Self::Go => "go",
            Self::Rust => "rust",
            Self::Java => "java",
            Self::CSharp => "csharp",
            Self::Php => "php",
            Self::Kotlin => "kotlin",
            Self::Swift => "swift",
            Self::Ruby => "ruby",
            Self::PowerShell => "powershell",
            Self::Dart => "dart",
        }
    }

    /// How a line comment starts.
    fn comment(self) -> &'static str {
        match self {
            Self::Curl | Self::Python | Self::Ruby | Self::PowerShell => "#",
            _ => "//",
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
    verify_tls: bool,
    timeout_ms: u64,
    http_version: HttpVersion,
    digest: Option<(String, String)>,
    aws: Option<AwsSigV4>,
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
        verify_tls: parts.verify_tls,
        timeout_ms: parts.timeout_ms,
        http_version: parts.http_version,
        digest: parts.digest.clone(),
        aws: parts.aws.clone(),
    }
}

pub fn generate(lang: Lang, parts: &Parts) -> String {
    let request = request(parts);
    let code = match lang {
        Lang::Curl => curl(&request),
        Lang::Fetch => fetch(&request),
        Lang::Axios => axios(&request),
        Lang::Python => python(&request),
        Lang::Go => go(&request),
        Lang::Rust => rust(&request),
        Lang::Java => java(&request),
        Lang::CSharp => csharp(&request),
        Lang::Php => php(&request),
        Lang::Kotlin => kotlin(&request),
        Lang::Swift => swift(&request),
        Lang::Ruby => ruby(&request),
        Lang::PowerShell => powershell(&request),
        Lang::Dart => dart(&request),
    };
    let c = lang.comment();
    match lang {
        Lang::Curl => code,
        // Signed when sent, so a signature written here would expire.
        _ if request.aws.is_some() => format!(
            "{c} This request is signed with AWS Signature V4, which this snippet leaves out: sign it\n\
             {c} with the AWS SDK for this language, or copy it as cURL, which signs it itself.\n{code}"
        ),
        Lang::Python | Lang::Php | Lang::PowerShell => code,
        // No built-in Digest support to write out.
        _ if request.digest.is_some() => format!(
            "{c} This request uses Digest auth, which this snippet leaves out: answer the server's\n\
             {c} 401 challenge with a Digest library for this language.\n{code}"
        ),
        _ => code,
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
    if !r.verify_tls {
        args.push("-k".into());
    }
    match r.http_version {
        HttpVersion::Auto => {}
        HttpVersion::Http1 => args.push("--http1.1".into()),
        HttpVersion::Http2 if r.url.starts_with("http://") => args.push("--http2-prior-knowledge".into()),
        HttpVersion::Http2 => args.push("--http2".into()),
    }
    if r.timeout_ms > 0 {
        args.push(format!("--max-time {}", seconds(r.timeout_ms)));
    }
    if let Some((user, password)) = &r.digest {
        args.push(format!("--digest -u {}", sh(&format!("{user}:{password}"))));
    }
    if let Some(aws) = &r.aws {
        let region = if aws.region.trim().is_empty() { "us-east-1" } else { aws.region.trim() };
        args.push(format!("--aws-sigv4 {}", sh(&format!("aws:amz:{region}:{}", aws.service.trim()))));
        args.push(format!("-u {}", sh(&format!("{}:{}", aws.access_key.trim(), aws.secret_key))));
        if let Some(token) = aws.session_token.as_deref().filter(|t| !t.trim().is_empty()) {
            args.push(format!("-H {}", sh(&format!("X-Amz-Security-Token: {}", token.trim()))));
        }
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
    if !r.verify_tls {
        args.push("verify=False".into());
    }
    let mut imports = "import requests\n".to_owned();
    if let Some((user, password)) = &r.digest {
        imports.push_str("from requests.auth import HTTPDigestAuth\n");
        args.push(format!("auth=HTTPDigestAuth({}, {})", lit(user), lit(password)));
    }
    let mut out = format!("{imports}\nresponse = requests.{}(\n", r.method.as_str().to_lowercase());
    for arg in args {
        out.push_str(&format!("    {arg},\n"));
    }
    out.push_str(")\n\nprint(response.status_code, response.text)\n");
    out
}

/// The request's Content-Type, if it sets one.
fn content_type(r: &Request) -> Option<&str> {
    r.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-type")).map(|(_, v)| v.as_str())
}

fn axios(r: &Request) -> String {
    let mut imports = Vec::new();
    let mut pre = Vec::new();
    let mut config =
        vec![format!("method: {}", lit(&r.method.as_str().to_lowercase())), format!("url: {}", lit(&r.url))];
    if !r.headers.is_empty() {
        let lines: Vec<_> = r.headers.iter().map(|(k, v)| format!("    {}: {},", lit(k), lit(v))).collect();
        config.push(format!("headers: {{\n{}\n  }}", lines.join("\n")));
    }
    match &r.body {
        Body::None => {}
        Body::Text(text) => config.push(match as_json(r, text) {
            Some(json) => format!("data: {}", indent(&json, "  ")),
            None => format!("data: {}", lit(text)),
        }),
        Body::File(source) => {
            imports.push("import { readFile } from \"node:fs/promises\";");
            config.push(format!("data: await readFile({})", lit(&source.path)));
        }
        Body::Multipart(fields) => {
            pre.push("const form = new FormData();".to_owned());
            for (name, part) in fields {
                pre.push(match part {
                    Part::Text(value) => format!("form.append({}, {});", lit(name), lit(value)),
                    Part::File { source, content_type } => {
                        if !imports.contains(&"import { openAsBlob } from \"node:fs\";") {
                            imports.push("import { openAsBlob } from \"node:fs\";");
                        }
                        let blob = match content_type {
                            Some(t) => format!("await openAsBlob({}, {{ type: {} }})", lit(&source.path), lit(t)),
                            None => format!("await openAsBlob({})", lit(&source.path)),
                        };
                        format!("form.append({}, {blob}, {});", lit(name), lit(&source.name))
                    }
                });
            }
            pre.push(String::new());
            config.push("data: form".into());
        }
    }
    if !r.follow_redirects {
        config.push("maxRedirects: 0".into());
    }
    if r.timeout_ms > 0 {
        config.push(format!("timeout: {}", r.timeout_ms));
    }
    // Like Reqlo: a 4xx or 5xx is a response, not an error.
    config.push("validateStatus: () => true".into());

    let mut out = String::from("import axios from \"axios\";\n");
    for line in imports {
        out.push_str(line);
        out.push('\n');
    }
    out.push('\n');
    for line in pre {
        out.push_str(&line);
        out.push('\n');
    }
    out.push_str("const response = await axios({\n");
    for option in config {
        out.push_str(&format!("  {option},\n"));
    }
    out.push_str("});\n\nconsole.log(response.status, response.data);\n");
    out
}

/// Go's check after a call that can fail.
const GO_CHECK: &str = "\tif err != nil {\n\t\tpanic(err)\n\t}\n";

fn go(r: &Request) -> String {
    let mut imports = vec!["fmt", "io", "net/http"];
    let mut setup = String::new();
    let mut body = "nil".to_owned();
    let mut after = String::new();
    match &r.body {
        Body::None => {}
        Body::Text(text) => {
            imports.push("strings");
            body = format!("strings.NewReader({})", lit(text));
        }
        Body::File(source) => {
            imports.push("os");
            setup.push_str(&format!(
                "\tfile, err := os.Open({})\n{GO_CHECK}\tdefer file.Close()\n\n",
                lit(&source.path)
            ));
            body = "file".into();
        }
        Body::Multipart(fields) => {
            imports.extend(["bytes", "mime/multipart"]);
            setup.push_str("\tvar form bytes.Buffer\n\twriter := multipart.NewWriter(&form)\n");
            for (name, part) in fields {
                match part {
                    Part::Text(value) => setup.push_str(&format!(
                        "\tif err := writer.WriteField({}, {}); err != nil {{\n\t\tpanic(err)\n\t}}\n",
                        lit(name),
                        lit(value)
                    )),
                    Part::File { source, .. } => {
                        if !imports.contains(&"os") {
                            imports.push("os");
                        }
                        setup.push_str(&format!(
                            "\tif part, err := writer.CreateFormFile({}, {}); err != nil {{\n\t\tpanic(err)\n\t}} else if data, err := os.ReadFile({}); err != nil {{\n\t\tpanic(err)\n\t}} else {{\n\t\tpart.Write(data)\n\t}}\n",
                            lit(name),
                            lit(&source.name),
                            lit(&source.path)
                        ));
                    }
                }
            }
            setup.push_str("\twriter.Close()\n\n");
            body = "&form".into();
            after = "\treq.Header.Set(\"Content-Type\", writer.FormDataContentType())\n".into();
        }
    }
    let mut client = Vec::new();
    if r.timeout_ms > 0 {
        imports.push("time");
        client.push(("Timeout:", format!("{} * time.Millisecond", r.timeout_ms)));
    }
    if !r.follow_redirects {
        client.push((
            "CheckRedirect:",
            "func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }".into(),
        ));
    }
    imports.sort();

    let mut out = String::from("package main\n\nimport (\n");
    for i in imports {
        out.push_str(&format!("\t{}\n", lit(i)));
    }
    out.push_str(")\n\nfunc main() {\n");
    out.push_str(&setup);
    out.push_str(&format!(
        "\treq, err := http.NewRequest({}, {}, {body})\n{GO_CHECK}",
        lit(r.method.as_str()),
        lit(&r.url)
    ));
    for (k, v) in &r.headers {
        out.push_str(&format!("\treq.Header.Add({}, {})\n", lit(k), lit(v)));
    }
    out.push_str(&after);
    if client.is_empty() {
        out.push_str("\n\tclient := &http.Client{}\n");
    } else {
        // Aligned as gofmt would.
        let width = client.iter().map(|(k, _)| k.len()).max().unwrap_or(0);
        out.push_str("\n\tclient := &http.Client{\n");
        for (k, v) in client {
            out.push_str(&format!("\t\t{k:width$} {v},\n"));
        }
        out.push_str("\t}\n");
    }
    out.push_str(&format!("\tresp, err := client.Do(req)\n{GO_CHECK}\tdefer resp.Body.Close()\n\n"));
    out.push_str(&format!("\tbody, err := io.ReadAll(resp.Body)\n{GO_CHECK}"));
    out.push_str("\tfmt.Println(resp.Status)\n\tfmt.Println(string(body))\n}\n");
    out
}

/// A Rust string literal.
fn rust_lit(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn rust(r: &Request) -> String {
    let mut setup = String::new();
    let mut tail = None;
    match &r.body {
        Body::None => {}
        Body::Text(text) => tail = Some(format!(".body({})", rust_lit(text))),
        Body::File(source) => tail = Some(format!(".body(tokio::fs::read({}).await?)", rust_lit(&source.path))),
        Body::Multipart(fields) => {
            setup.push_str("    let form = reqwest::multipart::Form::new()");
            for (name, part) in fields {
                match part {
                    Part::Text(value) => {
                        setup.push_str(&format!("\n        .text({}, {})", rust_lit(name), rust_lit(value)))
                    }
                    Part::File { source, content_type } => {
                        setup.push_str(&format!(
                            "\n        .part(\n            {},\n            reqwest::multipart::Part::bytes(tokio::fs::read({}).await?)\n                .file_name({}){},\n        )",
                            rust_lit(name),
                            rust_lit(&source.path),
                            rust_lit(&source.name),
                            content_type.as_deref().map(|t| format!("\n                .mime_str({})?", rust_lit(t))).unwrap_or_default()
                        ));
                    }
                }
            }
            setup.push_str(";\n\n");
            tail = Some(".multipart(form)".into());
        }
    }
    let mut out = String::new();
    if r.timeout_ms > 0 {
        out.push_str("use std::time::Duration;\n\n");
    }
    out.push_str("#[tokio::main]\nasync fn main() -> Result<(), Box<dyn std::error::Error>> {\n");
    if r.follow_redirects && r.verify_tls && r.timeout_ms == 0 {
        out.push_str("    let client = reqwest::Client::new();\n\n");
    } else {
        out.push_str("    let client = reqwest::Client::builder()\n");
        if !r.follow_redirects {
            out.push_str("        .redirect(reqwest::redirect::Policy::none())\n");
        }
        if !r.verify_tls {
            out.push_str("        .danger_accept_invalid_certs(true)\n");
        }
        if r.timeout_ms > 0 {
            out.push_str(&format!("        .timeout(Duration::from_millis({}))\n", r.timeout_ms));
        }
        out.push_str("        .build()?;\n\n");
    }
    out.push_str(&setup);
    out.push_str(&format!(
        "    let response = client\n        .request(reqwest::Method::{}, {})\n",
        r.method.as_str(),
        rust_lit(&r.url)
    ));
    for (k, v) in &r.headers {
        out.push_str(&format!("        .header({}, {})\n", rust_lit(k), rust_lit(v)));
    }
    if let Some(tail) = tail {
        out.push_str(&format!("        {tail}\n"));
    }
    out.push_str("        .send()\n        .await?;\n\n");
    out.push_str(
        "    println!(\"{}\", response.status());\n    println!(\"{}\", response.text().await?);\n    Ok(())\n}\n",
    );
    out
}

fn java(r: &Request) -> String {
    let media = |t: Option<&str>| t.map(|t| format!("MediaType.parse({})", lit(t))).unwrap_or_else(|| "null".into());
    let body = match &r.body {
        Body::None if matches!(r.method, HttpMethod::Post | HttpMethod::Put | HttpMethod::Patch) => {
            // OkHttp won't send these methods without a body.
            "RequestBody.create(new byte[0], null)".to_owned()
        }
        Body::None => "null".to_owned(),
        Body::Text(text) => format!("RequestBody.create({}, {})", lit(text), media(content_type(r))),
        Body::File(source) => {
            format!("RequestBody.create(new File({}), {})", lit(&source.path), media(content_type(r)))
        }
        Body::Multipart(fields) => {
            let mut b = String::from("new MultipartBody.Builder()\n            .setType(MultipartBody.FORM)");
            for (name, part) in fields {
                b.push_str(&match part {
                    Part::Text(value) => format!("\n            .addFormDataPart({}, {})", lit(name), lit(value)),
                    Part::File { source, content_type } => format!(
                        "\n            .addFormDataPart({}, {}, RequestBody.create(new File({}), {}))",
                        lit(name),
                        lit(&source.name),
                        lit(&source.path),
                        media(content_type.as_deref())
                    ),
                });
            }
            b.push_str("\n            .build()");
            b
        }
    };
    let mut out = String::from("import java.io.File;\n");
    if r.timeout_ms > 0 {
        out.push_str("import java.util.concurrent.TimeUnit;\n");
    }
    out.push_str(
        "import okhttp3.*;\n\npublic class Main {\n    public static void main(String[] args) throws Exception {\n",
    );
    out.push_str("        OkHttpClient client = new OkHttpClient.Builder()\n");
    if !r.follow_redirects {
        out.push_str("            .followRedirects(false)\n");
    }
    if r.timeout_ms > 0 {
        out.push_str(&format!("            .callTimeout({}, TimeUnit.MILLISECONDS)\n", r.timeout_ms));
    }
    out.push_str("            .build();\n\n");
    out.push_str(&format!("        RequestBody body = {body};\n"));
    out.push_str(&format!(
        "        Request request = new Request.Builder()\n            .url({})\n            .method({}, body)\n",
        lit(&r.url),
        lit(r.method.as_str())
    ));
    for (k, v) in &r.headers {
        out.push_str(&format!("            .addHeader({}, {})\n", lit(k), lit(v)));
    }
    out.push_str("            .build();\n\n");
    out.push_str("        try (Response response = client.newCall(request).execute()) {\n");
    out.push_str("            System.out.println(response.code());\n            System.out.println(response.body().string());\n        }\n    }\n}\n");
    out
}

fn csharp(r: &Request) -> String {
    let mut out = String::new();
    if r.follow_redirects {
        out.push_str("var client = new HttpClient();\n");
    } else {
        out.push_str("var client = new HttpClient(new HttpClientHandler { AllowAutoRedirect = false });\n");
    }
    if r.timeout_ms > 0 {
        out.push_str(&format!("client.Timeout = TimeSpan.FromMilliseconds({});\n", r.timeout_ms));
    }
    out.push_str(&format!(
        "\nvar request = new HttpRequestMessage(new HttpMethod({}), {});\n",
        lit(r.method.as_str()),
        lit(&r.url)
    ));
    // Content-Type belongs to the body in .NET, not the request.
    for (k, v) in r.headers.iter().filter(|(k, _)| !k.eq_ignore_ascii_case("content-type")) {
        out.push_str(&format!("request.Headers.TryAddWithoutValidation({}, {});\n", lit(k), lit(v)));
    }
    let content = match &r.body {
        Body::None => None,
        Body::Text(text) => Some(format!("new StringContent({})", lit(text))),
        Body::File(source) => {
            Some(format!("new ByteArrayContent(await File.ReadAllBytesAsync({}))", lit(&source.path)))
        }
        Body::Multipart(fields) => {
            out.push_str("\nvar form = new MultipartFormDataContent();\n");
            let mut files = 0;
            for (name, part) in fields {
                match part {
                    Part::Text(value) => {
                        out.push_str(&format!("form.Add(new StringContent({}), {});\n", lit(value), lit(name)))
                    }
                    Part::File { source, content_type } => {
                        files += 1;
                        let var = format!("file{files}");
                        out.push_str(&format!(
                            "var {var} = new ByteArrayContent(await File.ReadAllBytesAsync({}));\n",
                            lit(&source.path)
                        ));
                        if let Some(t) = content_type {
                            out.push_str(&format!(
                                "{var}.Headers.TryAddWithoutValidation(\"Content-Type\", {});\n",
                                lit(t)
                            ));
                        }
                        out.push_str(&format!("form.Add({var}, {}, {});\n", lit(name), lit(&source.name)));
                    }
                }
            }
            Some("form".into())
        }
    };
    if let Some(content) = content {
        out.push_str(&format!("request.Content = {content};\n"));
        if let (Some(t), false) = (content_type(r), matches!(r.body, Body::Multipart(_))) {
            out.push_str("request.Content.Headers.Remove(\"Content-Type\");\n");
            out.push_str(&format!("request.Content.Headers.TryAddWithoutValidation(\"Content-Type\", {});\n", lit(t)));
        }
    }
    out.push_str("\nvar response = await client.SendAsync(request);\n");
    out.push_str("Console.WriteLine((int)response.StatusCode);\nConsole.WriteLine(await response.Content.ReadAsStringAsync());\n");
    out
}

/// A single-quoted PHP string.
fn php_lit(text: &str) -> String {
    format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'"))
}

fn php(r: &Request) -> String {
    let mut options = vec![format!("CURLOPT_URL => {}", php_lit(&r.url)), "CURLOPT_RETURNTRANSFER => true".into()];
    match r.method {
        HttpMethod::Get => {}
        HttpMethod::Head => options.push("CURLOPT_NOBODY => true".into()),
        m => options.push(format!("CURLOPT_CUSTOMREQUEST => {}", php_lit(m.as_str()))),
    }
    if r.follow_redirects {
        options.push("CURLOPT_FOLLOWLOCATION => true".into());
    }
    if r.timeout_ms > 0 {
        options.push(format!("CURLOPT_TIMEOUT_MS => {}", r.timeout_ms));
    }
    if let Some((user, password)) = &r.digest {
        options.push("CURLOPT_HTTPAUTH => CURLAUTH_DIGEST".into());
        options.push(format!("CURLOPT_USERPWD => {}", php_lit(&format!("{user}:{password}"))));
    }
    if !r.headers.is_empty() {
        let lines: Vec<_> =
            r.headers.iter().map(|(k, v)| format!("        {},", php_lit(&format!("{k}: {v}")))).collect();
        options.push(format!("CURLOPT_HTTPHEADER => [\n{}\n    ]", lines.join("\n")));
    }
    match &r.body {
        Body::None => {}
        Body::Text(text) => options.push(format!("CURLOPT_POSTFIELDS => {}", php_lit(text))),
        Body::File(source) => {
            options.push(format!("CURLOPT_POSTFIELDS => file_get_contents({})", php_lit(&source.path)))
        }
        Body::Multipart(fields) => {
            // An array is sent as multipart/form-data. A name used twice
            // keeps only its last value, as PHP arrays do.
            let lines: Vec<_> = fields
                .iter()
                .map(|(name, part)| match part {
                    Part::Text(value) => format!("        {} => {},", php_lit(name), php_lit(value)),
                    Part::File { source, content_type } => format!(
                        "        {} => new CURLFile({}, {}, {}),",
                        php_lit(name),
                        php_lit(&source.path),
                        php_lit(content_type.as_deref().unwrap_or("application/octet-stream")),
                        php_lit(&source.name)
                    ),
                })
                .collect();
            options.push(format!("CURLOPT_POSTFIELDS => [\n{}\n    ]", lines.join("\n")));
        }
    }
    let mut out = String::from("<?php\n\n$curl = curl_init();\ncurl_setopt_array($curl, [\n");
    for option in options {
        out.push_str(&format!("    {option},\n"));
    }
    out.push_str("]);\n\n$response = curl_exec($curl);\nif ($response === false) {\n    throw new RuntimeException(curl_error($curl));\n}\n\n");
    out.push_str(
        "echo curl_getinfo($curl, CURLINFO_HTTP_CODE), PHP_EOL;\necho $response, PHP_EOL;\ncurl_close($curl);\n",
    );
    out
}

/// A double-quoted Kotlin string: `$` would start a template.
fn kotlin_lit(text: &str) -> String {
    lit(text).replace('$', "\\$")
}

fn kotlin(r: &Request) -> String {
    let media =
        |t: Option<&str>| t.map(|t| format!("{}.toMediaType()", kotlin_lit(t))).unwrap_or_else(|| "null".into());
    let body = match &r.body {
        Body::None if matches!(r.method, HttpMethod::Post | HttpMethod::Put | HttpMethod::Patch) => {
            // OkHttp won't send these methods without a body.
            "ByteArray(0).toRequestBody()".to_owned()
        }
        Body::None => "null".to_owned(),
        Body::Text(text) => format!("{}.toRequestBody({})", kotlin_lit(text), media(content_type(r))),
        Body::File(source) => format!("File({}).asRequestBody({})", kotlin_lit(&source.path), media(content_type(r))),
        Body::Multipart(fields) => {
            let mut b = String::from("MultipartBody.Builder()\n    .setType(MultipartBody.FORM)");
            for (name, part) in fields {
                b.push_str(&match part {
                    Part::Text(value) => format!("\n    .addFormDataPart({}, {})", kotlin_lit(name), kotlin_lit(value)),
                    Part::File { source, content_type } => format!(
                        "\n    .addFormDataPart({}, {}, File({}).asRequestBody({}))",
                        kotlin_lit(name),
                        kotlin_lit(&source.name),
                        kotlin_lit(&source.path),
                        media(content_type.as_deref())
                    ),
                });
            }
            b.push_str("\n    .build()");
            b
        }
    };
    let mut out = String::from(
        "import java.io.File\nimport java.util.concurrent.TimeUnit\nimport okhttp3.*\n\
         import okhttp3.MediaType.Companion.toMediaType\nimport okhttp3.RequestBody.Companion.asRequestBody\n\
         import okhttp3.RequestBody.Companion.toRequestBody\n\nfun main() {\n",
    );
    out.push_str("    val client = OkHttpClient.Builder()\n");
    if !r.follow_redirects {
        out.push_str("        .followRedirects(false)\n");
    }
    if r.timeout_ms > 0 {
        out.push_str(&format!("        .callTimeout({}, TimeUnit.MILLISECONDS)\n", r.timeout_ms));
    }
    match r.http_version {
        HttpVersion::Auto => {}
        HttpVersion::Http1 => out.push_str("        .protocols(listOf(Protocol.HTTP_1_1))\n"),
        HttpVersion::Http2 if r.url.starts_with("http://") => {
            out.push_str("        .protocols(listOf(Protocol.H2_PRIOR_KNOWLEDGE))\n")
        }
        HttpVersion::Http2 => out.push_str("        .protocols(listOf(Protocol.HTTP_2, Protocol.HTTP_1_1))\n"),
    }
    out.push_str("        .build()\n\n");
    out.push_str(&format!("    val body = {}\n", indent(&body, "    ")));
    out.push_str(&format!(
        "    val request = Request.Builder()\n        .url({})\n        .method({}, body)\n",
        kotlin_lit(&r.url),
        kotlin_lit(r.method.as_str())
    ));
    for (k, v) in &r.headers {
        out.push_str(&format!("        .addHeader({}, {})\n", kotlin_lit(k), kotlin_lit(v)));
    }
    out.push_str("        .build()\n\n");
    out.push_str("    client.newCall(request).execute().use { response ->\n");
    out.push_str("        println(response.code)\n        println(response.body?.string())\n    }\n}\n");
    out
}

fn swift(r: &Request) -> String {
    let mut out = String::from("import Foundation\n\n");
    let session = if r.follow_redirects {
        "URLSession.shared".to_owned()
    } else {
        out.push_str(
            "final class NoRedirects: NSObject, URLSessionTaskDelegate {\n    func urlSession(\n        \
             _ session: URLSession, task: URLSessionTask,\n        willPerformHTTPRedirection response: \
             HTTPURLResponse, newRequest request: URLRequest\n    ) async -> URLRequest? { nil }\n}\n\n",
        );
        "URLSession(configuration: .default, delegate: NoRedirects(), delegateQueue: nil)".to_owned()
    };
    if !r.verify_tls {
        out.push_str(
            "// Reqlo sends this without checking the certificate. URLSession checks it unless a\n\
             // delegate answers the server-trust challenge.\n",
        );
    }
    out.push_str(&format!("var request = URLRequest(url: URL(string: {})!)\n", rust_lit(&r.url)));
    out.push_str(&format!("request.httpMethod = {}\n", rust_lit(r.method.as_str())));
    if r.timeout_ms > 0 {
        out.push_str(&format!("request.timeoutInterval = {}\n", seconds(r.timeout_ms)));
    }
    for (k, v) in &r.headers {
        out.push_str(&format!("request.addValue({}, forHTTPHeaderField: {})\n", rust_lit(v), rust_lit(k)));
    }
    match &r.body {
        Body::None => {}
        Body::Text(text) => out.push_str(&format!("request.httpBody = Data({}.utf8)\n", rust_lit(text))),
        Body::File(source) => out.push_str(&format!(
            "request.httpBody = try Data(contentsOf: URL(fileURLWithPath: {}))\n",
            rust_lit(&source.path)
        )),
        Body::Multipart(fields) => {
            out.push_str(
                "\nlet boundary = \"Boundary-\\(UUID().uuidString)\"\n\
                 request.setValue(\"multipart/form-data; boundary=\\(boundary)\", forHTTPHeaderField: \"Content-Type\")\n\
                 var body = Data()\n\
                 func part(_ headers: String, _ content: Data) {\n    \
                 body.append(Data(\"--\\(boundary)\\r\\n\\(headers)\\r\\n\\r\\n\".utf8))\n    \
                 body.append(content)\n    body.append(Data(\"\\r\\n\".utf8))\n}\n",
            );
            for (name, part) in fields {
                let quoted = |text: &str| text.replace('"', "%22").replace(['\r', '\n'], " ");
                out.push_str(&match part {
                    Part::Text(value) => format!(
                        "part({}, Data({}.utf8))\n",
                        rust_lit(&format!("Content-Disposition: form-data; name=\"{}\"", quoted(name))),
                        rust_lit(value)
                    ),
                    Part::File { source, content_type } => format!(
                        "part({}, try Data(contentsOf: URL(fileURLWithPath: {})))\n",
                        rust_lit(&format!(
                            "Content-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\nContent-Type: {}",
                            quoted(name),
                            quoted(&source.name),
                            content_type.as_deref().unwrap_or("application/octet-stream")
                        )),
                        rust_lit(&source.path)
                    ),
                });
            }
            out.push_str("body.append(Data(\"--\\(boundary)--\\r\\n\".utf8))\nrequest.httpBody = body\n");
        }
    }
    out.push_str(&format!("\nlet (data, response) = try await {session}.data(for: request)\n"));
    out.push_str("print((response as! HTTPURLResponse).statusCode)\nprint(String(decoding: data, as: UTF8.self))\n");
    out
}

fn ruby(r: &Request) -> String {
    let mut out = String::from("require \"net/http\"\n\n");
    out.push_str(&format!("uri = URI({})\n", php_lit(&r.url)));
    out.push_str("http = Net::HTTP.new(uri.host, uri.port)\nhttp.use_ssl = uri.scheme == \"https\"\n");
    if !r.verify_tls {
        out.push_str("http.verify_mode = OpenSSL::SSL::VERIFY_NONE\n");
    }
    if r.timeout_ms > 0 {
        let s = seconds(r.timeout_ms);
        out.push_str(&format!("http.open_timeout = {s}\nhttp.read_timeout = {s}\n"));
    }
    let method = r.method.as_str();
    let class = format!("{}{}", &method[..1], method[1..].to_lowercase());
    out.push_str(&format!("\nrequest = Net::HTTP::{class}.new(uri)\n"));
    for (k, v) in &r.headers {
        out.push_str(&format!("request.add_field({}, {})\n", php_lit(k), php_lit(v)));
    }
    match &r.body {
        Body::None => {}
        Body::Text(text) => out.push_str(&format!("request.body = {}\n", php_lit(text))),
        Body::File(source) => out.push_str(&format!("request.body = File.binread({})\n", php_lit(&source.path))),
        Body::Multipart(fields) => {
            let lines: Vec<_> = fields
                .iter()
                .map(|(name, part)| match part {
                    Part::Text(value) => format!("  [{}, {}],", php_lit(name), php_lit(value)),
                    Part::File { source, content_type } => format!(
                        "  [{}, File.open({}), {{ filename: {}{} }}],",
                        php_lit(name),
                        php_lit(&source.path),
                        php_lit(&source.name),
                        content_type.as_deref().map(|t| format!(", content_type: {}", php_lit(t))).unwrap_or_default()
                    ),
                })
                .collect();
            out.push_str(&format!("request.set_form([\n{}\n], \"multipart/form-data\")\n", lines.join("\n")));
        }
    }
    out.push_str("\nresponse = http.request(request)\n");
    if r.follow_redirects {
        out.push_str(
            "# Net::HTTP doesn't follow redirects: a 3xx response names the next URL in response[\"location\"].\n",
        );
    }
    out.push_str("puts response.code\nputs response.body\n");
    out
}

/// A single-quoted PowerShell string, which only doubles its quotes.
fn ps_lit(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

fn powershell(r: &Request) -> String {
    let mut params = vec![format!("Uri = {}", ps_lit(&r.url))];
    params.push(format!("Method = {}", ps_lit(r.method.as_str())));
    // Content-Type is a parameter of its own; set as a header it can clash with the body.
    let headers: Vec<_> = r.headers.iter().filter(|(k, _)| !k.eq_ignore_ascii_case("content-type")).collect();
    if !headers.is_empty() {
        let lines: Vec<_> = headers.iter().map(|(k, v)| format!("        {} = {}", ps_lit(k), ps_lit(v))).collect();
        params.push(format!("Headers = @{{\n{}\n    }}", lines.join("\n")));
    }
    match &r.body {
        Body::None => {}
        Body::Text(text) => params.push(format!("Body = {}", ps_lit(text))),
        Body::File(source) => params.push(format!("InFile = {}", ps_lit(&source.path))),
        Body::Multipart(fields) => {
            // A hashtable: a name used twice keeps only its last value.
            let lines: Vec<_> = fields
                .iter()
                .map(|(name, part)| match part {
                    Part::Text(value) => format!("        {} = {}", ps_lit(name), ps_lit(value)),
                    Part::File { source, .. } => {
                        format!("        {} = Get-Item -LiteralPath {}", ps_lit(name), ps_lit(&source.path))
                    }
                })
                .collect();
            params.push(format!("Form = @{{\n{}\n    }}", lines.join("\n")));
        }
    }
    if let (Some(t), false) = (content_type(r), matches!(r.body, Body::Multipart(_))) {
        params.push(format!("ContentType = {}", ps_lit(t)));
    }
    if !r.follow_redirects {
        params.push("MaximumRedirection = 0".into());
    }
    if r.timeout_ms > 0 {
        params.push(format!("TimeoutSec = {}", r.timeout_ms.div_ceil(1000)));
    }
    if !r.verify_tls {
        params.push("SkipCertificateCheck = $true".into());
    }
    match r.http_version {
        HttpVersion::Auto => {}
        HttpVersion::Http1 => params.push("HttpVersion = '1.1'".into()),
        HttpVersion::Http2 => params.push("HttpVersion = '2.0'".into()),
    }
    let mut out = String::new();
    if let Some((user, password)) = &r.digest {
        out.push_str(&format!(
            "$password = ConvertTo-SecureString {} -AsPlainText -Force\n\
             $credential = [PSCredential]::new({}, $password)\n\n",
            ps_lit(password),
            ps_lit(user)
        ));
        params.push("Credential = $credential".into());
        if r.url.starts_with("http://") {
            params.push("AllowUnencryptedAuthentication = $true".into());
        }
    }
    params.push("SkipHttpErrorCheck = $true".into());
    out.push_str("$params = @{\n");
    for param in params {
        out.push_str(&format!("    {param}\n"));
    }
    out.push_str("}\n\n$response = Invoke-WebRequest @params\n$response.StatusCode\n$response.Content\n");
    out
}

/// A double-quoted Dart string: `$` would start interpolation.
fn dart_lit(text: &str) -> String {
    rust_lit(text).replace('$', "\\$")
}

fn dart(r: &Request) -> String {
    let multipart = matches!(r.body, Body::Multipart(_));
    let mut imports = Vec::new();
    if matches!(r.body, Body::File(_)) || !r.verify_tls {
        imports.push("import 'dart:io';");
    }
    if let Body::Multipart(fields) = &r.body
        && fields.iter().any(|(_, p)| matches!(p, Part::File { content_type: Some(_), .. }))
    {
        imports.push("import 'package:http_parser/http_parser.dart';");
    }
    imports.push("import 'package:http/http.dart' as http;");
    if !r.verify_tls {
        imports.push("import 'package:http/io_client.dart';");
    }
    let mut out = format!("{}\n\nvoid main() async {{\n", imports.join("\n"));
    let kind = if multipart { "http.MultipartRequest" } else { "http.Request" };
    out.push_str(&format!(
        "  final request = {kind}({}, Uri.parse({}));\n",
        dart_lit(r.method.as_str()),
        dart_lit(&r.url)
    ));
    for (k, v) in &r.headers {
        out.push_str(&format!("  request.headers[{}] = {};\n", dart_lit(k), dart_lit(v)));
    }
    match &r.body {
        Body::None => {}
        Body::Text(text) => out.push_str(&format!("  request.body = {};\n", dart_lit(text))),
        Body::File(source) => {
            out.push_str(&format!("  request.bodyBytes = await File({}).readAsBytes();\n", dart_lit(&source.path)))
        }
        Body::Multipart(fields) => {
            for (name, part) in fields {
                out.push_str(&match part {
                    // A map: a name used twice keeps only its last value.
                    Part::Text(value) => format!("  request.fields[{}] = {};\n", dart_lit(name), dart_lit(value)),
                    Part::File { source, content_type } => format!(
                        "  request.files.add(await http.MultipartFile.fromPath({}, {}, filename: {}{}));\n",
                        dart_lit(name),
                        dart_lit(&source.path),
                        dart_lit(&source.name),
                        content_type
                            .as_deref()
                            .map(|t| format!(", contentType: MediaType.parse({})", dart_lit(t)))
                            .unwrap_or_default()
                    ),
                });
            }
        }
    }
    if !r.follow_redirects {
        out.push_str("  request.followRedirects = false;\n");
    }
    out.push('\n');
    if r.verify_tls {
        out.push_str("  final client = http.Client();\n");
    } else {
        out.push_str("  final client = IOClient(HttpClient()..badCertificateCallback = (_, __, ___) => true);\n");
    }
    let send = if r.timeout_ms > 0 {
        format!("client.send(request).timeout(const Duration(milliseconds: {}))", r.timeout_ms)
    } else {
        "client.send(request)".to_owned()
    };
    out.push_str(&format!("  final response = await http.Response.fromStream(await {send});\n"));
    out.push_str("  print(response.statusCode);\n  print(response.body);\n  client.close();\n}\n");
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
    fn an_aws_signature_is_left_to_curl() {
        let request = ApiRequest {
            url: "https://{{host}}/bucket/key".into(),
            auth: Auth {
                aws: Some(AwsSigV4 {
                    access_key: "AK".into(),
                    secret_key: "SK".into(),
                    service: "s3".into(),
                    session_token: Some("tok".into()),
                    ..AwsSigV4::default()
                }),
                ..Auth::of(AuthType::AwsSigV4)
            },
            ..ApiRequest::default()
        };
        let p = parts(&request);
        let curl = generate(Lang::Curl, &p);
        assert!(curl.contains("--aws-sigv4 'aws:amz:us-east-1:s3'") && curl.contains("-u 'AK:SK'"), "{curl}");
        assert!(curl.contains("X-Amz-Security-Token: tok"), "{curl}");
        assert!(generate(Lang::Python, &p).starts_with("# This request is signed with AWS Signature V4"));
        assert!(generate(Lang::Go, &p).starts_with("// This request is signed with AWS Signature V4"));
    }

    #[test]
    fn digest_auth_is_written_out_where_the_tool_has_it() {
        let request = ApiRequest {
            url: "https://{{host}}/me".into(),
            auth: Auth {
                kind: AuthType::Digest,
                username: Some("ann".into()),
                password: Some("p'w".into()),
                ..Auth::default()
            },
            ..ApiRequest::default()
        };
        let p = parts(&request);
        assert!(p.headers.iter().all(|(k, _)| !k.eq_ignore_ascii_case("authorization")));
        assert!(generate(Lang::Curl, &p).contains(r"--digest -u 'ann:p'\''w'"));
        let py = generate(Lang::Python, &p);
        assert!(
            py.contains("from requests.auth import HTTPDigestAuth")
                && py.contains(r#"auth=HTTPDigestAuth("ann", "p'w")"#),
            "{py}"
        );
        let php = generate(Lang::Php, &p);
        assert!(php.contains("CURLAUTH_DIGEST") && php.contains("CURLOPT_USERPWD"), "{php}");
        assert!(generate(Lang::Go, &p).starts_with("// This request uses Digest auth"));
        assert!(!generate(Lang::Go, &parts(&json_post())).starts_with("//"));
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
    fn every_language_sends_method_url_headers_and_body() {
        let p = parts(&json_post());
        for lang in Lang::ALL {
            let code = generate(lang, &p);
            assert!(code.contains("https://api.example.com/users"), "{lang:?}");
            assert!(code.contains("Bearer t0k"), "{lang:?}");
            assert!(code.contains("it") && code.contains("X-Note"), "{lang:?}");
            assert!(code.contains("Ann"), "{lang:?}");
            assert!(code.to_uppercase().contains("POST"), "{lang:?}");
        }
        assert!(generate(Lang::Go, &p).contains("\treq.Header.Add(\"X-Note\", \"it's\")\n"));
        assert!(generate(Lang::Rust, &p).contains(".body(\"{\\\"name\\\": \\\"Ann\\\"}\")"));
        assert!(generate(Lang::Php, &p).contains("'X-Note: it\\'s',"));
        assert!(generate(Lang::Axios, &p).contains("  data: {\n    \"name\": \"Ann\"\n  },\n"));
        let java = generate(Lang::Java, &p);
        assert!(
            java.contains("RequestBody.create(\"{\\\"name\\\": \\\"Ann\\\"}\", MediaType.parse(\"application/json\"))")
        );
        // .NET keeps Content-Type on the body.
        let cs = generate(Lang::CSharp, &p);
        assert!(!cs.contains("request.Headers.TryAddWithoutValidation(\"Content-Type\""));
        assert!(
            cs.contains("request.Content.Headers.TryAddWithoutValidation(\"Content-Type\", \"application/json\");")
        );
    }

    #[test]
    fn the_newer_languages_quote_their_own_way() {
        let mut request = json_post();
        request.headers.push(Kv::new("X-Price", "$5"));
        let p = parts(&request);
        let kt = generate(Lang::Kotlin, &p);
        assert!(kt.contains(r#".addHeader("X-Price", "\$5")"#), "{kt}");
        assert!(kt.contains(r#".toRequestBody("application/json".toMediaType())"#), "{kt}");
        let swift = generate(Lang::Swift, &p);
        assert!(swift.contains("request.httpMethod = \"POST\"\n"), "{swift}");
        assert!(swift.contains(r#"request.httpBody = Data("{\"name\": \"Ann\"}".utf8)"#), "{swift}");
        let rb = generate(Lang::Ruby, &p);
        assert!(rb.contains("request = Net::HTTP::Post.new(uri)\n"), "{rb}");
        assert!(rb.contains(r"request.add_field('X-Note', 'it\'s')"), "{rb}");
        let ps = generate(Lang::PowerShell, &p);
        assert!(ps.contains("        'X-Note' = 'it''s'\n"), "{ps}");
        assert!(ps.contains("    ContentType = 'application/json'\n") && !ps.contains("'Content-Type'"), "{ps}");
        let dart = generate(Lang::Dart, &p);
        assert!(dart.contains(r#"request.headers["X-Price"] = "\$5";"#), "{dart}");
        assert!(dart.starts_with("import 'package:http/http.dart' as http;\n"), "{dart}");

        request.follow_redirects = Some(false);
        request.timeout_ms = 2500;
        request.verify_tls = Some(false);
        let p = parts(&request);
        let kt = generate(Lang::Kotlin, &p);
        assert!(kt.contains(".followRedirects(false)") && kt.contains(".callTimeout(2500, TimeUnit.MILLISECONDS)"));
        assert!(generate(Lang::Swift, &p).contains("delegate: NoRedirects()"));
        let rb = generate(Lang::Ruby, &p);
        assert!(rb.contains("http.read_timeout = 2.5") && rb.contains("VERIFY_NONE") && !rb.contains("location"));
        let ps = generate(Lang::PowerShell, &p);
        assert!(ps.contains("MaximumRedirection = 0") && ps.contains("TimeoutSec = 3"), "{ps}");
        assert!(ps.contains("SkipCertificateCheck = $true"), "{ps}");
        let dart = generate(Lang::Dart, &p);
        assert!(dart.contains("request.followRedirects = false;") && dart.contains("badCertificateCallback"));
        assert!(dart.contains(".timeout(const Duration(milliseconds: 2500))"));
    }

    #[test]
    fn the_newer_languages_send_forms_and_digest() {
        let file = StoredFile {
            name: "me.png".into(),
            mime_type: "image/png".into(),
            path: Some("/tmp/me.png".into()),
            ..StoredFile::default()
        };
        let mut request = ApiRequest {
            method: HttpMethod::Post,
            url: "http://x.test/up".into(),
            body_type: BodyType::FormData,
            auth: Auth {
                kind: AuthType::Digest,
                username: Some("ann".into()),
                password: Some("pw".into()),
                ..Auth::default()
            },
            ..ApiRequest::default()
        };
        request.body_drafts.form_data = vec![
            FormDataRow { key: "note".into(), value: "hi".into(), ..FormDataRow::default() },
            FormDataRow { key: "pic".into(), kind: FormDataKind::File, files: vec![file], ..FormDataRow::default() },
        ];
        let p = parts(&request);
        let ps = generate(Lang::PowerShell, &p);
        assert!(ps.contains("        'pic' = Get-Item -LiteralPath '/tmp/me.png'\n"), "{ps}");
        assert!(ps.contains("Credential = $credential") && ps.contains("AllowUnencryptedAuthentication"), "{ps}");
        let rb = generate(Lang::Ruby, &p);
        assert!(rb.starts_with("# This request uses Digest auth"), "{rb}");
        assert!(
            rb.contains("  ['pic', File.open('/tmp/me.png'), { filename: 'me.png', content_type: 'image/png' }],"),
            "{rb}"
        );
        let kt = generate(Lang::Kotlin, &p);
        assert!(kt.starts_with("// This request uses Digest auth"));
        assert!(
            kt.contains(
                r#".addFormDataPart("pic", "me.png", File("/tmp/me.png").asRequestBody("image/png".toMediaType()))"#
            ),
            "{kt}"
        );
        let swift = generate(Lang::Swift, &p);
        assert!(swift.contains(r#"filename=\"me.png\"\r\nContent-Type: image/png"#), "{swift}");
        let dart = generate(Lang::Dart, &p);
        assert!(dart.contains(r#"http.MultipartRequest("POST""#), "{dart}");
        assert!(dart.contains("import 'package:http_parser/http_parser.dart';"));
        assert!(dart.contains(r#"contentType: MediaType.parse("image/png")"#));
    }

    #[test]
    fn redirects_and_timeouts_carry_over() {
        let mut request = json_post();
        request.follow_redirects = Some(false);
        request.timeout_ms = 2500;
        let p = parts(&request);
        assert!(generate(Lang::Go, &p).contains("\t\tTimeout:       2500 * time.Millisecond,\n"));
        assert!(generate(Lang::Go, &p).contains("http.ErrUseLastResponse"));
        assert!(generate(Lang::Rust, &p).contains("Policy::none()"));
        assert!(generate(Lang::Java, &p).contains(".followRedirects(false)"));
        assert!(generate(Lang::CSharp, &p).contains("AllowAutoRedirect = false"));
        assert!(generate(Lang::Axios, &p).contains("maxRedirects: 0"));
        let php = generate(Lang::Php, &p);
        assert!(php.contains("CURLOPT_TIMEOUT_MS => 2500") && !php.contains("FOLLOWLOCATION"));
    }

    #[test]
    fn an_unchecked_certificate_carries_over() {
        let mut request = json_post();
        let p = parts(&request);
        assert!(!generate(Lang::Curl, &p).contains("-k"));
        assert!(!generate(Lang::Python, &p).contains("verify="));
        request.verify_tls = Some(false);
        let p = parts(&request);
        assert!(generate(Lang::Curl, &p).contains("\\\n  -k \\\n"));
        assert!(generate(Lang::Python, &p).contains("    verify=False,\n"));
        assert!(generate(Lang::Rust, &p).contains(".danger_accept_invalid_certs(true)"));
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
