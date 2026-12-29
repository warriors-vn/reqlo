//! Reqlo's data, in the same JSON shape as the `reqlo.workspace` /
//! `reqlo.collection` export files, so an export reads straight back in.
//!
//! Every field has a default: exports from older versions, and rows written
//! before a field existed, parse instead of failing the whole file.

use serde::{Deserialize, Serialize};

/// Epoch milliseconds, as every timestamp is stored.
pub type Millis = i64;

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub fn now_ms() -> Millis {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as Millis).unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum HttpMethod {
    #[default]
    #[serde(rename = "GET")]
    Get,
    #[serde(rename = "POST")]
    Post,
    #[serde(rename = "PUT")]
    Put,
    #[serde(rename = "PATCH")]
    Patch,
    #[serde(rename = "DELETE")]
    Delete,
    #[serde(rename = "HEAD")]
    Head,
    #[serde(rename = "OPTIONS")]
    Options,
}

impl HttpMethod {
    pub const ALL: [HttpMethod; 7] =
        [Self::Get, Self::Post, Self::Put, Self::Patch, Self::Delete, Self::Head, Self::Options];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
            Self::Head => "HEAD",
            Self::Options => "OPTIONS",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.as_str().eq_ignore_ascii_case(text.trim()))
    }

    /// GET and HEAD never carry a body.
    pub fn allows_body(self) -> bool {
        !matches!(self, Self::Get | Self::Head)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BodyType {
    #[default]
    None,
    Json,
    Raw,
    Xml,
    FormData,
    #[serde(rename = "x-www-form-urlencoded")]
    UrlEncoded,
    Binary,
    Graphql,
}

impl BodyType {
    pub const ALL: [BodyType; 8] =
        [Self::None, Self::Json, Self::Raw, Self::Xml, Self::FormData, Self::UrlEncoded, Self::Binary, Self::Graphql];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Json => "JSON",
            Self::Raw => "Text",
            Self::Xml => "XML",
            Self::FormData => "Form data",
            Self::UrlEncoded => "URL encoded",
            Self::Binary => "Binary",
            Self::Graphql => "GraphQL",
        }
    }

    /// The Content-Type sent when the request doesn't set one.
    pub fn auto_content_type(self) -> Option<&'static str> {
        match self {
            Self::Json | Self::Graphql => Some("application/json"),
            Self::Raw => Some("text/plain"),
            Self::Xml => Some("application/xml"),
            Self::UrlEncoded => Some("application/x-www-form-urlencoded"),
            Self::None | Self::FormData | Self::Binary => None,
        }
    }
}

/// One header, query param or variable row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Kv {
    pub id: String,
    pub key: String,
    pub value: String,
    pub enabled: bool,
    /// Masked in the editor and blanked out of exports.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secret: Option<bool>,
}

impl Default for Kv {
    fn default() -> Self {
        Self { id: new_id(), key: String::new(), value: String::new(), enabled: true, secret: None }
    }
}

impl Kv {
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self { key: key.into(), value: value.into(), ..Self::default() }
    }

    pub fn is_secret(&self) -> bool {
        self.secret.unwrap_or(false)
    }
}

/// A file attached to a request body: its bytes carried inline (as exports
/// carry them, in `blobData`) or a path to a file on disk.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StoredFile {
    pub id: String,
    pub name: String,
    pub size: u64,
    #[serde(rename = "type")]
    pub mime_type: String,
    pub last_modified: Millis,
    /// Base64 of the content.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blob_data: Option<String>,
    /// Desktop only: read from here at send time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FormDataKind {
    #[default]
    Text,
    File,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FormDataRow {
    pub id: String,
    pub key: String,
    pub enabled: bool,
    pub kind: FormDataKind,
    pub value: String,
    pub files: Vec<StoredFile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
}

impl Default for FormDataRow {
    fn default() -> Self {
        Self {
            id: new_id(),
            key: String::new(),
            enabled: true,
            kind: FormDataKind::Text,
            value: String::new(),
            files: Vec::new(),
            content_type: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BinaryBody {
    pub file: Option<StoredFile>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GraphqlBody {
    pub query: String,
    pub variables: String,
    pub operation_name: String,
}

/// Every body type's draft, kept side by side so switching type never loses
/// what was typed under another.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BodyDrafts {
    pub json: String,
    pub raw: String,
    pub xml: String,
    pub form_data: Vec<FormDataRow>,
    pub url_encoded: Vec<Kv>,
    pub binary: BinaryBody,
    pub graphql: GraphqlBody,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AuthType {
    /// Take the nearest folder's or the collection's auth.
    #[default]
    Inherit,
    /// Explicitly unauthenticated; no ancestor can override it.
    None,
    Basic,
    Bearer,
    ApiKey,
    Oauth2,
    /// HTTP Digest: the username and password answer the server's challenge.
    Digest,
    /// AWS Signature Version 4.
    #[serde(rename = "aws-sigv4")]
    AwsSigV4,
}

impl AuthType {
    pub const ALL: [AuthType; 8] = [
        Self::Inherit,
        Self::None,
        Self::Basic,
        Self::Digest,
        Self::Bearer,
        Self::ApiKey,
        Self::Oauth2,
        Self::AwsSigV4,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Inherit => "Inherit",
            Self::None => "No auth",
            Self::Basic => "Basic",
            Self::Digest => "Digest",
            Self::AwsSigV4 => "AWS Signature",
            Self::Bearer => "Bearer token",
            Self::ApiKey => "API key",
            Self::Oauth2 => "OAuth 2.0",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApiKeyLocation {
    #[default]
    Header,
    Query,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OAuth2GrantType {
    AuthorizationCode,
    #[default]
    ClientCredentials,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OAuth2CachedToken {
    pub access_token: String,
    pub token_type: String,
    pub expires_at: Option<Millis>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    pub environment_id: Option<String>,
    pub fetched_at: Millis,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OAuth2Config {
    pub grant_type: OAuth2GrantType,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_url: Option<String>,
    pub token_url: String,
    pub client_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached_token: Option<OAuth2CachedToken>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Auth {
    #[serde(rename = "type")]
    pub kind: AuthType,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub add_to: Option<ApiKeyLocation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oauth2: Option<OAuth2Config>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aws: Option<AwsSigV4>,
}

/// The keys and scope an AWS Signature Version 4 is made with.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AwsSigV4 {
    pub access_key: String,
    pub secret_key: String,
    /// `us-east-1` when left empty.
    pub region: String,
    /// e.g. `s3`, `execute-api`, `dynamodb`.
    pub service: String,
    /// For temporary credentials.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_token: Option<String>,
}

impl Auth {
    pub fn of(kind: AuthType) -> Self {
        Self { kind, ..Self::default() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExtractRule {
    pub id: String,
    pub path: String,
    pub variable_name: String,
    pub enabled: bool,
}

impl Default for ExtractRule {
    fn default() -> Self {
        Self { id: new_id(), path: String::new(), variable_name: String::new(), enabled: true }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AssertionKind {
    #[default]
    Status,
    JsonBody,
    Header,
    ResponseTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AssertionOperator {
    #[default]
    Equals,
    NotEquals,
    Exists,
    Contains,
    LessThan,
    GreaterThan,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AssertionRule {
    pub id: String,
    pub enabled: bool,
    pub kind: AssertionKind,
    pub path: String,
    pub operator: AssertionOperator,
    pub expected: String,
}

impl Default for AssertionRule {
    fn default() -> Self {
        Self {
            id: new_id(),
            enabled: true,
            kind: AssertionKind::Status,
            path: String::new(),
            operator: AssertionOperator::Equals,
            expected: "200".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ScriptConfig {
    pub enabled: bool,
    pub source: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    #[default]
    Http,
    Websocket,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WsContentType {
    #[default]
    Text,
    Json,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WsMessageDraft {
    pub id: String,
    pub name: String,
    pub content_type: WsContentType,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WebSocketConfig {
    pub subprotocols: Vec<String>,
    pub message_drafts: Vec<WsMessageDraft>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MockConfig {
    pub enabled: bool,
    pub status: u16,
    pub content_type: String,
    pub body: String,
    pub delay_ms: u64,
}

impl Default for MockConfig {
    fn default() -> Self {
        Self { enabled: false, status: 200, content_type: "application/json".into(), body: String::new(), delay_ms: 0 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    /// Always part of variable resolution, whatever environment is active.
    pub globals: Vec<Kv>,
    pub created_at: Millis,
    pub updated_at: Millis,
}

impl Default for Workspace {
    fn default() -> Self {
        let now = now_ms();
        Self { id: new_id(), name: "My workspace".into(), globals: Vec::new(), created_at: now, updated_at: now }
    }
}

/// Configured once on a collection or folder, inherited by every request in
/// it. `auth.kind == None` here means "this level contributes no auth".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RequestDefaults {
    pub auth: Auth,
    pub headers: Vec<Kv>,
    pub query_params: Vec<Kv>,
    pub variables: Vec<Kv>,
}

impl Default for RequestDefaults {
    fn default() -> Self {
        Self { auth: Auth::of(AuthType::None), headers: Vec::new(), query_params: Vec::new(), variables: Vec::new() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Collection {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    pub position: f64,
    pub defaults: RequestDefaults,
    /// Notes in Markdown.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub docs: String,
    pub created_at: Millis,
}

impl Default for Collection {
    fn default() -> Self {
        Self {
            id: new_id(),
            workspace_id: String::new(),
            name: "New collection".into(),
            position: 0.0,
            defaults: RequestDefaults::default(),
            docs: String::new(),
            created_at: now_ms(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Folder {
    pub id: String,
    pub workspace_id: String,
    pub collection_id: String,
    pub parent_folder_id: Option<String>,
    pub name: String,
    pub position: f64,
    pub defaults: RequestDefaults,
    /// Notes in Markdown.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub docs: String,
    pub created_at: Millis,
}

impl Default for Folder {
    fn default() -> Self {
        Self {
            id: new_id(),
            workspace_id: String::new(),
            collection_id: String::new(),
            parent_folder_id: None,
            name: "New folder".into(),
            position: 0.0,
            defaults: RequestDefaults::default(),
            docs: String::new(),
            created_at: now_ms(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ApiRequest {
    pub id: String,
    pub workspace_id: String,
    pub collection_id: Option<String>,
    pub folder_id: Option<String>,
    pub position: f64,
    pub name: String,
    pub protocol: Protocol,
    pub method: HttpMethod,
    pub url: String,
    pub headers: Vec<Kv>,
    pub query_params: Vec<Kv>,
    /// Legacy single body string; `body_drafts` is what's sent.
    pub body: String,
    pub body_type: BodyType,
    pub body_drafts: BodyDrafts,
    pub websocket: WebSocketConfig,
    pub auth: Auth,
    pub extracts: Vec<ExtractRule>,
    pub assertions: Vec<AssertionRule>,
    pub mock: MockConfig,
    pub pre_request_script: ScriptConfig,
    pub post_response_script: ScriptConfig,
    /// 0 = no timeout.
    pub timeout_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub follow_redirects: Option<bool>,
    /// `Some(false)` accepts any certificate, for a server with a
    /// self-signed one; unset means checked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verify_tls: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub favorite: Option<bool>,
    /// Notes in Markdown.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub docs: String,
    pub created_at: Millis,
    pub updated_at: Millis,
}

impl Default for ApiRequest {
    fn default() -> Self {
        let now = now_ms();
        Self {
            id: new_id(),
            workspace_id: String::new(),
            collection_id: None,
            folder_id: None,
            position: 0.0,
            name: "New request".into(),
            protocol: Protocol::Http,
            method: HttpMethod::Get,
            url: String::new(),
            headers: Vec::new(),
            query_params: Vec::new(),
            body: String::new(),
            body_type: BodyType::None,
            body_drafts: BodyDrafts::default(),
            websocket: WebSocketConfig::default(),
            auth: Auth::default(),
            extracts: Vec::new(),
            assertions: Vec::new(),
            mock: MockConfig::default(),
            pre_request_script: ScriptConfig::default(),
            post_response_script: ScriptConfig::default(),
            timeout_ms: 0,
            follow_redirects: None,
            verify_tls: None,
            favorite: None,
            docs: String::new(),
            created_at: now,
            updated_at: now,
        }
    }
}

impl ApiRequest {
    pub fn follows_redirects(&self) -> bool {
        self.follow_redirects.unwrap_or(true)
    }

    pub fn verifies_tls(&self) -> bool {
        self.verify_tls.unwrap_or(true)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Environment {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    pub variables: Vec<Kv>,
    pub created_at: Millis,
}

impl Default for Environment {
    fn default() -> Self {
        Self {
            id: new_id(),
            workspace_id: String::new(),
            name: "New environment".into(),
            variables: Vec::new(),
            created_at: now_ms(),
        }
    }
}

/// What was sent, frozen at send time.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RequestSnapshot {
    pub request_id: Option<String>,
    pub request_name: String,
    pub workspace_id: String,
    pub collection_id: Option<String>,
    pub method: HttpMethod,
    pub url: String,
    pub headers: Vec<Kv>,
    pub query_params: Vec<Kv>,
    pub body: String,
    pub body_type: BodyType,
    pub body_drafts: BodyDrafts,
    pub auth: Auth,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HistoryEntry {
    pub id: String,
    pub workspace_id: String,
    pub request_id: Option<String>,
    pub request_name: String,
    pub method: HttpMethod,
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_url: Option<String>,
    pub status: Option<u16>,
    pub ok: bool,
    pub duration_ms: f64,
    pub size_bytes: u64,
    pub executed_at: Millis,
    pub environment_id: Option<String>,
    pub environment_name: Option<String>,
    pub favorite: bool,
    pub pinned: bool,
    pub search_text: String,
    pub snapshot: RequestSnapshot,
    pub response_kind: String,
    pub response_content_type: String,
    pub response_headers: std::collections::BTreeMap<String, String>,
    pub response_body: String,
    pub response_body_truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
}
