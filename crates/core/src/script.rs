//! Request scripts: JavaScript run in a
//! QuickJS sandbox with nothing bound into it, so a script can't reach the
//! network, the disk or app data beyond what it is handed.
//!
//! Both phases share one harness. A pre-request script sees the request
//! about to go out and may return headers to set and variables to save; a
//! post-response script also sees the response and can declare tests.
//!
//! The only things bound in from Rust are pure helpers: hashes, HMAC,
//! Base64 and random ids, under `crypto`, plus `btoa`/`atob`.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use hmac::Hmac;
use rquickjs::{CatchResultExt, CaughtError, Context, Ctx, Exception, Function, Object, Runtime};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Digest as _;

pub const TIMEOUT: Duration = Duration::from_secs(2);
const MEMORY_LIMIT: usize = 64 << 20;
const MAX_LOG_ENTRIES: usize = 200;
const MAX_LOG_LENGTH: usize = 2000;

#[derive(Debug, Clone, Default, Serialize)]
pub struct RequestContext {
    pub method: String,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    /// Only for text bodies.
    pub body: Option<String>,
    pub environment: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResponseContext {
    pub status: Option<u16>,
    pub status_text: String,
    pub ok: bool,
    pub duration_ms: u64,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TestResult {
    pub name: String,
    pub passed: bool,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Log,
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LogEntry {
    pub level: LogLevel,
    pub text: String,
}

/// Tests and logs come back with every outcome, a script that threw
/// included: one error shouldn't hide the ten tests that explain it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outcome {
    pub headers: Vec<(String, String)>,
    /// Variables the script set, changed or returned.
    pub environment: Vec<(String, String)>,
    pub tests: Vec<TestResult>,
    pub logs: Vec<LogEntry>,
    pub error: Option<String>,
    /// What the script asked to have drawn from the response.
    pub visual: Option<crate::visual::Visual>,
}

/// The parts of Postman's script API that a script here can't use yet,
/// named as a script would write them, in the order first used.
pub fn postman_gaps(source: &str) -> Vec<&'static str> {
    const GAPS: &[(&str, &str)] = &[
        ("pm.sendRequest", "pm.sendRequest"),
        ("pm.cookies", "pm.cookies"),
        ("pm.vault", "pm.vault"),
        ("setNextRequest", "setNextRequest"),
        ("skipRequest", "pm.execution.skipRequest"),
        ("require(", "require()"),
    ];
    let mut found: Vec<(usize, &'static str)> = GAPS
        .iter()
        .filter_map(|(needle, name)| {
            // A line that is only a comment doesn't count.
            source
                .lines()
                .scan(0, |at, line| {
                    let start = *at;
                    *at += line.len() + 1;
                    Some((start, line))
                })
                .filter(|(_, line)| !line.trim_start().starts_with("//"))
                .find_map(|(start, line)| line.find(needle).map(|i| start + i))
                .map(|at| (at, *name))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, name)| name).collect()
}

pub fn run_pre(source: &str, request: &RequestContext) -> Outcome {
    run(source, request, None)
}

pub fn run_post(source: &str, request: &RequestContext, response: &ResponseContext) -> Outcome {
    run(source, request, Some(response))
}

#[derive(Deserialize)]
struct Envelope {
    threw: bool,
    #[serde(default)]
    thrown: Value,
    #[serde(default)]
    unserializable: bool,
    #[serde(default)]
    value: Value,
    #[serde(default)]
    tests: Vec<TestResult>,
    #[serde(default)]
    logs: Vec<LogEntry>,
    #[serde(default)]
    environment: serde_json::Map<String, Value>,
    #[serde(default)]
    visual: Value,
}

fn run(source: &str, request: &RequestContext, response: Option<&ResponseContext>) -> Outcome {
    let failed = |error: String| Outcome { error: Some(error), ..Outcome::default() };
    let (rt, ctx) = match Runtime::new().and_then(|rt| Context::full(&rt).map(|ctx| (rt, ctx))) {
        Ok(pair) => pair,
        Err(e) => return failed(format!("Couldn't start the script sandbox: {e}")),
    };
    rt.set_memory_limit(MEMORY_LIMIT);
    let deadline = Instant::now() + TIMEOUT;
    rt.set_interrupt_handler(Some(Box::new(move || Instant::now() > deadline)));

    let request_json = serde_json::to_string(request).unwrap_or_else(|_| "{}".into());
    let response_json = serde_json::to_string(&response).unwrap_or_else(|_| "null".into());
    let harness = harness(source);

    // The harness runs the script and hands back a function that serializes
    // the results, called once promise jobs have drained.
    let raw = ctx.with(|ctx| -> Result<String, String> {
        let globals = ctx.globals();
        globals.set("__CTX__", request_json).map_err(|e| e.to_string())?;
        globals.set("__RES__", response_json).map_err(|e| e.to_string())?;
        bind_helpers(&ctx).map_err(|e| e.to_string())?;
        let finish: Function = ctx.eval(harness).catch(&ctx).map_err(describe)?;
        if let Err(e) = ctx.drain_jobs() {
            let thrown = e.into_value(&ctx).map_err(|e| e.to_string())?;
            return Err(describe(CaughtError::Value(thrown)));
        }
        finish.call::<_, String>(()).catch(&ctx).map_err(describe)
    });
    let raw = match raw {
        Ok(r) => r,
        Err(e) => return failed(e),
    };
    let Ok(envelope) = serde_json::from_str::<Envelope>(&raw) else {
        return failed("The script's return value isn't JSON-serializable.".into());
    };
    settle(envelope, &request.environment)
}

fn settle(envelope: Envelope, before: &BTreeMap<String, String>) -> Outcome {
    let mut out = Outcome {
        tests: envelope
            .tests
            .into_iter()
            .map(|mut t| {
                // Running out of time inside an async test rejects it with
                // QuickJS's bare "interrupted".
                t.message = timeout_aware(t.message);
                t
            })
            .collect(),
        logs: envelope.logs,
        ..Outcome::default()
    };
    match crate::visual::from_script(&envelope.visual) {
        Ok(visual) => out.visual = visual,
        Err(e) => out.logs.push(LogEntry { level: LogLevel::Error, text: e }),
    }
    if envelope.threw {
        out.error = Some(describe_value(&envelope.thrown));
        return out;
    }
    if envelope.unserializable {
        out.error = Some("The script's return value isn't JSON-serializable.".into());
        return out;
    }
    let Value::Object(value) = envelope.value else {
        out.error = Some("A script must return a plain object, or nothing.".into());
        return out;
    };
    let string_map = |v: &Value| -> Option<Vec<(String, String)>> {
        v.as_object()?.iter().map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned()))).collect()
    };
    if let Some(headers) = value.get("headers") {
        match string_map(headers) {
            Some(h) => out.headers = h,
            None => {
                out.error = Some("The returned `headers` must map names to strings.".into());
                return out;
            }
        }
    }
    let returned = match value.get("environment").map(string_map) {
        None => Vec::new(),
        Some(Some(env)) => env,
        Some(None) => {
            out.error = Some("The returned `environment` must map names to strings.".into());
            return out;
        }
    };
    // What the script assigned on `environment`, then what it returned,
    // which wins. A deletion isn't something this can express.
    let mut patch: BTreeMap<String, String> = BTreeMap::new();
    for (key, value) in &envelope.environment {
        let next = match value {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => b.to_string(),
            _ => continue,
        };
        if before.get(key) != Some(&next) {
            patch.insert(key.clone(), next);
        }
    }
    patch.extend(returned);
    out.environment = patch.into_iter().collect();
    out
}

fn describe(e: CaughtError) -> String {
    match e {
        CaughtError::Exception(ex) => timeout_aware(ex.message().unwrap_or_else(|| "The script failed.".into())),
        CaughtError::Value(v) => {
            let text = v
                .as_string()
                .and_then(|s| s.to_string().ok())
                .or_else(|| v.as_number().map(|n| n.to_string()))
                .unwrap_or_else(|| "The script failed.".into());
            timeout_aware(text)
        }
        CaughtError::Error(e) => timeout_aware(e.to_string()),
    }
}

fn describe_value(v: &Value) -> String {
    let text = match v {
        Value::String(s) => s.clone(),
        Value::Null => "The script failed.".into(),
        Value::Object(o) => match o.get("message") {
            Some(Value::String(m)) => m.clone(),
            _ => v.to_string(),
        },
        other => other.to_string(),
    };
    timeout_aware(text)
}

fn timeout_aware(message: String) -> String {
    if message.to_lowercase().contains("interrupted") {
        format!("The script timed out after {}s.", TIMEOUT.as_secs())
    } else {
        message
    }
}

/// How a digest is written out.
fn encode(bytes: &[u8], encoding: Option<&str>) -> Result<String, String> {
    match encoding.unwrap_or("hex") {
        "hex" => Ok(bytes.iter().map(|b| format!("{b:02x}")).collect()),
        "base64" => Ok(STANDARD.encode(bytes)),
        "base64url" => Ok(URL_SAFE_NO_PAD.encode(bytes)),
        other => Err(format!("unknown encoding \"{other}\": use \"hex\", \"base64\" or \"base64url\"")),
    }
}

/// A hash of `text`, or an HMAC of it when there is a key.
pub fn digest(algorithm: &str, key: Option<&str>, text: &str, encoding: Option<&str>) -> Result<String, String> {
    fn mac<M: hmac::Mac + hmac::KeyInit>(key: &str, text: &str) -> Vec<u8> {
        let mut mac = <M as hmac::KeyInit>::new_from_slice(key.as_bytes()).expect("HMAC takes a key of any length");
        mac.update(text.as_bytes());
        mac.finalize().into_bytes().to_vec()
    }
    let bytes = match (algorithm, key) {
        ("md5", None) => md5::Md5::digest(text).to_vec(),
        ("sha1", None) => sha1::Sha1::digest(text).to_vec(),
        ("sha256", None) => sha2::Sha256::digest(text).to_vec(),
        ("sha512", None) => sha2::Sha512::digest(text).to_vec(),
        ("md5", Some(key)) => mac::<Hmac<md5::Md5>>(key, text),
        ("sha1", Some(key)) => mac::<Hmac<sha1::Sha1>>(key, text),
        ("sha256", Some(key)) => mac::<Hmac<sha2::Sha256>>(key, text),
        ("sha512", Some(key)) => mac::<Hmac<sha2::Sha512>>(key, text),
        (other, _) => return Err(format!("unknown algorithm \"{other}\"")),
    };
    encode(&bytes, encoding)
}

/// Text from Base64, standard or URL-safe, padded or not.
fn base64_decode(text: &str) -> Result<String, String> {
    let clean: String = text.trim().trim_end_matches('=').replace('-', "+").replace('_', "/");
    let bytes = base64::engine::general_purpose::STANDARD_NO_PAD
        .decode(clean)
        .map_err(|_| "base64Decode(): that isn't Base64".to_owned())?;
    String::from_utf8(bytes).map_err(|_| "base64Decode(): the decoded bytes aren't UTF-8 text".to_owned())
}

fn bind_helpers(ctx: &Ctx<'_>) -> rquickjs::Result<()> {
    fn thrown<T>(ctx: &Ctx<'_>, result: Result<T, String>) -> rquickjs::Result<T> {
        result.map_err(|message| Exception::throw_type(ctx, &message))
    }
    let native = Object::new(ctx.clone())?;
    native.set(
        "digest",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'_>, algorithm: String, key: Option<String>, text: String, encoding: Option<String>| {
                thrown(&ctx, digest(&algorithm, key.as_deref(), &text, encoding.as_deref()))
            },
        )?,
    )?;
    native.set(
        "b64encode",
        Function::new(ctx.clone(), |text: String, url: Option<bool>| {
            if url.unwrap_or(false) { URL_SAFE_NO_PAD.encode(text) } else { STANDARD.encode(text) }
        })?,
    )?;
    native.set(
        "b64decode",
        Function::new(ctx.clone(), |ctx: Ctx<'_>, text: String| thrown(&ctx, base64_decode(&text)))?,
    )?;
    native.set("uuid", Function::new(ctx.clone(), || uuid::Uuid::new_v4().to_string())?)?;
    native.set(
        "randomHex",
        Function::new(ctx.clone(), |bytes: Option<u32>| {
            let n = bytes.unwrap_or(16).min(1024) as usize;
            let mut out = String::with_capacity(n * 2);
            while out.len() < n * 2 {
                out.push_str(&uuid::Uuid::new_v4().simple().to_string());
            }
            out.truncate(n * 2);
            out
        })?,
    )?;
    native.set(
        "fake",
        Function::new(ctx.clone(), |ctx: Ctx<'_>, name: String| {
            let name = if name.starts_with('$') { name } else { format!("${name}") };
            thrown(&ctx, crate::faker::fake(&name).ok_or_else(|| format!("fake(): there's no {name}")))
        })?,
    )?;
    ctx.globals().set("__NATIVE__", native)
}

fn harness(source: &str) -> String {
    format!(
        r#"(function () {{
  const request = JSON.parse(__CTX__);
  const environment = request.environment;
  const response = JSON.parse(__RES__);
  const __tests__ = [];
  const __logs__ = [];

  // Lazy and memoized: a body that isn't JSON only throws when asked for.
  if (response) {{
    let parsed, done = false;
    Object.defineProperty(response, "json", {{
      enumerable: false,
      value: function () {{
        if (!done) {{
          if (String(response.body ?? "").trim() === "") throw new Error("response.json(): the response body is empty");
          try {{ parsed = JSON.parse(response.body); }}
          catch (e) {{ throw new Error("response.json(): the response body isn't JSON"); }}
          done = true;
        }}
        return parsed;
      }},
    }});
  }}

  const crypto = (function (n) {{
    // No body is empty text, so a request without one still signs.
    const text = (v) => {{
      if (typeof v === "string") return v;
      if (v === undefined || v === null) return "";
      return typeof v === "object" ? JSON.stringify(v) : String(v);
    }};
    const out = {{
      uuid: () => n.uuid(),
      randomUUID: () => n.uuid(),
      randomHex: (bytes) => n.randomHex(bytes === undefined ? 16 : Number(bytes)),
      base64Encode: (v) => n.b64encode(text(v), false),
      base64UrlEncode: (v) => n.b64encode(text(v), true),
      base64Decode: (v) => n.b64decode(text(v)),
    }};
    for (const algo of ["md5", "sha1", "sha256", "sha512"]) {{
      out[algo] = (v, encoding) => n.digest(algo, null, text(v), encoding);
      const name = "hmac" + algo[0].toUpperCase() + algo.slice(1);
      out[name] = (key, v, encoding) => n.digest(algo, text(key), text(v), encoding);
    }}
    return Object.freeze(out);
  }})(__NATIVE__);
  const uuid = crypto.uuid;
  const btoa = crypto.base64Encode;
  const atob = crypto.base64Decode;
  // fake("randomEmail") or fake("$randomEmail"): the value {{$randomEmail}} gets.
  const fake = (name) => __NATIVE__.fake(String(name));
  // Fills {{{{$dynamic}}}} names with fresh values and {{{{names}}}} from the environment.
  const replaceIn = (text) => String(text ?? "").replace(/\{{\{{\s*([$]?[\w.-]+)\s*\}}\}}/g, (all, name) => {{
    if (Object.prototype.hasOwnProperty.call(environment, name)) return environment[name];
    if (name[0] === "$") {{
      try {{ return __NATIVE__.fake(name); }} catch (_) {{}}
    }}
    return all;
  }});

  const env = {{
    get(key) {{ return environment[key]; }},
    set(key, value) {{ environment[String(key)] = String(value); }},
  }};

  function __format__(v) {{
    if (typeof v === "string") return v;
    if (v instanceof Error) return v.message ? v.name + ": " + v.message : String(v);
    try {{
      const j = JSON.stringify(v);
      return j === undefined ? String(v) : j;
    }} catch (_) {{ return String(v); }}
  }}
  function __logger__(level) {{
    return function () {{
      if (__logs__.length >= {MAX_LOG_ENTRIES}) return;
      const text = Array.prototype.map.call(arguments, __format__).join(" ");
      __logs__.push({{ level, text: text.length > {MAX_LOG_LENGTH} ? text.slice(0, {MAX_LOG_LENGTH}) + "…" : text }});
    }};
  }}
  const console = {{
    log: __logger__("log"),
    debug: __logger__("log"),
    info: __logger__("info"),
    warn: __logger__("warn"),
    error: __logger__("error"),
  }};

  // A test fails by throwing; every test is collected rather than ending
  // the script. An async test is known only once its promise settles.
  function test(name, fn) {{
    const entry = {{ name: String(name), passed: false, message: "" }};
    __tests__.push(entry);
    const pass = () => {{ entry.passed = true; entry.message = ""; }};
    const fail = (e) => {{ entry.message = (e && e.message) ? String(e.message) : String(e); }};
    try {{
      const returned = fn();
      if (returned && typeof returned.then === "function") {{
        entry.message = "The async test never finished.";
        returned.then(pass, fail);
      }} else {{
        pass();
      }}
    }} catch (e) {{
      fail(e);
    }}
  }}

  function expect(actual) {{
    const show = (v) => {{ try {{ return JSON.stringify(v); }} catch (_) {{ return String(v); }} }};
    return {{
      toBe(expected) {{
        if (actual !== expected) throw new Error("expected " + show(expected) + " but got " + show(actual));
      }},
      toEqual(expected) {{
        if (JSON.stringify(actual) !== JSON.stringify(expected)) {{
          throw new Error("expected " + show(expected) + " but got " + show(actual));
        }}
      }},
      toContain(needle) {{
        const ok = typeof actual === "string"
          ? actual.indexOf(needle) !== -1
          : Array.isArray(actual) && actual.indexOf(needle) !== -1;
        if (!ok) throw new Error(show(actual) + " does not contain " + show(needle));
      }},
      toBeTruthy() {{
        if (!actual) throw new Error("expected a truthy value, got " + show(actual));
      }},
    }};
  }}

  // What to draw from the response: the last call wins.
  const __visual__ = {{ value: null }};
  const visualize = (function () {{
    const record = (kind) => (rows, options) => {{
      __visual__.value = {{ kind, rows: rows === undefined ? null : rows, options: options || {{}} }};
    }};
    return Object.freeze({{
      table: record("table"),
      bar: record("bar"),
      line: record("line"),
      pie: record("pie"),
      clear() {{ __visual__.value = null; }},
    }});
  }})();

{pm}
  function __run__() {{
{source}
  }}
  const envelope = {{ threw: false, tests: __tests__, logs: __logs__, environment }};
  try {{
    const result = __run__();
    const out = (result === undefined || result === null) ? {{}} : result;
    // pm.request.headers.add() and the old tests["name"] = passed.
    if (Object.keys(__pmHeaders__).length && out && typeof out === "object" && !Array.isArray(out)) {{
      out.headers = Object.assign({{}}, __pmHeaders__, out.headers || {{}});
    }}
    for (const name of Object.keys(tests)) {{
      __tests__.push({{ name, passed: !!tests[name], message: tests[name] ? "" : "failed" }});
    }}
    try {{
      JSON.stringify(out);
      envelope.value = out;
    }} catch (_) {{
      envelope.unserializable = true;
    }}
  }} catch (e) {{
    envelope.threw = true;
    envelope.thrown = (e && typeof e === "object" && typeof e.message === "string") ? e.message : e;
  }}
  return function () {{
    try {{
      envelope.visual = __visual__.value;
      JSON.stringify(envelope.visual);
    }} catch (_) {{
      envelope.visual = {{ kind: "unserializable" }};
    }}
    try {{
      return JSON.stringify(envelope);
    }} catch (_) {{
      envelope.thrown = String(envelope.thrown);
      envelope.value = undefined;
      envelope.unserializable = true;
      return JSON.stringify(envelope);
    }}
  }};
}})()
"#,
        pm = include_str!("script_pm.js"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> RequestContext {
        RequestContext {
            method: "GET".into(),
            url: "https://api.test/users".into(),
            environment: [("token".to_owned(), "old".to_owned()), ("n".to_owned(), "1".to_owned())].into(),
            ..RequestContext::default()
        }
    }

    fn response(body: &str) -> ResponseContext {
        ResponseContext { status: Some(200), ok: true, body: body.into(), ..ResponseContext::default() }
    }

    #[test]
    fn pre_request_sets_headers_and_variables() {
        let out = run_pre(
            r#"
            console.log("sending", request.method, { n: 1 });
            environment.token = "new";
            env.set("stamp", 42);
            environment.n = "1";
            return { headers: { "X-Sig": request.url.length + "" }, environment: { extra: "yes" } };
            "#,
            &request(),
        );
        assert_eq!(out.error, None);
        assert_eq!(out.headers, [("X-Sig".to_owned(), "22".to_owned())]);
        assert_eq!(
            out.environment,
            [("extra", "yes"), ("stamp", "42"), ("token", "new")].map(|(k, v)| (k.to_owned(), v.to_owned())).to_vec()
        );
        assert_eq!(out.logs, [LogEntry { level: LogLevel::Log, text: r#"sending GET {"n":1}"#.into() }]);
    }

    #[test]
    fn post_response_tests_survive_a_throw() {
        let out = run_post(
            r#"
            test("status", () => expect(response.status).toBe(200));
            test("count", () => expect(response.json().count).toBe(4));
            test("async", async () => { await null; expect([1, 2]).toContain(2); });
            environment.count = response.json().count;
            throw new Error("boom");
            "#,
            &request(),
            &response(r#"{"count":3}"#),
        );
        assert_eq!(out.error.as_deref(), Some("boom"));
        let tests: Vec<_> = out.tests.iter().map(|t| (t.name.as_str(), t.passed, t.message.as_str())).collect();
        assert_eq!(tests, [("status", true, ""), ("count", false, "expected 4 but got 3"), ("async", true, "")]);
        // A throw drops variables: the script didn't finish.
        assert!(out.environment.is_empty());
    }

    #[test]
    fn says_when_the_body_isnt_json() {
        let out = run_post("response.json();", &request(), &response("<html>"));
        assert_eq!(out.error.as_deref(), Some("response.json(): the response body isn't JSON"));
        let out = run_post("response.json();", &request(), &response(""));
        assert_eq!(out.error.as_deref(), Some("response.json(): the response body is empty"));
    }

    #[test]
    fn reports_bad_scripts() {
        let syntax = run_pre("return {", &request());
        assert!(syntax.error.is_some_and(|e| !e.is_empty()));
        let bad = run_pre("return { headers: { a: 1 } }", &request());
        assert_eq!(bad.error.as_deref(), Some("The returned `headers` must map names to strings."));
        let array = run_pre("return [1]", &request());
        assert_eq!(array.error.as_deref(), Some("A script must return a plain object, or nothing."));
        let thrown = run_pre("throw 'plain'", &request());
        assert_eq!(thrown.error.as_deref(), Some("plain"));
    }

    #[test]
    fn has_no_ambient_capabilities() {
        let out = run_pre("return { environment: { t: typeof fetch + typeof require + typeof std } }", &request());
        assert_eq!(out.environment, [("t".to_owned(), "undefinedundefinedundefined".to_owned())]);
    }

    #[test]
    fn crypto_helpers_hash_sign_and_encode() {
        let out = run_pre(
            r#"return { environment: {
                sha: crypto.sha256("abc"),
                md5: crypto.md5("abc"),
                sha1: crypto.sha1("abc", "base64"),
                hmac: crypto.hmacSha256("key", "The quick brown fox jumps over the lazy dog"),
                b64: btoa("hé"),
                back: atob("aMOp"),
                url: crypto.base64UrlEncode("??>"),
                id: uuid(),
                hex: crypto.randomHex(4),
                empty: crypto.md5(null),
                obj: String(crypto.sha256({ a: 1 }) === crypto.sha256('{"a":1}')),
            } }"#,
            &request(),
        );
        assert_eq!(out.error, None);
        let get = |k: &str| out.environment.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone()).unwrap();
        assert_eq!(get("sha"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(get("md5"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(get("sha1"), "qZk+NkcGgWq6PiVxeFDCbJzQ2J0=");
        assert_eq!(get("hmac"), "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8");
        assert_eq!(get("b64"), "aMOp");
        assert_eq!(get("back"), "hé");
        assert_eq!(get("url"), "Pz8-");
        assert_eq!(get("id").len(), 36);
        assert_eq!(get("hex").len(), 8);
        assert_eq!(get("obj"), "true");
        assert_eq!(get("empty"), "d41d8cd98f00b204e9800998ecf8427e");
    }

    #[test]
    fn fake_data_and_replace_in() {
        let out = run_pre(
            r#"return { environment: {
                email: fake("randomEmail"),
                name: fake("$randomFirstName"),
                line: replaceIn("Hi {{token}}, id {{$randomInt}}, keep {{missing}}"),
            } }"#,
            &request(),
        );
        assert_eq!(out.error, None);
        let get = |k: &str| out.environment.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone()).unwrap();
        assert!(get("email").contains("@example."));
        assert!(!get("name").is_empty());
        let line = get("line");
        assert!(line.starts_with("Hi old, id ") && line.ends_with(", keep {{missing}}"), "{line}");
        let err = run_pre(r#"fake("nope")"#, &request()).error.unwrap();
        assert!(err.contains("there's no $nope"), "{err}");
    }

    #[test]
    fn crypto_helpers_say_what_went_wrong() {
        let out = run_pre(r#"crypto.sha256("x", "bin")"#, &request());
        assert!(out.error.as_deref().unwrap_or_default().contains("unknown encoding \"bin\""), "{:?}", out.error);
        let out = run_pre("atob('%%%')", &request());
        assert!(out.error.as_deref().unwrap_or_default().contains("isn't Base64"), "{:?}", out.error);
        assert_eq!(digest("sha512", None, "", None).unwrap().len(), 128);
    }

    #[test]
    fn stops_runaway_scripts() {
        let started = Instant::now();
        let out = run_pre("while (true) {}", &request());
        assert_eq!(out.error.as_deref(), Some("The script timed out after 2s."));
        assert!(started.elapsed() < TIMEOUT + Duration::from_secs(2));
    }

    #[test]
    fn names_the_postman_calls_that_dont_run_here() {
        let source = "// pm.sendRequest in a comment\nconst x = require('lodash');\npm.sendRequest(url, cb);\npm.test('a', () => {});\npostman.setNextRequest(null);";
        assert_eq!(postman_gaps(source), ["require()", "pm.sendRequest", "setNextRequest"]);
        assert!(postman_gaps("pm.test('ok', () => pm.response.to.be.ok);").is_empty());
    }

    #[test]
    fn hands_back_what_to_draw() {
        use crate::visual::{ChartKind, Visual};
        let response =
            ResponseContext { body: r#"[{"m":"GET","n":2},{"m":"POST","n":5}]"#.into(), ..Default::default() };
        let out =
            run_post("visualize.bar(response.json(), { x: 'm', y: 'n', title: 'By method' })", &request(), &response);
        assert_eq!(
            out.visual,
            Some(Visual::Chart {
                kind: ChartKind::Bar,
                title: "By method".into(),
                points: vec![("GET".into(), 2.), ("POST".into(), 5.)]
            })
        );
        let out =
            run_post("pm.visualizer.set('<b>{{n}}</b>', { n: pm.response.json().length })", &request(), &response);
        assert!(
            matches!(out.visual, Some(Visual::Html { ref template, ref data }) if template == "<b>{{n}}</b>" && data["n"] == 2)
        );
        let out = run_post("visualize.line(response.json())", &request(), &response);
        assert_eq!(out.visual, None);
        assert!(out.logs[0].text.contains("x: \"name\""));
        assert_eq!(run_post("visualize.table([1]); visualize.clear()", &request(), &response).visual, None);
    }

    fn names(out: &Outcome) -> Vec<(&str, bool, &str)> {
        out.tests.iter().map(|t| (t.name.as_str(), t.passed, t.message.as_str())).collect()
    }

    #[test]
    fn runs_postman_test_scripts() {
        let mut res = response(r#"{"id":7,"name":"Ann","tags":["a","b"],"user":{"role":"admin"}}"#);
        res.status_text = "OK".into();
        res.duration_ms = 120;
        res.headers = [("Content-Type".to_owned(), "application/json".to_owned())].into();
        let out = run_post(
            r#"
            pm.test("Status code is 200", function () { pm.response.to.have.status(200); });
            pm.test("named status", () => pm.response.to.have.status("OK"));
            pm.test("is ok", () => { pm.response.to.be.ok; pm.response.to.be.success; pm.response.to.be.json; });
            pm.test("header", () => pm.response.to.have.header("content-type"));
            pm.test("fast", () => pm.expect(pm.response.responseTime).to.be.below(200));
            const json = pm.response.json();
            pm.test("body", function () {
                pm.expect(json.id).to.eql(7);
                pm.expect(json.name).to.be.a("string").and.to.equal("Ann");
                pm.expect(json).to.have.property("tags").that.has.lengthOf(2);
                pm.expect(json.tags).to.include("b");
                pm.expect(json).to.have.nested.property("user.role", "admin");
                pm.expect(json).to.include.keys("id", "name");
                pm.expect(json.tags).to.have.length.above(1);
                pm.expect(json.missing).to.not.exist;
                pm.expect([]).to.be.empty;
                pm.expect(json.user).to.deep.equal({ role: "admin" });
                pm.expect(json.id).to.be.oneOf([1, 7]);
                pm.expect(pm.response.text()).to.match(/Ann/);
                pm.response.to.have.jsonBody("user.role", "admin");
            });
            pm.test("fails", () => pm.expect(json.id, "the id").to.equal(8));
            pm.test("not", () => pm.response.to.not.have.status(404));
            pm.environment.set("userId", json.id);
            pm.collectionVariables.set("who", json.name);
            postman.setEnvironmentVariable("old", "style");
            tests["legacy passes"] = responseCode.code === 200;
            tests["legacy fails"] = JSON.parse(responseBody).id === 1;
            "#,
            &request(),
            &res,
        );
        assert_eq!(out.error, None);
        assert_eq!(
            names(&out),
            [
                ("Status code is 200", true, ""),
                ("named status", true, ""),
                ("is ok", true, ""),
                ("header", true, ""),
                ("fast", true, ""),
                ("body", true, ""),
                ("fails", false, "the id: expected 7 to equal 8"),
                ("not", true, ""),
                ("legacy passes", true, ""),
                ("legacy fails", false, "failed"),
            ]
        );
        assert_eq!(
            out.environment,
            [("old", "style"), ("userId", "7"), ("who", "Ann")].map(|(k, v)| (k.to_owned(), v.to_owned())).to_vec()
        );
    }

    #[test]
    fn postman_failures_say_what_was_expected() {
        let out = run_post(
            r#"
            pm.test("status", () => pm.response.to.have.status(201));
            pm.test("prop", () => pm.expect({ a: 1 }).to.have.property("b"));
            pm.test("len", () => pm.expect([1]).to.have.lengthOf(2));
            "#,
            &request(),
            &response("{}"),
        );
        assert_eq!(
            names(&out),
            [
                ("status", false, "expected response to have status 201 but got 200"),
                ("prop", false, r#"expected {"a":1} to have property 'b'"#),
                ("len", false, "expected [1] to have a length of 2 but got 1"),
            ]
        );
    }

    #[test]
    fn postman_pre_request_scripts_set_headers_and_variables() {
        let mut req = request();
        req.headers = [("Accept".to_owned(), "*/*".to_owned())].into();
        let out = run_pre(
            r#"
            const ts = Date.now();
            pm.request.headers.add({ key: "X-Signature", value: CryptoSign("k") });
            pm.request.headers.upsert({ key: "Accept", value: "application/json" });
            pm.environment.set("host", pm.request.url.getHost());
            pm.variables.set("seen", pm.request.headers.get("accept"));
            function CryptoSign(key) { return crypto.hmacSha256(key, pm.request.method); }
            "#,
            &req,
        );
        assert_eq!(out.error, None);
        assert_eq!(
            out.headers,
            [
                ("X-Signature".to_owned(), digest("sha256", Some("k"), "GET", None).unwrap()),
                ("Accept".to_owned(), "application/json".to_owned()),
            ]
        );
        assert_eq!(
            out.environment,
            [("host", "api.test"), ("seen", "application/json")].map(|(k, v)| (k.to_owned(), v.to_owned())).to_vec()
        );
    }
}
