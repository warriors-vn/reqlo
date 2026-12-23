import { describe, expect, it } from "vitest";
import {
  buildResolvedRequestArtifacts,
  createEnvironmentMap,
  findMissingHostVariables,
  setHeader,
  mergeGlobalsIntoEnvironment,
  normalizeRequestUrl,
  resolveTemplate,
} from "./request-resolver";
import { NO_ANCESTORS } from "@/services/inheritance";
import { normalizeApiRequest, type Environment, type KV } from "@/services/db";

function makeKv(key: string, value: string, overrides: Partial<KV> = {}): KV {
  return { id: `${key}-id`, key, value, enabled: true, ...overrides };
}

function makeEnv(overrides: Partial<Environment> = {}): Environment {
  return {
    id: "env-1",
    workspaceId: "ws-1",
    name: "Local",
    variables: [],
    createdAt: 0,
    ...overrides,
  };
}

describe("mergeGlobalsIntoEnvironment", () => {
  it("returns the environment unchanged when there are no globals", () => {
    const env = makeEnv({ variables: [makeKv("a", "1")] });
    expect(mergeGlobalsIntoEnvironment(env, [])).toBe(env);
    expect(mergeGlobalsIntoEnvironment(null, [])).toBeNull();
  });

  it("synthesizes a minimal environment from globals alone when no environment is active", () => {
    const merged = mergeGlobalsIntoEnvironment(null, [makeKv("apiVersion", "v2")]);
    expect(merged).not.toBeNull();
    expect(merged!.variables).toEqual([makeKv("apiVersion", "v2")]);
    expect(createEnvironmentMap(merged).get("apiVersion")).toBe("v2");
  });

  it("merges globals into an existing environment's variables", () => {
    const env = makeEnv({ variables: [makeKv("token", "secret-abc")] });
    const merged = mergeGlobalsIntoEnvironment(env, [makeKv("apiVersion", "v2")]);
    const map = createEnvironmentMap(merged);
    expect(map.get("apiVersion")).toBe("v2");
    expect(map.get("token")).toBe("secret-abc");
  });

  it("lets an environment variable override a global with the same key", () => {
    const env = makeEnv({ variables: [makeKv("apiVersion", "v3-env-override")] });
    const merged = mergeGlobalsIntoEnvironment(env, [makeKv("apiVersion", "v2-global")]);
    expect(createEnvironmentMap(merged).get("apiVersion")).toBe("v3-env-override");
  });

  it("ignores disabled globals, matching createEnvironmentMap's own filtering", () => {
    const merged = mergeGlobalsIntoEnvironment(null, [makeKv("off", "x", { enabled: false })]);
    expect(createEnvironmentMap(merged).has("off")).toBe(false);
  });
});

describe("resolveTemplate", () => {
  const envMap = new Map([["HOST", "api.example.com"]]);

  it("substitutes a known variable and reports no misses", () => {
    const misses = new Set<string>();
    expect(resolveTemplate("https://{{HOST}}/todos", envMap, misses)).toBe(
      "https://api.example.com/todos",
    );
    expect([...misses]).toEqual([]);
  });

  // The empty substitution is deliberate — half-substituted output would be
  // worse — but it used to happen with no signal at all, so a request built
  // from a missing variable came back 200 and looked like a success.
  it("still substitutes an unknown variable with an empty string, but records the miss", () => {
    const misses = new Set<string>();
    expect(resolveTemplate("https://{{HOST}}/todos/{{TODO_ID}}", envMap, misses)).toBe(
      "https://api.example.com/todos/",
    );
    expect([...misses]).toEqual(["TODO_ID"]);
  });

  it("records every distinct missing key once, across repeated references", () => {
    const misses = new Set<string>();
    resolveTemplate("{{A}}/{{B}}/{{A}}", envMap, misses);
    expect([...misses].sort()).toEqual(["A", "B"]);
  });

  it("treats a variable explicitly set to an empty string as resolved, not missing", () => {
    const misses = new Set<string>();
    expect(resolveTemplate("x={{BLANK}}", new Map([["BLANK", ""]]), misses)).toBe("x=");
    expect([...misses]).toEqual([]);
  });

  it("works without a misses collector, for the preview/snippet callers", () => {
    expect(resolveTemplate("{{NOPE}}", envMap)).toBe("");
  });
});

describe("normalizeRequestUrl", () => {
  it("leaves a URL that already has a scheme alone", () => {
    expect(normalizeRequestUrl("https://api.example.com/todos")).toBe(
      "https://api.example.com/todos",
    );
    expect(normalizeRequestUrl("http://localhost:3000/api")).toBe("http://localhost:3000/api");
  });

  // Without this, fetch() resolves the bare host against the app's own origin
  // and returns reqlo's own 404 page as if the API had answered.
  it("prepends https:// to a bare host", () => {
    expect(normalizeRequestUrl("api.example.com/todos/1")).toBe("https://api.example.com/todos/1");
    expect(normalizeRequestUrl("jsonplaceholder.typicode.com")).toBe(
      "https://jsonplaceholder.typicode.com",
    );
  });

  // http, not https, for loopback — a local dev server almost never speaks
  // TLS. "localhost:8080" also has to survive the scheme check, which a bare
  // `scheme:` test would misread as scheme "localhost" + path "8080".
  it("prepends http:// to loopback hosts, with or without a port", () => {
    expect(normalizeRequestUrl("localhost:8080/health")).toBe("http://localhost:8080/health");
    expect(normalizeRequestUrl("localhost")).toBe("http://localhost");
    expect(normalizeRequestUrl("127.0.0.1:5173")).toBe("http://127.0.0.1:5173");
  });

  it("leaves an explicitly relative URL alone", () => {
    expect(normalizeRequestUrl("/api/todos")).toBe("/api/todos");
  });

  it("leaves a schemeless path with no host-looking first segment alone", () => {
    expect(normalizeRequestUrl("todos/1")).toBe("todos/1");
  });

  it("trims and passes an empty URL straight through", () => {
    expect(normalizeRequestUrl("   ")).toBe("");
    expect(normalizeRequestUrl("  api.example.com  ")).toBe("https://api.example.com");
  });
});

describe("header names are case-insensitive", () => {
  const build = (
    overrides: Parameters<typeof normalizeApiRequest>[0] extends infer T ? Partial<T> : never,
  ) =>
    buildResolvedRequestArtifacts(
      normalizeApiRequest({
        id: "r",
        workspaceId: "w",
        name: "n",
        method: "GET",
        url: "https://api.example.com",
        createdAt: 0,
        updatedAt: 0,
        ...overrides,
      }),
      null,
      NO_ANCESTORS,
    );

  it("replaces a header that differs from Bearer auth only in case", () => {
    const { resolvedHeaders } = build({
      headers: [{ id: "h", key: "authorization", value: "Bearer stale", enabled: true }],
      auth: { type: "bearer", token: "fresh" },
    });
    expect(resolvedHeaders).toEqual({ Authorization: "Bearer fresh" });
  });

  it("lets the later of two same-named headers win", () => {
    const { resolvedHeaders } = build({
      headers: [
        { id: "a", key: "X-Team", value: "one", enabled: true },
        { id: "b", key: "x-team", value: "two", enabled: true },
      ],
    });
    expect(resolvedHeaders).toEqual({ "x-team": "two" });
  });

  it("applies to an API key header too", () => {
    const { resolvedHeaders } = build({
      headers: [{ id: "h", key: "x-api-key", value: "old", enabled: true }],
      auth: { type: "api-key", key: "X-API-KEY", value: "new", addTo: "header" },
    });
    expect(resolvedHeaders).toEqual({ "X-API-KEY": "new" });
  });

  it("setHeader leaves unrelated headers alone", () => {
    const headers = { Accept: "*/*", accept: "text/plain", Other: "1" };
    setHeader(headers, "ACCEPT", "application/json");
    expect(headers).toEqual({ Other: "1", ACCEPT: "application/json" });
  });
});

describe("findMissingHostVariables", () => {
  it("names a variable that left the URL without a host", () => {
    expect(findMissingHostVariables("{{baseUrl}}/users", "/users", ["baseUrl"])).toEqual([
      "baseUrl",
    ]);
  });

  it("is empty when the URL still has a scheme, even with a missing path variable", () => {
    expect(findMissingHostVariables("https://a.io/{{id}}", "https://a.io/", ["id"])).toEqual([]);
  });

  it("leaves an explicit relative URL alone, and ignores variables not in the URL", () => {
    expect(findMissingHostVariables("/users", "/users", [])).toEqual([]);
    expect(findMissingHostVariables("/users", "/users", ["bodyVar"])).toEqual([]);
  });
});

describe("basic auth encoding", () => {
  it("encodes non-Latin-1 credentials as UTF-8 instead of throwing", () => {
    const request = normalizeApiRequest({
      id: "r",
      workspaceId: "ws-1",
      name: "Req",
      method: "GET",
      url: "https://api.example.com",
      auth: { type: "basic", username: "tuấn", password: "mật khẩu" },
      createdAt: 0,
      updatedAt: 0,
    });
    const { resolvedHeaders } = buildResolvedRequestArtifacts(request, null, NO_ANCESTORS);
    expect(resolvedHeaders.Authorization).toBe(
      `Basic ${Buffer.from("tuấn:mật khẩu", "utf8").toString("base64")}`,
    );
  });
});
