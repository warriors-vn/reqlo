  // Postman's `pm` API over the same request, response and variables, so a
  // script brought over from Postman runs as written. Every variable scope
  // reads and writes the one set of variables a Reqlo request resolves with.
  const __pmHeaders__ = {};
  const pm = (function () {
    const show = (v) => {
      if (typeof v === "string") return "'" + v + "'";
      try { const j = JSON.stringify(v); return j === undefined ? String(v) : j; } catch (_) { return String(v); }
    };
    const typeOf = (v) => {
      if (v === null) return "null";
      if (Array.isArray(v)) return "array";
      if (v instanceof RegExp) return "regexp";
      if (v instanceof Date) return "date";
      return typeof v;
    };
    const deepEqual = (a, b) => {
      if (a === b) return true;
      if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) return a !== a && b !== b;
      if (Array.isArray(a) !== Array.isArray(b)) return false;
      const ka = Object.keys(a), kb = Object.keys(b);
      if (ka.length !== kb.length) return false;
      return ka.every((k) => Object.prototype.hasOwnProperty.call(b, k) && deepEqual(a[k], b[k]));
    };
    const sizeOf = (v) => {
      if (v === null || v === undefined) return undefined;
      if (typeof v === "string" || Array.isArray(v)) return v.length;
      if (v instanceof Map || v instanceof Set) return v.size;
      if (typeof v === "object") return Object.keys(v).length;
      return undefined;
    };

    // A chai-style `expect`: the chain words are no-ops, `not` and `deep`
    // are flags, and each assertion throws when it doesn't hold.
    function Assertion(actual, flags) {
      this._actual = actual;
      this._flags = flags || {};
    }
    const A = Assertion.prototype;
    const chain = ["to", "be", "been", "is", "that", "which", "and", "has", "have", "with", "at", "of", "same", "but", "does", "still", "also"];
    for (const word of chain) Object.defineProperty(A, word, { get() { return this; } });
    const flag = (name) => ({ get() { this._flags[name] = true; return this; } });
    Object.defineProperty(A, "not", flag("negate"));
    Object.defineProperty(A, "deep", flag("deep"));
    Object.defineProperty(A, "nested", flag("nested"));
    Object.defineProperty(A, "own", flag("own"));
    Object.defineProperty(A, "any", flag("any"));
    Object.defineProperty(A, "all", flag("all"));
    A._assert = function (ok, message, negated) {
      if (this._flags.negate ? ok : !ok) {
        throw new Error(this._flags.negate ? negated : message);
      }
      return this;
    };
    const property = (o, path, nested) => {
      if (!nested) return { has: o !== null && o !== undefined && path in Object(o), value: o == null ? undefined : o[path] };
      let cur = o;
      for (const part of String(path).replace(/\[(\w+)\]/g, ".$1").split(".")) {
        if (cur === null || cur === undefined || !(part in Object(cur))) return { has: false, value: undefined };
        cur = cur[part];
      }
      return { has: true, value: cur };
    };
    const getters = {
      ok() { return this._assert(!!this._actual, "expected " + show(this._actual) + " to be truthy", "expected " + show(this._actual) + " to be falsy"); },
      true() { return this._assert(this._actual === true, "expected " + show(this._actual) + " to be true", "expected " + show(this._actual) + " not to be true"); },
      false() { return this._assert(this._actual === false, "expected " + show(this._actual) + " to be false", "expected " + show(this._actual) + " not to be false"); },
      null() { return this._assert(this._actual === null, "expected " + show(this._actual) + " to be null", "expected value not to be null"); },
      undefined() { return this._assert(this._actual === undefined, "expected " + show(this._actual) + " to be undefined", "expected value not to be undefined"); },
      NaN() { return this._assert(Number.isNaN(this._actual), "expected " + show(this._actual) + " to be NaN", "expected value not to be NaN"); },
      exist() { return this._assert(this._actual !== null && this._actual !== undefined, "expected " + show(this._actual) + " to exist", "expected " + show(this._actual) + " not to exist"); },
      empty() {
        const n = sizeOf(this._actual);
        return this._assert(n === 0, "expected " + show(this._actual) + " to be empty", "expected " + show(this._actual) + " not to be empty");
      },
    };
    for (const name of Object.keys(getters)) Object.defineProperty(A, name, { get: getters[name] });
    A.a = A.an = function (type) {
      const t = String(type).toLowerCase();
      return this._assert(typeOf(this._actual) === t, "expected " + show(this._actual) + " to be a " + t, "expected " + show(this._actual) + " not to be a " + t);
    };
    A.equal = A.equals = A.eq = function (expected) {
      if (this._flags.deep) return this.eql(expected);
      return this._assert(this._actual === expected, "expected " + show(this._actual) + " to equal " + show(expected), "expected " + show(this._actual) + " not to equal " + show(expected));
    };
    A.eql = A.eqls = function (expected) {
      return this._assert(deepEqual(this._actual, expected), "expected " + show(this._actual) + " to deeply equal " + show(expected), "expected " + show(this._actual) + " not to deeply equal " + show(expected));
    };
    A.include = A.includes = A.contain = A.contains = function (needle) {
      const a = this._actual;
      let ok;
      if (typeof a === "string") ok = a.indexOf(needle) !== -1;
      else if (Array.isArray(a)) ok = a.some((x) => (this._flags.deep ? deepEqual(x, needle) : x === needle));
      else if (a && typeof a === "object" && needle && typeof needle === "object") ok = Object.keys(needle).every((k) => deepEqual(a[k], needle[k]));
      else ok = false;
      return this._assert(ok, "expected " + show(a) + " to include " + show(needle), "expected " + show(a) + " not to include " + show(needle));
    };
    const compare = (word, test) => function (n) {
      return this._assert(test(this._actual, n), "expected " + show(this._actual) + " to be " + word + " " + show(n), "expected " + show(this._actual) + " not to be " + word + " " + show(n));
    };
    A.above = A.gt = A.greaterThan = compare("above", (a, n) => a > n);
    A.least = A.gte = A.greaterThanOrEqual = compare("at least", (a, n) => a >= n);
    A.below = A.lt = A.lessThan = compare("below", (a, n) => a < n);
    A.most = A.lte = A.lessThanOrEqual = compare("at most", (a, n) => a <= n);
    A.within = function (lo, hi) {
      return this._assert(this._actual >= lo && this._actual <= hi, "expected " + show(this._actual) + " to be within " + lo + ".." + hi, "expected " + show(this._actual) + " not to be within " + lo + ".." + hi);
    };
    A.closeTo = A.approximately = function (n, delta) {
      return this._assert(Math.abs(this._actual - n) <= delta, "expected " + show(this._actual) + " to be close to " + n + " +/- " + delta, "expected " + show(this._actual) + " not to be close to " + n);
    };
    A.lengthOf = function (n) {
      const size = sizeOf(this._actual);
      return this._assert(size === n, "expected " + show(this._actual) + " to have a length of " + n + " but got " + size, "expected " + show(this._actual) + " not to have a length of " + n);
    };
    // `length` reads as a chain word before above/below and as an
    // assertion when called.
    Object.defineProperty(A, "length", {
      get() {
        const self = this;
        const fn = function (n) { return self.lengthOf(n); };
        for (const k of ["above", "below", "least", "most", "within", "gt", "lt", "gte", "lte"]) {
          fn[k] = function () { const sub = new Assertion(sizeOf(self._actual), self._flags); return sub[k].apply(sub, arguments); };
        }
        return fn;
      },
    });
    A.property = function (name, value) {
      const found = property(this._actual, name, this._flags.nested);
      if (arguments.length < 2) {
        this._assert(found.has, "expected " + show(this._actual) + " to have property '" + name + "'", "expected " + show(this._actual) + " not to have property '" + name + "'");
        return this._flags.negate ? this : new Assertion(found.value, {});
      }
      const same = this._flags.deep ? deepEqual(found.value, value) : found.value === value;
      return this._assert(found.has && same, "expected " + show(this._actual) + " to have property '" + name + "' of " + show(value) + (found.has ? ", but got " + show(found.value) : ""), "expected " + show(this._actual) + " not to have property '" + name + "' of " + show(value));
    };
    A.ownProperty = A.haveOwnProperty = function (name) {
      const ok = this._actual != null && Object.prototype.hasOwnProperty.call(this._actual, name);
      return this._assert(ok, "expected " + show(this._actual) + " to have own property '" + name + "'", "expected " + show(this._actual) + " not to have own property '" + name + "'");
    };
    A.keys = A.key = function () {
      const want = Array.isArray(arguments[0]) ? arguments[0] : Array.prototype.slice.call(arguments);
      const have = this._actual && typeof this._actual === "object" ? Object.keys(this._actual) : [];
      const ok = this._flags.any
        ? want.some((k) => have.indexOf(k) !== -1)
        : want.every((k) => have.indexOf(k) !== -1) && (this._flags.contain || have.length === want.length);
      return this._assert(ok, "expected " + show(this._actual) + " to have keys " + show(want), "expected " + show(this._actual) + " not to have keys " + show(want));
    };
    A.match = A.matches = function (re) {
      return this._assert(re.test(String(this._actual)), "expected " + show(this._actual) + " to match " + re, "expected " + show(this._actual) + " not to match " + re);
    };
    A.string = function (needle) {
      return this._assert(String(this._actual).indexOf(needle) !== -1, "expected " + show(this._actual) + " to contain " + show(needle), "expected " + show(this._actual) + " not to contain " + show(needle));
    };
    A.oneOf = function (list) {
      const ok = list.some((x) => (this._flags.deep ? deepEqual(x, this._actual) : x === this._actual));
      return this._assert(ok, "expected " + show(this._actual) + " to be one of " + show(list), "expected " + show(this._actual) + " not to be one of " + show(list));
    };
    A.members = function (list) {
      const a = Array.isArray(this._actual) ? this._actual : [];
      const has = (x) => a.some((y) => deepEqual(x, y));
      const ok = list.every(has) && (this._flags.include || a.length === list.length);
      return this._assert(ok, "expected " + show(a) + " to have the members " + show(list), "expected " + show(a) + " not to have the members " + show(list));
    };
    A.instanceOf = A.instanceof = function (ctor) {
      return this._assert(this._actual instanceof ctor, "expected " + show(this._actual) + " to be an instance of " + (ctor && ctor.name), "expected " + show(this._actual) + " not to be an instance of " + (ctor && ctor.name));
    };
    A.satisfy = A.satisfies = function (fn) {
      return this._assert(!!fn(this._actual), "expected " + show(this._actual) + " to satisfy the function", "expected " + show(this._actual) + " not to satisfy the function");
    };
    A.throw = A.throws = A.Throw = function (expected) {
      let threw = false, error;
      try { this._actual(); } catch (e) { threw = true; error = e; }
      let ok = threw;
      if (threw && expected !== undefined) {
        const message = error && error.message !== undefined ? String(error.message) : String(error);
        ok = expected instanceof RegExp ? expected.test(message) : typeof expected === "string" ? message.indexOf(expected) !== -1 : error instanceof expected;
      }
      return this._assert(ok, "expected the function to throw" + (expected !== undefined ? " " + show(String(expected)) : ""), "expected the function not to throw");
    };
    // `include` and `contain` also read as flags before keys/members.
    for (const word of ["include", "contain"]) {
      const fn = A[word];
      Object.defineProperty(A, word, {
        get() {
          const self = this;
          const call = function (needle) { return fn.call(self, needle); };
          call.keys = call.key = function () { self._flags.contain = true; return A.keys.apply(self, arguments); };
          call.members = function (list) { self._flags.include = true; return A.members.call(self, list); };
          return call;
        },
      });
    }

    // Assertions on the response itself: pm.response.to.have.status(200).
    const statusText = {
      200: "OK", 201: "Created", 202: "Accepted", 204: "No Content", 301: "Moved Permanently", 302: "Found",
      304: "Not Modified", 400: "Bad Request", 401: "Unauthorized", 403: "Forbidden", 404: "Not Found",
      405: "Method Not Allowed", 409: "Conflict", 422: "Unprocessable Entity", 429: "Too Many Requests",
      500: "Internal Server Error", 502: "Bad Gateway", 503: "Service Unavailable", 504: "Gateway Timeout",
    };
    const responseAssertions = (res) => {
      function R(flags) { this._flags = flags; }
      const P = R.prototype;
      for (const word of chain) Object.defineProperty(P, word, { get() { return this; } });
      Object.defineProperty(P, "not", { get() { return new R({ negate: !this._flags.negate }); } });
      P._assert = A._assert;
      P.status = function (expected) {
        const ok = typeof expected === "number" ? res.code === expected : String(res.status).toLowerCase() === String(expected).toLowerCase();
        return this._assert(ok, "expected response to have status " + show(expected) + " but got " + res.code, "expected response not to have status " + show(expected));
      };
      P.header = function (name, value) {
        const actual = res.headers.get(name);
        const ok = actual !== undefined && (arguments.length < 2 || String(actual) === String(value));
        return this._assert(ok, "expected response to have header " + name + (arguments.length > 1 ? ": " + value : ""), "expected response not to have header " + name);
      };
      P.body = function (expected) {
        const text = res.text();
        const ok = arguments.length === 0 ? text.length > 0 : expected instanceof RegExp ? expected.test(text) : typeof expected === "string" ? text === expected : deepEqual(safeJson(text), expected);
        return this._assert(ok, "expected response body " + (arguments.length ? "to match " + show(expected) : "not to be empty"), "expected response body " + (arguments.length ? "not to match " + show(expected) : "to be empty"));
      };
      P.jsonBody = function (path, value) {
        const body = safeJson(res.text());
        if (arguments.length === 0) return this._assert(body !== undefined, "expected response to have a JSON body", "expected response not to have a JSON body");
        if (typeof path !== "string") return this._assert(deepEqual(body, path), "expected the JSON body to equal " + show(path), "expected the JSON body not to equal " + show(path));
        const found = property(body, path, true);
        const ok = found.has && (arguments.length < 2 || deepEqual(found.value, value));
        return this._assert(ok, "expected the JSON body to have " + path + (arguments.length > 1 ? " of " + show(value) : ""), "expected the JSON body not to have " + path);
      };
      P.responseTime = function () { return new Assertion(res.responseTime, this._flags); };
      const range = (name, test) => Object.defineProperty(P, name, {
        get() { return this._assert(test(res.code), "expected response to be " + name + " but got " + res.code, "expected response not to be " + name); },
      });
      range("ok", (c) => c === 200);
      range("success", (c) => c >= 200 && c < 300);
      range("info", (c) => c >= 100 && c < 200);
      range("redirection", (c) => c >= 300 && c < 400);
      range("clientError", (c) => c >= 400 && c < 500);
      range("serverError", (c) => c >= 500);
      range("error", (c) => c >= 400);
      range("accepted", (c) => c === 202);
      range("badRequest", (c) => c === 400);
      range("unauthorized", (c) => c === 401);
      range("forbidden", (c) => c === 403);
      range("notFound", (c) => c === 404);
      range("rateLimited", (c) => c === 429);
      Object.defineProperty(P, "json", {
        get() {
          const ok = /json/i.test(res.headers.get("content-type") || "") || safeJson(res.text()) !== undefined;
          return this._assert(ok, "expected response to be JSON", "expected response not to be JSON");
        },
      });
      Object.defineProperty(P, "withBody", { get() { return this.body(); } });
      return R;
    };
    const safeJson = (text) => { try { return JSON.parse(text); } catch (_) { return undefined; } };

    const headerList = (map) => {
      const list = {
        get(name) {
          const want = String(name).toLowerCase();
          for (const k of Object.keys(map)) if (k.toLowerCase() === want) return map[k];
          return undefined;
        },
        has(name) { return list.get(name) !== undefined; },
        toObject() { return Object.assign({}, map); },
        all() { return Object.keys(map).map((key) => ({ key, value: map[key] })); },
        each(fn) { list.all().forEach(fn); },
        count() { return Object.keys(map).length; },
      };
      return list;
    };

    const scope = {
      get(key) { return environment[key]; },
      set(key, value) { environment[String(key)] = typeof value === "string" ? value : typeof value === "object" ? JSON.stringify(value) : String(value); },
      has(key) { return Object.prototype.hasOwnProperty.call(environment, key); },
      unset(key) { delete environment[key]; },
      clear() {},
      toObject() { return Object.assign({}, environment); },
      replaceIn: (text) => replaceIn(text),
    };

    const requestHeaders = Object.assign({}, request.headers || {});
    const outgoing = headerList(requestHeaders);
    const setHeader = (key, value) => {
      for (const k of Object.keys(requestHeaders)) if (k.toLowerCase() === String(key).toLowerCase()) delete requestHeaders[k];
      requestHeaders[key] = String(value);
      __pmHeaders__[key] = String(value);
    };
    outgoing.add = outgoing.upsert = function (header, value) {
      if (header && typeof header === "object") setHeader(header.key, header.value);
      else setHeader(header, value);
    };
    outgoing.remove = function (name) {
      for (const k of Object.keys(requestHeaders)) if (k.toLowerCase() === String(name).toLowerCase()) delete requestHeaders[k];
    };
    const url = String(request.url || "");
    const urlObject = {
      toString: () => url,
      getHost() { const m = url.match(/^[a-z]+:\/\/([^/:?#]+)/i); return m ? m[1] : ""; },
      getPath() { const m = url.match(/^[a-z]+:\/\/[^/?#]*([^?#]*)/i); return m ? m[1] || "/" : ""; },
      getQueryString() { const i = url.indexOf("?"); return i === -1 ? "" : url.slice(i + 1).split("#")[0]; },
    };
    const pmRequest = {
      url: urlObject,
      method: request.method,
      headers: outgoing,
      body: { mode: "raw", raw: request.body == null ? "" : request.body, toString() { return this.raw; } },
    };

    let pmResponse;
    if (response) {
      const res = {
        code: response.status || 0,
        status: response.statusText || statusText[response.status] || "",
        responseTime: response.durationMs,
        responseSize: (response.body || "").length,
        headers: headerList(response.headers || {}),
        text: () => String(response.body ?? ""),
        json: () => response.json(),
      };
      const R = responseAssertions(res);
      Object.defineProperty(res, "to", { get() { return new R({}); } });
      Object.defineProperty(res, "not", { get() { return new R({ negate: true }); } });
      pmResponse = res;
    }

    const expect = (actual, message) => {
      const a = new Assertion(actual, {});
      if (message) {
        const assert = a._assert;
        a._assert = function (ok, m, n) { try { return assert.call(this, ok, m, n); } catch (e) { throw new Error(message + ": " + e.message); } };
      }
      return a;
    };
    expect.fail = (message) => { throw new Error(message || "expect.fail()"); };

    const pmTest = function (name, fn) { test(name, fn); return pmTest; };
    pmTest.skip = function () { return pmTest; };

    return {
      info: { eventName: response ? "test" : "prerequest", iteration: 0, iterationCount: 1, requestName: "", requestId: "" },
      environment: scope,
      collectionVariables: scope,
      globals: scope,
      variables: scope,
      iterationData: { get: (k) => environment[k], has: (k) => Object.prototype.hasOwnProperty.call(environment, k), toObject: () => Object.assign({}, environment) },
      request: pmRequest,
      response: pmResponse,
      test: pmTest,
      expect,
      sendRequest() {
        throw new Error("pm.sendRequest isn't supported yet: chain the request in the collection instead");
      },
      visualizer: {
        set(template, data) {
          __visual__.value = { kind: "html", template: String(template ?? ""), data: data === undefined ? null : data };
        },
        clear() { __visual__.value = null; },
      },
      cookies: { get: () => undefined, has: () => false, toObject: () => ({}) },
      execution: { skipRequest() {}, setNextRequest() {} },
      setNextRequest() {},
    };
  })();

  // The older Postman globals, still common in shared collections.
  const postman = {
    setEnvironmentVariable: (k, v) => pm.environment.set(k, v),
    getEnvironmentVariable: (k) => pm.environment.get(k),
    clearEnvironmentVariable: (k) => pm.environment.unset(k),
    setGlobalVariable: (k, v) => pm.globals.set(k, v),
    getGlobalVariable: (k) => pm.globals.get(k),
    clearGlobalVariable: (k) => pm.globals.unset(k),
    setNextRequest() {},
  };
  const tests = {};
  const responseBody = response ? String(response.body ?? "") : undefined;
  const responseCode = response ? { code: response.status || 0, name: response.statusText || "" } : undefined;
  const responseTime = response ? response.durationMs : undefined;
  const responseHeaders = response ? Object.assign({}, response.headers || {}) : undefined;
  const globals = environment;
  const data = environment;
