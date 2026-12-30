//! Turns a saved request into exactly what goes on the wire: defaults
//! inherited, variables filled, auth applied, query appended, body serialized.

use std::collections::BTreeSet;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;

use crate::aws_sigv4;
use crate::inherit::{Ancestors, apply_defaults};
use crate::jwt;
use crate::model::{
    ApiKeyLocation, ApiRequest, AuthType, AwsSigV4, BodyDrafts, BodyType, Environment, FormDataKind, HttpMethod,
    HttpVersion, JwtAuth, Kv, StoredFile, Workspace, now_ms,
};
use crate::template::{VarMap, missing_host_variables, normalize_url, resolve, var_map};

/// A request ready to hand to the HTTP client.
#[derive(Debug, Clone, PartialEq)]
pub struct Prepared {
    pub method: HttpMethod,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub follow_redirects: bool,
    /// `false` accepts any server certificate.
    pub verify_tls: bool,
    pub timeout_ms: u64,
    pub http_version: HttpVersion,
    /// The username and password for HTTP Digest, answered once the server
    /// sends its challenge.
    pub digest: Option<(String, String)>,
    /// Variables referenced but not defined anywhere; each became "".
    pub unresolved: Vec<String>,
    /// The unresolved ones that left the URL without a host.
    pub missing_host: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PrepareError {
    /// A file attached to the body couldn't be read.
    File { name: String, reason: String },
    /// The auth couldn't be applied, e.g. a signature without its keys.
    Auth(String),
}

impl std::fmt::Display for PrepareError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::File { name, reason } => write!(f, "Couldn't read the attached file \"{name}\": {reason}"),
            Self::Auth(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for PrepareError {}

/// Variable precedence, lowest first: workspace globals, collection, folders
/// outer to inner, the active environment.
pub fn variables(workspace: Option<&Workspace>, ancestors: &Ancestors, environment: Option<&Environment>) -> VarMap {
    let inherited = ancestors.variables();
    let globals = workspace.map(|w| w.globals.as_slice()).unwrap_or_default();
    let env = environment.map(|e| e.variables.as_slice()).unwrap_or_default();
    let mut vars = var_map([globals, inherited.as_slice(), env]);
    vars.insert(crate::template::ITERATION.to_string(), "1".to_string());
    crate::secret_ref::fill(&mut vars);
    vars
}

/// Sets a header, replacing any with the same name in another case.
pub fn set_header(headers: &mut Vec<(String, String)>, key: &str, value: String) {
    headers.retain(|(k, _)| !k.eq_ignore_ascii_case(key));
    headers.push((key.to_owned(), value));
}

fn resolve_rows(rows: &[Kv], vars: &VarMap, misses: &mut BTreeSet<String>) -> Vec<(String, String)> {
    rows.iter()
        .filter(|kv| kv.enabled && !kv.key.trim().is_empty())
        .map(|kv| (resolve(&kv.key, vars, misses), resolve(&kv.value, vars, misses)))
        .collect()
}

pub fn prepare(
    request: &ApiRequest,
    ancestors: &Ancestors,
    workspace: Option<&Workspace>,
    environment: Option<&Environment>,
) -> Result<Prepared, PrepareError> {
    let vars = variables(workspace, ancestors, environment);
    prepare_with(request, ancestors, &vars, now_ms())
}

/// `now` decides whether a cached OAuth token has expired.
pub fn prepare_with(
    request: &ApiRequest,
    ancestors: &Ancestors,
    vars: &VarMap,
    now: i64,
) -> Result<Prepared, PrepareError> {
    let parts = resolve_parts(request, ancestors, vars, now);
    if let Some(error) = parts.auth_error {
        return Err(PrepareError::Auth(error));
    }
    let mut headers = parts.headers;
    let body = serialize_body(parts.body_type, &parts.drafts)?;
    if let Some(body) = &body {
        let has_type = headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
        if parts.body_type == BodyType::FormData {
            // The boundary is ours; a hand-written multipart type can't match it.
            headers.retain(|(k, _)| !k.eq_ignore_ascii_case("content-type"));
            headers.push(("Content-Type".into(), body.content_type.clone()));
        } else if !has_type && !body.content_type.is_empty() {
            headers.push(("Content-Type".into(), body.content_type.clone()));
        }
    }
    let body = body.map(|b| b.bytes);
    if let Some(aws) = &parts.aws {
        let bytes = body.as_deref().unwrap_or_default();
        aws_sigv4::sign(aws, parts.method.as_str(), &parts.url, &mut headers, bytes, now)
            .map_err(PrepareError::Auth)?;
    }
    Ok(Prepared {
        method: parts.method,
        url: parts.url,
        headers,
        body,
        follow_redirects: parts.follow_redirects,
        verify_tls: parts.verify_tls,
        timeout_ms: parts.timeout_ms,
        http_version: parts.http_version,
        digest: parts.digest,
        unresolved: parts.unresolved,
        missing_host: parts.missing_host,
    })
}

/// A request with defaults inherited, variables filled and auth applied, its
/// body still in drafts: what [`prepare_with`] serializes and what code
/// snippets are written from.
#[derive(Debug, Clone, PartialEq)]
pub struct Parts {
    pub method: HttpMethod,
    pub url: String,
    /// Without the body's automatic Content-Type.
    pub headers: Vec<(String, String)>,
    /// `None` when the method can't carry the body.
    pub body_type: BodyType,
    pub drafts: BodyDrafts,
    pub follow_redirects: bool,
    pub verify_tls: bool,
    pub timeout_ms: u64,
    pub http_version: HttpVersion,
    pub digest: Option<(String, String)>,
    /// Signed by [`prepare_with`] once the body is serialized.
    pub aws: Option<AwsSigV4>,
    /// Why the auth couldn't be applied, e.g. a JWT that couldn't be signed.
    pub auth_error: Option<String>,
    pub unresolved: Vec<String>,
    pub missing_host: Vec<String>,
}

pub fn resolve_parts(request: &ApiRequest, ancestors: &Ancestors, vars: &VarMap, now: i64) -> Parts {
    let request = apply_defaults(request, ancestors);
    let mut misses = BTreeSet::new();
    let mut query = resolve_rows(&request.query_params, vars, &mut misses);
    let mut headers: Vec<(String, String)> = Vec::new();
    for (k, v) in resolve_rows(&request.headers, vars, &mut misses) {
        set_header(&mut headers, &k, v);
    }

    let auth = &request.auth;
    let mut digest = None;
    let mut aws = None;
    let mut auth_error = None;
    let field = |v: &Option<String>, misses: &mut BTreeSet<String>| resolve(v.as_deref().unwrap_or(""), vars, misses);
    match auth.kind {
        AuthType::Basic => {
            let user = field(&auth.username, &mut misses);
            let pass = field(&auth.password, &mut misses);
            if !user.is_empty() || !pass.is_empty() {
                set_header(&mut headers, "Authorization", format!("Basic {}", B64.encode(format!("{user}:{pass}"))));
            }
        }
        AuthType::Digest => {
            let user = field(&auth.username, &mut misses);
            let pass = field(&auth.password, &mut misses);
            if !user.is_empty() || !pass.is_empty() {
                digest = Some((user, pass));
            }
        }
        AuthType::AwsSigV4 => {
            let a = auth.aws.clone().unwrap_or_default();
            let mut get = |v: &str| resolve(v, vars, &mut misses);
            aws = Some(AwsSigV4 {
                access_key: get(&a.access_key),
                secret_key: get(&a.secret_key),
                region: get(&a.region),
                service: get(&a.service),
                session_token: a.session_token.as_deref().map(&mut get),
            });
        }
        AuthType::Bearer => {
            let token = field(&auth.token, &mut misses);
            if !token.is_empty() {
                set_header(&mut headers, "Authorization", format!("Bearer {token}"));
            }
        }
        AuthType::ApiKey => {
            let key = field(&auth.key, &mut misses);
            let value = field(&auth.value, &mut misses);
            if !key.is_empty() {
                if auth.add_to == Some(ApiKeyLocation::Query) {
                    query.push((key, value));
                } else {
                    set_header(&mut headers, &key, value);
                }
            }
        }
        AuthType::Oauth2 => {
            if let Some(token) = auth.oauth2.as_ref().and_then(|o| o.cached_token.as_ref())
                && token.expires_at.is_none_or(|at| at > now)
            {
                set_header(&mut headers, "Authorization", format!("{} {}", token.token_type, token.access_token));
            }
        }
        AuthType::Jwt => {
            let j = auth.jwt.clone().unwrap_or_default();
            let mut get = |v: &str| resolve(v, vars, &mut misses);
            let filled = JwtAuth {
                secret: get(&j.secret),
                payload: get(&j.payload),
                header: get(&j.header),
                name: get(&j.name),
                prefix: get(&j.prefix),
                ..j
            };
            match jwt::sign(&filled, now.div_euclid(1000)) {
                Ok(token) => {
                    let name = filled.name.trim();
                    if filled.add_to == ApiKeyLocation::Query {
                        query.push((if name.is_empty() { "token" } else { name }.to_owned(), token));
                    } else {
                        let prefix = filled.prefix.trim();
                        let value = if prefix.is_empty() { token } else { format!("{prefix} {token}") };
                        set_header(&mut headers, if name.is_empty() { "Authorization" } else { name }, value);
                    }
                }
                Err(error) => auth_error = Some(error),
            }
        }
        AuthType::Inherit | AuthType::None => {}
    }

    // Normalize after substitution: "{{BASE_URL}}/todos" only has a scheme
    // once BASE_URL is filled in.
    let template_url = request.url.trim();
    let base = normalize_url(&resolve(template_url, vars, &mut misses));
    let url = if query.is_empty() {
        base.clone()
    } else {
        let encoded = form_urlencoded::Serializer::new(String::new()).extend_pairs(&query).finish();
        format!("{base}{}{encoded}", if base.contains('?') { '&' } else { '?' })
    };

    // A GET's body is not sent, but its variables still count.
    let drafts = resolve_drafts(&request.body_drafts, vars, &mut misses);
    let body_type = if request.method.allows_body() { request.body_type } else { BodyType::None };

    let missing_host = missing_host_variables(template_url, &base, &misses);
    Parts {
        method: request.method,
        url,
        headers,
        body_type,
        drafts,
        follow_redirects: request.follows_redirects(),
        verify_tls: request.verifies_tls(),
        timeout_ms: request.timeout_ms,
        http_version: request.http_version,
        digest,
        aws,
        auth_error,
        unresolved: misses.into_iter().collect(),
        missing_host,
    }
}

fn resolve_drafts(drafts: &BodyDrafts, vars: &VarMap, misses: &mut BTreeSet<String>) -> BodyDrafts {
    let mut out = drafts.clone();
    out.json = resolve(&drafts.json, vars, misses);
    out.raw = resolve(&drafts.raw, vars, misses);
    out.xml = resolve(&drafts.xml, vars, misses);
    for row in &mut out.url_encoded {
        row.key = resolve(&row.key, vars, misses);
        row.value = resolve(&row.value, vars, misses);
    }
    for row in &mut out.form_data {
        row.key = resolve(&row.key, vars, misses);
        row.value = resolve(&row.value, vars, misses);
    }
    out.graphql.query = resolve(&drafts.graphql.query, vars, misses);
    out.graphql.variables = resolve(&drafts.graphql.variables, vars, misses);
    out.graphql.operation_name = resolve(&drafts.graphql.operation_name, vars, misses);
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct SerializedBody {
    pub bytes: Vec<u8>,
    /// Empty when the body type implies none.
    pub content_type: String,
}

fn file_bytes(file: &StoredFile) -> Result<Vec<u8>, PrepareError> {
    let fail = |reason: String| PrepareError::File { name: file.name.clone(), reason };
    if let Some(path) = &file.path {
        return std::fs::read(path).map_err(|e| fail(e.to_string()));
    }
    match &file.blob_data {
        Some(data) => B64.decode(data).map_err(|e| fail(e.to_string())),
        None => Err(fail("its content wasn't saved".into())),
    }
}

/// The GraphQL POST body. Variables that aren't valid JSON go as a string,
/// so the server's error names the problem.
pub fn graphql_payload(drafts: &BodyDrafts) -> String {
    let raw = drafts.graphql.variables.trim();
    let variables = if raw.is_empty() {
        serde_json::json!({})
    } else {
        serde_json::from_str(raw).unwrap_or_else(|_| serde_json::Value::String(raw.to_owned()))
    };
    let mut payload = serde_json::json!({ "query": drafts.graphql.query, "variables": variables });
    if !drafts.graphql.operation_name.is_empty() {
        payload["operationName"] = drafts.graphql.operation_name.clone().into();
    }
    serde_json::to_string_pretty(&payload).unwrap_or_default()
}

pub fn serialize_body(body_type: BodyType, drafts: &BodyDrafts) -> Result<Option<SerializedBody>, PrepareError> {
    let text = |s: &str| {
        Some(SerializedBody {
            bytes: s.as_bytes().to_vec(),
            content_type: body_type.auto_content_type().unwrap_or_default().to_owned(),
        })
    };
    Ok(match body_type {
        BodyType::None => None,
        BodyType::Json => text(&drafts.json),
        BodyType::Raw => text(&drafts.raw),
        BodyType::Xml => text(&drafts.xml),
        BodyType::Graphql => text(&graphql_payload(drafts)),
        BodyType::UrlEncoded => {
            let rows = drafts.url_encoded.iter().filter(|r| r.enabled && !r.key.trim().is_empty());
            let encoded = form_urlencoded::Serializer::new(String::new())
                .extend_pairs(rows.map(|r| (r.key.as_str(), r.value.as_str())))
                .finish();
            text(&encoded)
        }
        BodyType::Binary => match &drafts.binary.file {
            Some(file) => Some(SerializedBody {
                bytes: file_bytes(file)?,
                content_type: if file.mime_type.is_empty() {
                    "application/octet-stream".into()
                } else {
                    file.mime_type.clone()
                },
            }),
            None => None,
        },
        BodyType::FormData => {
            let boundary = format!("----ReqloBoundary{}", uuid::Uuid::new_v4().simple());
            let mut out = Vec::new();
            for row in drafts.form_data.iter().filter(|r| r.enabled && !r.key.trim().is_empty()) {
                let name = quote(&row.key);
                match row.kind {
                    FormDataKind::Text => {
                        out.extend_from_slice(
                            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n")
                                .as_bytes(),
                        );
                        out.extend_from_slice(row.value.as_bytes());
                        out.extend_from_slice(b"\r\n");
                    }
                    FormDataKind::File => {
                        for file in &row.files {
                            let mime = row
                                .content_type
                                .clone()
                                .filter(|t| !t.is_empty())
                                .or_else(|| (!file.mime_type.is_empty()).then(|| file.mime_type.clone()))
                                .unwrap_or_else(|| "application/octet-stream".into());
                            out.extend_from_slice(
                                format!(
                                    "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{}\"\r\nContent-Type: {mime}\r\n\r\n",
                                    quote(&file.name)
                                )
                                .as_bytes(),
                            );
                            out.extend_from_slice(&file_bytes(file)?);
                            out.extend_from_slice(b"\r\n");
                        }
                    }
                }
            }
            out.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
            Some(SerializedBody { bytes: out, content_type: format!("multipart/form-data; boundary={boundary}") })
        }
    })
}

/// Escapes a multipart name the way browsers do (WHATWG): quotes and line
/// breaks percent-encoded.
fn quote(name: &str) -> String {
    name.replace('"', "%22").replace('\r', "%0D").replace('\n', "%0A")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Auth, Collection, FormDataRow, OAuth2CachedToken, OAuth2Config, RequestDefaults};

    fn vars(pairs: &[(&str, &str)]) -> VarMap {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn header<'a>(p: &'a Prepared, name: &str) -> Option<&'a str> {
        p.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    #[test]
    fn fills_url_query_and_headers() {
        let req = ApiRequest {
            url: "{{host}}/users/{{id}}?a=1".into(),
            query_params: vec![Kv::new("q", "{{term}} & more"), Kv::new("", "skipped")],
            headers: vec![Kv::new("X-Env", "{{env}}")],
            ..ApiRequest::default()
        };
        let p = prepare_with(
            &req,
            &Ancestors::default(),
            &vars(&[("host", "api.example.com"), ("id", "7"), ("term", "a b")]),
            0,
        )
        .unwrap();
        assert_eq!(p.url, "https://api.example.com/users/7?a=1&q=a+b+%26+more");
        assert_eq!(header(&p, "x-env"), Some(""));
        assert_eq!(p.unresolved, ["env"]);
        assert!(p.missing_host.is_empty());
        assert!(p.body.is_none());
    }

    #[test]
    fn flags_a_missing_base_url() {
        let req = ApiRequest { url: "{{baseUrl}}/todos".into(), ..ApiRequest::default() };
        let p = prepare_with(&req, &Ancestors::default(), &VarMap::new(), 0).unwrap();
        assert_eq!(p.url, "/todos");
        assert_eq!(p.missing_host, ["baseUrl"]);
    }

    #[test]
    fn applies_each_auth_kind() {
        let base = ApiRequest { url: "https://x.io".into(), ..ApiRequest::default() };
        let v = vars(&[("pw", "pässword")]);
        let basic = ApiRequest {
            auth: Auth { username: Some("me".into()), password: Some("{{pw}}".into()), ..Auth::of(AuthType::Basic) },
            ..base.clone()
        };
        let p = prepare_with(&basic, &Ancestors::default(), &v, 0).unwrap();
        assert_eq!(header(&p, "authorization").unwrap(), format!("Basic {}", B64.encode("me:pässword".as_bytes())));

        let key = ApiRequest {
            auth: Auth {
                key: Some("api_key".into()),
                value: Some("s3".into()),
                add_to: Some(ApiKeyLocation::Query),
                ..Auth::of(AuthType::ApiKey)
            },
            ..base.clone()
        };
        assert_eq!(prepare_with(&key, &Ancestors::default(), &v, 0).unwrap().url, "https://x.io?api_key=s3");

        let token = |expires_at| ApiRequest {
            auth: Auth {
                oauth2: Some(OAuth2Config {
                    cached_token: Some(OAuth2CachedToken {
                        access_token: "t".into(),
                        token_type: "Bearer".into(),
                        expires_at,
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Auth::of(AuthType::Oauth2)
            },
            ..base.clone()
        };
        assert_eq!(
            header(&prepare_with(&token(Some(100)), &Ancestors::default(), &v, 50).unwrap(), "authorization"),
            Some("Bearer t")
        );
        assert_eq!(
            header(&prepare_with(&token(Some(100)), &Ancestors::default(), &v, 100).unwrap(), "authorization"),
            None
        );
        assert_eq!(
            header(&prepare_with(&token(None), &Ancestors::default(), &v, 9e15 as i64).unwrap(), "authorization"),
            Some("Bearer t")
        );
    }

    #[test]
    fn signs_a_jwt_with_variables_when_sending() {
        let jwt = |j: JwtAuth| ApiRequest {
            url: "https://x.io".into(),
            auth: Auth { jwt: Some(j), ..Auth::of(AuthType::Jwt) },
            ..ApiRequest::default()
        };
        let v = vars(&[("key", "your-256-bit-secret"), ("user", "1234567890")]);
        let p = prepare_with(
            &jwt(JwtAuth {
                secret: "{{key}}".into(),
                payload: r#"{"sub":"{{user}}","name":"John Doe","iat":1516239022}"#.into(),
                ..JwtAuth::default()
            }),
            &Ancestors::default(),
            &v,
            1_700_000_000_000,
        )
        .unwrap();
        assert_eq!(
            header(&p, "authorization"),
            Some(
                "Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.\
                 eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4gRG9lIiwiaWF0IjoxNTE2MjM5MDIyfQ.\
                 SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c"
            )
        );

        let q = jwt(JwtAuth {
            secret: "k".into(),
            add_to: ApiKeyLocation::Query,
            name: "access_token".into(),
            ..JwtAuth::default()
        });
        assert!(
            prepare_with(&q, &Ancestors::default(), &v, 0).unwrap().url.starts_with("https://x.io?access_token=eyJ")
        );

        let custom =
            jwt(JwtAuth { secret: "k".into(), name: "X-Token".into(), prefix: "".into(), ..JwtAuth::default() });
        let p = prepare_with(&custom, &Ancestors::default(), &v, 0).unwrap();
        assert!(header(&p, "x-token").unwrap().starts_with("eyJ"));
        assert_eq!(header(&p, "authorization"), None);

        let broken = jwt(JwtAuth { secret: "k".into(), payload: "{oops".into(), ..JwtAuth::default() });
        let Err(PrepareError::Auth(why)) = prepare_with(&broken, &Ancestors::default(), &v, 0) else { panic!() };
        assert!(why.contains("isn't valid JSON"), "{why}");
    }

    #[test]
    fn inherits_collection_auth_and_headers() {
        let anc = Ancestors {
            collection: Some(Collection {
                defaults: RequestDefaults {
                    auth: Auth { token: Some("{{tok}}".into()), ..Auth::of(AuthType::Bearer) },
                    headers: vec![Kv::new("X-Team", "core")],
                    variables: vec![Kv::new("tok", "col-token")],
                    ..RequestDefaults::default()
                },
                ..Collection::default()
            }),
            folders: vec![],
        };
        let req = ApiRequest { url: "https://x.io".into(), ..ApiRequest::default() };
        let p = prepare_with(&req, &anc, &var_map([anc.variables().as_slice()]), 0).unwrap();
        assert_eq!(header(&p, "authorization"), Some("Bearer col-token"));
        assert_eq!(header(&p, "x-team"), Some("core"));
    }

    #[test]
    fn json_body_gets_a_content_type_unless_one_is_set() {
        let mut req = ApiRequest {
            method: HttpMethod::Post,
            url: "https://x.io".into(),
            body_type: BodyType::Json,
            ..ApiRequest::default()
        };
        req.body_drafts.json = r#"{"id":"{{id}}"}"#.into();
        let p = prepare_with(&req, &Ancestors::default(), &vars(&[("id", "9")]), 0).unwrap();
        assert_eq!(p.body.as_deref(), Some(br#"{"id":"9"}"#.as_slice()));
        assert_eq!(header(&p, "content-type"), Some("application/json"));

        req.headers = vec![Kv::new("content-type", "application/vnd.api+json")];
        let p = prepare_with(&req, &Ancestors::default(), &VarMap::new(), 0).unwrap();
        assert_eq!(header(&p, "content-type"), Some("application/vnd.api+json"));
        assert_eq!(p.headers.len(), 1);
    }

    #[test]
    fn get_sends_no_body() {
        let mut req = ApiRequest { url: "https://x.io".into(), body_type: BodyType::Json, ..ApiRequest::default() };
        req.body_drafts.json = "{{x}}".into();
        let p = prepare_with(&req, &Ancestors::default(), &VarMap::new(), 0).unwrap();
        assert!(p.body.is_none());
        assert_eq!(header(&p, "content-type"), None);
        assert_eq!(p.unresolved, ["x"]);
    }

    #[test]
    fn multipart_replaces_a_hand_written_type() {
        let mut req = ApiRequest {
            method: HttpMethod::Post,
            url: "https://x.io".into(),
            body_type: BodyType::FormData,
            headers: vec![Kv::new("Content-Type", "multipart/form-data; boundary=stale")],
            ..ApiRequest::default()
        };
        req.body_drafts.form_data = vec![
            FormDataRow { key: "name".into(), value: "Ann".into(), ..FormDataRow::default() },
            FormDataRow {
                key: "doc".into(),
                kind: FormDataKind::File,
                files: vec![StoredFile {
                    name: "a.txt".into(),
                    mime_type: "text/plain".into(),
                    blob_data: Some(B64.encode("hi")),
                    ..Default::default()
                }],
                ..FormDataRow::default()
            },
        ];
        let p = prepare_with(&req, &Ancestors::default(), &VarMap::new(), 0).unwrap();
        let ct = header(&p, "content-type").unwrap();
        let boundary = ct.strip_prefix("multipart/form-data; boundary=").unwrap();
        let body = String::from_utf8(p.body.clone().unwrap()).unwrap();
        assert!(body.contains("name=\"name\"\r\n\r\nAnn\r\n"));
        assert!(body.contains("filename=\"a.txt\"\r\nContent-Type: text/plain\r\n\r\nhi\r\n"));
        assert!(body.ends_with(&format!("--{boundary}--\r\n")));
        assert_eq!(p.headers.len(), 1);
    }

    #[test]
    fn urlencoded_and_graphql() {
        let mut d = BodyDrafts { url_encoded: vec![Kv::new("a b", "c&d"), Kv::new("", "x")], ..Default::default() };
        assert_eq!(serialize_body(BodyType::UrlEncoded, &d).unwrap().unwrap().bytes, b"a+b=c%26d");
        d.graphql.query = "{ me { id } }".into();
        d.graphql.variables = "not json".into();
        let v: serde_json::Value = serde_json::from_str(&graphql_payload(&d)).unwrap();
        assert_eq!(v["variables"], "not json");
        assert!(v.get("operationName").is_none());
    }
}
