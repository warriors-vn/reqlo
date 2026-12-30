//! gRPC from `.proto` sources: the services they describe, a request's
//! JSON message turned into protobuf and back, and the call's target.
//!
//! The sources are compiled here, in memory, with Google's well-known
//! types at hand, so nothing needs `protoc`.

use std::collections::BTreeSet;
use std::path::Path;

use prost::Message as _;
pub use prost_reflect::DescriptorPool;
use prost_reflect::{DynamicMessage, Kind, MessageDescriptor, MethodDescriptor, SerializeOptions};
use protox::file::{ChainFileResolver, File, FileResolver, GoogleFileResolver};
use serde_json::{Map, Value};

use crate::inherit::Ancestors;
use crate::model::{ApiRequest, ProtoFile};
use crate::resolve::resolve_parts;
use crate::template::VarMap;

/// One method a service offers, as `/package.Service/Method` names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Method {
    pub path: String,
    pub service: String,
    pub name: String,
    pub client_streaming: bool,
    pub server_streaming: bool,
}

impl Method {
    /// What the method list shows: `Service/Method`, with a note when a
    /// side streams.
    pub fn label(&self) -> String {
        let short = self.service.rsplit('.').next().unwrap_or(&self.service);
        let stream = match (self.client_streaming, self.server_streaming) {
            (false, false) => "",
            (true, false) => " (client stream)",
            (false, true) => " (server stream)",
            (true, true) => " (bidi stream)",
        };
        format!("{short}/{}{stream}", self.name)
    }
}

/// The given files, found by the name an import uses or by their own
/// file name, so `import "api/common.proto"` finds a chosen `common.proto`.
struct Sources(Vec<ProtoFile>);

impl Sources {
    fn find(&self, name: &str) -> Option<&ProtoFile> {
        let base = |n: &str| n.rsplit(['/', '\\']).next().unwrap_or(n).to_owned();
        self.0.iter().find(|f| f.name == name).or_else(|| self.0.iter().find(|f| base(&f.name) == base(name)))
    }
}

impl FileResolver for Sources {
    fn resolve_path(&self, path: &Path) -> Option<String> {
        let name = path.to_str()?;
        self.0.iter().any(|f| f.name == name).then(|| name.to_owned())
    }

    fn open_file(&self, name: &str) -> Result<File, protox::Error> {
        match self.find(name) {
            Some(file) => File::from_source(name, &file.source),
            None => Err(protox::Error::file_not_found(name)),
        }
    }
}

/// Compiles the sources together, each importing the others by name.
pub fn compile(protos: &[ProtoFile]) -> Result<DescriptorPool, String> {
    if protos.is_empty() {
        return Err("Choose the service's .proto file first.".into());
    }
    // A file another one imports comes in through that import, under the
    // name it uses, and is not opened a second time under its own.
    let sources = Sources(protos.to_vec());
    let mut imported = BTreeSet::new();
    for file in protos {
        let parsed = File::from_source(&file.name, &file.source).map_err(|e| format!("{}: {e}", file.name))?;
        for import in &parsed.file_descriptor_proto().dependency {
            if let Some(found) = sources.find(import).filter(|f| f.name != file.name) {
                imported.insert(found.name.clone());
            }
        }
    }
    let roots: Vec<&ProtoFile> = protos.iter().filter(|f| !imported.contains(&f.name)).collect();
    let roots = if roots.is_empty() { protos.iter().collect() } else { roots };
    let mut chain = ChainFileResolver::new();
    chain.add(sources);
    chain.add(GoogleFileResolver::new());
    let mut compiler = protox::Compiler::with_file_resolver(chain);
    compiler.include_imports(true);
    for file in roots {
        compiler.open_file(&file.name).map_err(|e| format!("{}: {e}", file.name))?;
    }
    Ok(compiler.descriptor_pool())
}

/// Every method of every service the sources define, in their order.
pub fn methods(pool: &DescriptorPool) -> Vec<Method> {
    pool.services()
        .flat_map(|s| s.methods().collect::<Vec<_>>())
        .map(|m| Method {
            path: format!("/{}/{}", m.parent_service().full_name(), m.name()),
            service: m.parent_service().full_name().to_owned(),
            name: m.name().to_owned(),
            client_streaming: m.is_client_streaming(),
            server_streaming: m.is_server_streaming(),
        })
        .collect()
}

fn find(pool: &DescriptorPool, path: &str) -> Result<MethodDescriptor, String> {
    let trimmed = path.trim().trim_start_matches('/');
    let (service, method) = trimmed.rsplit_once('/').ok_or_else(|| "Choose a method to call.".to_owned())?;
    pool.get_service_by_name(service)
        .and_then(|s| s.methods().find(|m| m.name() == method))
        .ok_or_else(|| format!("The .proto files have no method {service}/{method}."))
}

/// The method's request message, from JSON as protobuf maps it.
pub fn encode(pool: &DescriptorPool, path: &str, json: &str) -> Result<Vec<u8>, String> {
    let input = find(pool, path)?.input();
    let json = if json.trim().is_empty() { "{}" } else { json };
    let mut de = serde_json::Deserializer::from_str(json);
    let message = DynamicMessage::deserialize(input.clone(), &mut de)
        .and_then(|m| de.end().map(|_| m))
        .map_err(|e| format!("The message isn't a {}: {e}", input.full_name()))?;
    Ok(message.encode_to_vec())
}

/// A reply message as JSON, with every field shown, defaults too.
pub fn decode(pool: &DescriptorPool, path: &str, bytes: &[u8]) -> Result<String, String> {
    let output = find(pool, path)?.output();
    let message = DynamicMessage::decode(output.clone(), bytes)
        .map_err(|e| format!("The reply isn't a {}: {e}", output.full_name()))?;
    let options = SerializeOptions::new().skip_default_fields(false);
    let mut out = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut out, serde_json::ser::PrettyFormatter::new());
    message.serialize_with_options(&mut ser, &options).map_err(|e| e.to_string())?;
    String::from_utf8(out).map_err(|e| e.to_string())
}

/// A request message with each field at its default, to fill in.
pub fn sample(pool: &DescriptorPool, path: &str) -> Result<String, String> {
    let input = find(pool, path)?.input();
    let value = sample_of(&input, &mut BTreeSet::new());
    serde_json::to_string_pretty(&value).map_err(|e| e.to_string())
}

fn sample_of(message: &MessageDescriptor, seen: &mut BTreeSet<String>) -> Value {
    // A message that holds itself stops at an empty object.
    if !seen.insert(message.full_name().to_owned()) {
        return Value::Object(Map::new());
    }
    let mut out = Map::new();
    for field in message.fields() {
        let value = if field.is_map() {
            Value::Object(Map::new())
        } else if field.is_list() {
            Value::Array(Vec::new())
        } else {
            match field.kind() {
                Kind::Message(m) => well_known(&m).unwrap_or_else(|| sample_of(&m, seen)),
                kind => scalar(&kind),
            }
        };
        out.insert(field.json_name().to_owned(), value);
    }
    seen.remove(message.full_name());
    Value::Object(out)
}

/// Google's types that JSON writes as plain values.
fn well_known(message: &MessageDescriptor) -> Option<Value> {
    Some(match message.full_name() {
        "google.protobuf.Timestamp" => Value::String("1970-01-01T00:00:00Z".into()),
        "google.protobuf.Duration" => Value::String("0s".into()),
        "google.protobuf.Struct" => Value::Object(Map::new()),
        "google.protobuf.Value" | "google.protobuf.Any" | "google.protobuf.Empty" => {
            return (message.full_name() == "google.protobuf.Empty").then(|| Value::Object(Map::new()));
        }
        "google.protobuf.StringValue" | "google.protobuf.BytesValue" => Value::String(String::new()),
        "google.protobuf.BoolValue" => Value::Bool(false),
        name if name.starts_with("google.protobuf.") && name.ends_with("Value") => Value::from(0),
        _ => return None,
    })
}

fn scalar(kind: &Kind) -> Value {
    match kind {
        Kind::Bool => Value::Bool(false),
        Kind::String | Kind::Bytes => Value::String(String::new()),
        // 64-bit numbers are strings in protobuf's JSON.
        Kind::Int64 | Kind::Sint64 | Kind::Sfixed64 | Kind::Uint64 | Kind::Fixed64 => Value::String("0".into()),
        Kind::Enum(e) => e.values().next().map(|v| Value::String(v.name().to_owned())).unwrap_or(Value::from(0)),
        Kind::Float | Kind::Double => Value::from(0.0),
        _ => Value::from(0),
    }
}

/// A message in gRPC's framing: not compressed, then its length.
pub fn frame(message: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(message.len() + 5);
    out.push(0);
    out.extend_from_slice(&(message.len() as u32).to_be_bytes());
    out.extend_from_slice(message);
    out
}

/// The messages in a reply's body.
pub fn unframe(mut body: &[u8]) -> Result<Vec<&[u8]>, String> {
    let mut out = Vec::new();
    while !body.is_empty() {
        if body.len() < 5 {
            return Err("The reply ends partway through a message.".into());
        }
        if body[0] != 0 {
            return Err("The reply is compressed, which Reqlo can't read yet.".into());
        }
        let len = u32::from_be_bytes([body[1], body[2], body[3], body[4]]) as usize;
        let rest = &body[5..];
        if rest.len() < len {
            return Err("The reply ends partway through a message.".into());
        }
        out.push(&rest[..len]);
        body = &rest[len..];
    }
    Ok(out)
}

/// The name of a gRPC status code.
pub fn status_name(code: u32) -> &'static str {
    const NAMES: [&str; 17] = [
        "OK",
        "CANCELLED",
        "UNKNOWN",
        "INVALID_ARGUMENT",
        "DEADLINE_EXCEEDED",
        "NOT_FOUND",
        "ALREADY_EXISTS",
        "PERMISSION_DENIED",
        "RESOURCE_EXHAUSTED",
        "FAILED_PRECONDITION",
        "ABORTED",
        "OUT_OF_RANGE",
        "UNIMPLEMENTED",
        "INTERNAL",
        "UNAVAILABLE",
        "DATA_LOSS",
        "UNAUTHENTICATED",
    ];
    NAMES.get(code as usize).copied().unwrap_or("UNKNOWN")
}

/// The HTTP status gRPC's gateway gives a gRPC status.
pub fn http_status(code: u32) -> u16 {
    match code {
        0 => 200,
        1 => 499,
        3 | 9 | 11 => 400,
        4 => 504,
        5 => 404,
        6 | 10 => 409,
        7 => 403,
        8 => 429,
        12 => 501,
        14 => 503,
        16 => 401,
        _ => 500,
    }
}

/// A gRPC call, ready to make.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GrpcPrepared {
    /// `http://host:port` or `https://host:port`.
    pub origin: String,
    /// `/package.Service/Method`.
    pub path: String,
    pub metadata: Vec<(String, String)>,
    /// The request message, framed.
    pub body: Vec<u8>,
    /// The message as sent, for history.
    pub json: String,
    pub timeout_ms: u64,
    pub verify_tls: bool,
    pub unresolved: Vec<String>,
    pub missing_host: Vec<String>,
}

/// Fills in the request as for HTTP (inherited headers, auth, variables),
/// and encodes its JSON message for the chosen method.
pub fn prepare(request: &ApiRequest, ancestors: &Ancestors, vars: &VarMap, now: i64) -> Result<GrpcPrepared, String> {
    let parts = resolve_parts(request, ancestors, vars, now);
    let pool = compile(&request.grpc.protos)?;
    let path =
        find(&pool, &request.grpc.method).map(|m| format!("/{}/{}", m.parent_service().full_name(), m.name()))?;
    let message = encode(&pool, &path, &parts.drafts.json)?;
    let metadata = parts
        .headers
        .into_iter()
        .filter(|(k, _)| !k.eq_ignore_ascii_case("content-type"))
        .map(|(k, v)| (k.to_ascii_lowercase(), v))
        .collect();
    Ok(GrpcPrepared {
        origin: origin(&parts.url)?,
        path,
        metadata,
        body: frame(&message),
        json: parts.drafts.json,
        timeout_ms: parts.timeout_ms,
        verify_tls: parts.verify_tls,
        unresolved: parts.unresolved,
        missing_host: parts.missing_host,
    })
}

/// The server to call: `host:port` alone is plain text, as is `grpc://`
/// or `http://`; `grpcs://` and `https://` use TLS. A path is ignored,
/// since the method names it.
pub fn origin(url: &str) -> Result<String, String> {
    let url = url.trim();
    let (tls, rest) = match url.split_once("://") {
        None => (false, url),
        Some((scheme, rest)) => match scheme.to_ascii_lowercase().as_str() {
            "http" | "grpc" => (false, rest),
            "https" | "grpcs" => (true, rest),
            other => return Err(format!("A gRPC address starts with grpc://, grpcs:// or a host, not {other}://.")),
        },
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() {
        return Err("Type the server's address, such as localhost:50051.".into());
    }
    let host = if host.starts_with('[') || host.rsplit_once(':').is_some_and(|(_, p)| p.parse::<u16>().is_ok()) {
        host.to_owned()
    } else {
        format!("{host}:{}", if tls { 443 } else { 80 })
    };
    Ok(format!("{}://{host}", if tls { "https" } else { "http" }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GREETER: &str = r#"
        syntax = "proto3";
        package demo.v1;
        import "google/protobuf/timestamp.proto";
        import "common.proto";
        service Greeter {
          rpc SayHello (HelloRequest) returns (HelloReply);
          rpc Watch (HelloRequest) returns (stream HelloReply);
        }
        message HelloRequest {
          string name = 1;
          int64 times = 2;
          Mood mood = 3;
          repeated string tags = 4;
          google.protobuf.Timestamp at = 5;
          demo.common.Page page = 6;
        }
        message HelloReply { string message = 1; int32 count = 2; }
        enum Mood { MOOD_UNSPECIFIED = 0; HAPPY = 1; }
    "#;
    const COMMON: &str = r#"
        syntax = "proto3";
        package demo.common;
        message Page { int32 size = 1; string token = 2; }
    "#;

    fn protos() -> Vec<ProtoFile> {
        vec![
            ProtoFile { name: "greeter.proto".into(), source: GREETER.into() },
            ProtoFile { name: "api/common.proto".into(), source: COMMON.into() },
        ]
    }

    #[test]
    fn lists_methods_and_round_trips_messages() {
        let pool = compile(&protos()).unwrap();
        let methods = methods(&pool);
        assert_eq!(methods.len(), 2);
        assert_eq!(methods[0].path, "/demo.v1.Greeter/SayHello");
        assert_eq!(methods[1].label(), "Greeter/Watch (server stream)");

        let sample: Value = serde_json::from_str(&sample(&pool, "/demo.v1.Greeter/SayHello").unwrap()).unwrap();
        assert_eq!(sample["times"], "0");
        assert_eq!(sample["mood"], "MOOD_UNSPECIFIED");
        assert_eq!(sample["page"]["size"], 0);
        assert_eq!(sample["at"], "1970-01-01T00:00:00Z");

        let bytes = encode(&pool, "demo.v1.Greeter/SayHello", r#"{"name":"Ann","mood":"HAPPY"}"#).unwrap();
        assert!(!bytes.is_empty());
        assert!(encode(&pool, "/demo.v1.Greeter/SayHello", r#"{"nope":1}"#).unwrap_err().contains("HelloRequest"));
        assert!(find(&pool, "/demo.v1.Greeter/Nope").is_err());

        let reply = DynamicMessage::deserialize(
            find(&pool, "/demo.v1.Greeter/SayHello").unwrap().output(),
            &mut serde_json::Deserializer::from_str(r#"{"message":"hi Ann"}"#),
        )
        .unwrap()
        .encode_to_vec();
        let json: Value = serde_json::from_str(&decode(&pool, "/demo.v1.Greeter/SayHello", &reply).unwrap()).unwrap();
        assert_eq!(json, serde_json::json!({"message": "hi Ann", "count": 0}));

        let framed = [frame(&reply), frame(b"")].concat();
        assert_eq!(unframe(&framed).unwrap(), vec![&reply[..], &b""[..]]);
        assert!(unframe(&framed[..3]).is_err());
    }

    #[test]
    fn reports_a_bad_source_and_reads_addresses() {
        let bad = [ProtoFile { name: "x.proto".into(), source: "syntax = \"proto3\"; message {".into() }];
        assert!(compile(&bad).unwrap_err().starts_with("x.proto"));
        assert_eq!(origin("localhost:50051").unwrap(), "http://localhost:50051");
        assert_eq!(origin("grpcs://api.example.com/x").unwrap(), "https://api.example.com:443");
        assert_eq!(origin("http://[::1]:9000").unwrap(), "http://[::1]:9000");
        assert!(origin("ftp://a").is_err());
        assert_eq!(status_name(5), "NOT_FOUND");
    }
}
