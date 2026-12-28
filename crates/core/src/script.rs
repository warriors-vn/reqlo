//! Request scripts, as in the web build's scripting.ts: JavaScript run in a
//! QuickJS sandbox with nothing bound into it, so a script can't reach the
//! network, the disk or app data beyond what it is handed.
//!
//! Both phases share one harness. A pre-request script sees the request
//! about to go out and may return headers to set and variables to save; a
//! post-response script also sees the response and can declare tests.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use rquickjs::{CatchResultExt, CaughtError, Context, Function, Runtime};
use serde::{Deserialize, Serialize};
use serde_json::Value;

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

#[derive(Debug, Clone, PartialEq, Deserialize)]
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

  function __run__() {{
{source}
  }}
  const envelope = {{ threw: false, tests: __tests__, logs: __logs__, environment }};
  try {{
    const result = __run__();
    const out = (result === undefined || result === null) ? {{}} : result;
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
      return JSON.stringify(envelope);
    }} catch (_) {{
      envelope.thrown = String(envelope.thrown);
      envelope.value = undefined;
      envelope.unserializable = true;
      return JSON.stringify(envelope);
    }}
  }};
}})()
"#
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
    fn stops_runaway_scripts() {
        let started = Instant::now();
        let out = run_pre("while (true) {}", &request());
        assert_eq!(out.error.as_deref(), Some("The script timed out after 2s."));
        assert!(started.elapsed() < TIMEOUT + Duration::from_secs(2));
    }
}
