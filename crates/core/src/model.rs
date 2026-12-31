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

/// Writes `incoming` into `variables` by key: one already there takes the
/// new value and enabled state (and becomes secret if the new one is), a new
/// one is added at the end. Returns how many were added and how many changed.
pub fn merge_variables(variables: &mut Vec<Kv>, incoming: &[Kv]) -> (usize, usize) {
    let (mut added, mut updated) = (0, 0);
    for kv in incoming {
        match variables.iter_mut().find(|v| v.key == kv.key) {
            Some(existing) => {
                let secret = existing.is_secret() || kv.is_secret();
                if existing.value != kv.value || existing.enabled != kv.enabled || existing.is_secret() != secret {
                    existing.value = kv.value.clone();
                    existing.enabled = kv.enabled;
                    existing.secret = secret.then_some(true);
                    updated += 1;
                }
            }
            None => {
                variables.push(Kv { id: new_id(), ..kv.clone() });
                added += 1;
            }
        }
    }
    (added, updated)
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
    /// A JSON Web Token signed when the request is sent.
    Jwt,
}

impl AuthType {
    pub const ALL: [AuthType; 9] = [
        Self::Inherit,
        Self::None,
        Self::Basic,
        Self::Digest,
        Self::Bearer,
        Self::ApiKey,
        Self::Jwt,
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
            Self::Jwt => "JWT",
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jwt: Option<JwtAuth>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum JwtAlgorithm {
    #[default]
    HS256,
    HS384,
    HS512,
    RS256,
    RS384,
    RS512,
    ES256,
    ES384,
}

impl JwtAlgorithm {
    pub const ALL: [JwtAlgorithm; 8] =
        [Self::HS256, Self::HS384, Self::HS512, Self::RS256, Self::RS384, Self::RS512, Self::ES256, Self::ES384];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::HS256 => "HS256",
            Self::HS384 => "HS384",
            Self::HS512 => "HS512",
            Self::RS256 => "RS256",
            Self::RS384 => "RS384",
            Self::RS512 => "RS512",
            Self::ES256 => "ES256",
            Self::ES384 => "ES384",
        }
    }

    /// Signed with a shared secret rather than a private key.
    pub fn is_hmac(self) -> bool {
        matches!(self, Self::HS256 | Self::HS384 | Self::HS512)
    }
}

/// How to make a JSON Web Token; every text field takes `{{variables}}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct JwtAuth {
    pub algorithm: JwtAlgorithm,
    /// The HMAC secret, or a PEM private key for RS* and ES*.
    pub secret: String,
    /// The secret is written in Base64.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub secret_base64: bool,
    /// The claims, a JSON object.
    pub payload: String,
    /// More header fields, a JSON object, e.g. `{"kid": "key-1"}`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub header: String,
    /// Adds `iat`, the time of sending, unless the payload sets it.
    pub issued_at: bool,
    /// Adds `exp` this many seconds after sending unless the payload sets
    /// it; 0 adds none.
    #[serde(skip_serializing_if = "is_zero")]
    pub expires_in: u64,
    pub add_to: ApiKeyLocation,
    /// The header or query parameter; `Authorization` or `token` when empty.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Written before the token in a header, e.g. `Bearer`; may be empty.
    pub prefix: String,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl Default for JwtAuth {
    fn default() -> Self {
        Self {
            algorithm: JwtAlgorithm::HS256,
            secret: String::new(),
            secret_base64: false,
            payload: String::new(),
            header: String::new(),
            issued_at: true,
            expires_in: 0,
            add_to: ApiKeyLocation::Header,
            name: String::new(),
            prefix: "Bearer".into(),
        }
    }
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
    /// The JSON body, or the part at `path`, against the JSON Schema in
    /// `expected`.
    Schema,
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
    Matches,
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
    Grpc,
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
    /// Speak Socket.IO over the connection rather than raw frames.
    #[serde(skip_serializing_if = "SocketIoConfig::is_off")]
    pub socket_io: SocketIoConfig,
    /// Talk to an MQTT broker rather than a WebSocket server.
    #[serde(skip_serializing_if = "MqttConfig::is_off")]
    pub mqtt: MqttConfig,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MqttConfig {
    pub enabled: bool,
    /// Empty: one is made up on each connection.
    pub client_id: String,
    /// Subscribed to once connected; `topic:qos` picks a QoS.
    pub topics: Vec<String>,
    /// What messages are published (and topics subscribed) with: 0, 1 or 2.
    pub qos: u8,
    /// Published messages are kept by the broker for later subscribers.
    pub retain: bool,
}

impl MqttConfig {
    pub fn is_off(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SocketIoConfig {
    pub enabled: bool,
    /// The server's Socket.IO path; empty means `/socket.io/`.
    pub path: String,
    /// JSON sent when joining the namespace.
    pub auth: String,
    /// Events to show; empty shows them all.
    pub listen: Vec<String>,
}

impl SocketIoConfig {
    pub fn is_off(&self) -> bool {
        *self == Self::default()
    }
}

/// A `.proto` file chosen for a gRPC request, kept with it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProtoFile {
    pub name: String,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GrpcConfig {
    pub protos: Vec<ProtoFile>,
    /// `/package.Service/Method`.
    pub method: String,
}

impl GrpcConfig {
    pub fn is_empty(&self) -> bool {
        self.protos.is_empty() && self.method.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MockConfig {
    pub enabled: bool,
    pub status: u16,
    pub content_type: String,
    pub body: String,
    pub delay_ms: u64,
    /// Saved responses to pick the mock from: a 200, a 404, an empty list.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub examples: Vec<MockExample>,
    /// The example the mock is, which edits to the mock change too; empty
    /// for a mock that isn't one of them.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub active: String,
}

impl Default for MockConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            status: 200,
            content_type: "application/json".into(),
            body: String::new(),
            delay_ms: 0,
            examples: Vec::new(),
            active: String::new(),
        }
    }
}

/// One saved response a request's mock can answer with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MockExample {
    pub id: String,
    pub name: String,
    pub status: u16,
    pub content_type: String,
    pub body: String,
}

impl Default for MockExample {
    fn default() -> Self {
        Self {
            id: new_id(),
            name: String::new(),
            status: 200,
            content_type: "application/json".into(),
            body: String::new(),
        }
    }
}

impl MockConfig {
    pub fn active_example(&self) -> Option<&MockExample> {
        self.examples.iter().find(|e| e.id == self.active)
    }

    /// Keeps a mock with a body that isn't an example yet as one, so adding
    /// or picking another doesn't lose it.
    fn keep(&mut self) {
        if !self.body.trim().is_empty() {
            self.keep_as_example();
        }
    }

    /// Saves the mock as an example, when it isn't one yet.
    pub fn keep_as_example(&mut self) {
        if self.active_example().is_none() {
            let name = self.unused_name(&status_name(self.status));
            let example = MockExample {
                name,
                status: self.status,
                content_type: self.content_type.clone(),
                body: self.body.clone(),
                ..MockExample::default()
            };
            self.active = example.id.clone();
            self.examples.push(example);
        }
    }

    /// `base`, or `base 2`, `base 3`… when an example has that name.
    fn unused_name(&self, base: &str) -> String {
        let taken = |n: &str| self.examples.iter().any(|e| e.name == n);
        if !taken(base) {
            return base.to_owned();
        }
        (2..).map(|i| format!("{base} {i}")).find(|n| !taken(n)).unwrap_or_default()
    }

    /// Saves a response as a new example and makes it the mock.
    /// The same response saved again picks the example it already is.
    pub fn add_example(&mut self, status: u16, content_type: String, body: String) {
        self.keep();
        let same = |e: &&MockExample| e.status == status && e.content_type == content_type && e.body == body;
        if !body.is_empty()
            && let Some(id) = self.examples.iter().find(same).map(|e| e.id.clone())
        {
            return self.select(&id);
        }
        let example = MockExample {
            name: self.unused_name(&status_name(status)),
            status,
            content_type,
            body,
            ..MockExample::default()
        };
        self.examples.push(example);
        let id = self.examples.last().map(|e| e.id.clone()).unwrap_or_default();
        self.select(&id);
    }

    /// Makes the example `id` the mock.
    pub fn select(&mut self, id: &str) {
        self.keep();
        if let Some(e) = self.examples.iter().find(|e| e.id == id) {
            self.status = e.status;
            self.content_type = e.content_type.clone();
            self.body = e.body.clone();
            self.active = e.id.clone();
        }
    }

    /// Writes the mock's fields back into the example it is.
    pub fn sync_active(&mut self) {
        let (status, content_type, body) = (self.status, self.content_type.clone(), self.body.clone());
        if let Some(e) = self.examples.iter_mut().find(|e| e.id == self.active) {
            (e.status, e.content_type, e.body) = (status, content_type, body);
        }
    }

    /// Drops the example `id`; when it was the mock, the first left becomes
    /// the mock.
    pub fn remove_example(&mut self, id: &str) {
        self.examples.retain(|e| e.id != id);
        if self.active == id {
            self.active.clear();
            match self.examples.first().map(|e| e.id.clone()) {
                Some(first) => self.select(&first),
                None => self.body.clear(),
            }
        }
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
    /// The OpenAPI file it was made from, read again to sync with it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spec_source: Option<String>,
    /// A folder on this machine kept in step with it, as Git-friendly files.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_sync: Option<String>,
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
            spec_source: None,
            git_sync: None,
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
    #[serde(skip_serializing_if = "GrpcConfig::is_empty")]
    pub grpc: GrpcConfig,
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
    #[serde(skip_serializing_if = "HttpVersion::is_auto")]
    pub http_version: HttpVersion,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub favorite: Option<bool>,
    /// Notes in Markdown.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub docs: String,
    /// A request sent before this one on every send, such as a login whose
    /// extract rules or script set the token this one uses.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_first: Option<String>,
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
            grpc: GrpcConfig::default(),
            auth: Auth::default(),
            extracts: Vec::new(),
            assertions: Vec::new(),
            mock: MockConfig::default(),
            pre_request_script: ScriptConfig::default(),
            post_response_script: ScriptConfig::default(),
            timeout_ms: 0,
            follow_redirects: None,
            verify_tls: None,
            http_version: HttpVersion::Auto,
            favorite: None,
            docs: String::new(),
            run_first: None,
            created_at: now,
            updated_at: now,
        }
    }
}

/// Which HTTP a request speaks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HttpVersion {
    /// HTTP/2 when the server offers it over TLS, HTTP/1.1 otherwise.
    #[default]
    Auto,
    Http1,
    Http2,
}

impl HttpVersion {
    pub fn is_auto(&self) -> bool {
        *self == Self::Auto
    }

    /// The next choice, for a button that cycles through them.
    pub fn next(self) -> Self {
        match self {
            Self::Auto => Self::Http1,
            Self::Http1 => Self::Http2,
            Self::Http2 => Self::Auto,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Http1 => "HTTP/1.1",
            Self::Http2 => "HTTP/2",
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

/// The reason phrase for the common status codes (history keeps only
/// the code, a mock only sets the code).
pub fn http_reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    }
}

/// `200 OK`, or the bare code when it has no common phrase.
pub fn status_name(status: u16) -> String {
    match http_reason(status) {
        "" => status.to_string(),
        reason => format!("{status} {reason}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn examples_keep_the_mock_and_pick_another() {
        let mut mock = MockConfig { body: "{\"ok\":true}".into(), ..MockConfig::default() };
        mock.add_example(404, "application/json".into(), "{\"error\":\"gone\"}".into());
        // The mock that was there is kept as an example of its own.
        let names: Vec<&str> = mock.examples.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["200 OK", "404 Not Found"]);
        assert_eq!((mock.status, mock.body.as_str()), (404, "{\"error\":\"gone\"}"));

        let first = mock.examples[0].id.clone();
        mock.select(&first);
        assert_eq!((mock.status, mock.body.as_str()), (200, "{\"ok\":true}"));
        mock.body = "{\"ok\":1}".into();
        mock.sync_active();
        assert_eq!(mock.examples[0].body, "{\"ok\":1}");
        assert_eq!(mock.examples[1].body, "{\"error\":\"gone\"}");

        let count = mock.examples.len();
        mock.add_example(404, "application/json".into(), "{\"error\":\"gone\"}".into());
        assert_eq!((mock.examples.len(), mock.status), (count, 404));
        mock.add_example(200, "text/plain".into(), "hi".into());
        assert_eq!(mock.examples[2].name, "200 OK 2");
        mock.remove_example(&mock.active.clone());
        assert_eq!(mock.active, first);
        assert_eq!(mock.body, "{\"ok\":1}");
    }

    #[test]
    fn a_mock_without_examples_saves_as_before() {
        let mock = MockConfig::default();
        let text = serde_json::to_string(&mock).unwrap();
        assert!(!text.contains("examples") && !text.contains("active"), "{text}");
    }
}
