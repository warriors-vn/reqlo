import { describe, expect, it } from "vitest";
import { evaluateAssertions, hasStatusAssertion } from "@/services/assertions";
import type { AssertionRule } from "@/services/db";
import type { ExecutionResult } from "@/services/execution";
import { MAX_RESPONSE_RENDER_LENGTH } from "@/lib/response-body-view";

function makeResult(overrides: Partial<ExecutionResult> = {}): ExecutionResult {
  return {
    status: 200,
    statusText: "OK",
    durationMs: 10,
    sizeBytes: 0,
    headers: {},
    body: "",
    contentType: "application/json",
    ok: true,
    responseKind: "json",
    blob: null,
    fileName: null,
    ...overrides,
  };
}

function makeRule(overrides: Partial<AssertionRule> = {}): AssertionRule {
  return {
    id: "r1",
    enabled: true,
    kind: "status",
    path: "",
    operator: "equals",
    expected: "200",
    ...overrides,
  };
}

describe("evaluateAssertions", () => {
  it("returns an empty array when there is no result yet", () => {
    expect(evaluateAssertions([makeRule()], null)).toEqual([]);
  });

  it("filters out disabled rules", () => {
    const rules = [makeRule({ id: "a", enabled: false }), makeRule({ id: "b", enabled: true })];
    const outcomes = evaluateAssertions(rules, makeResult());
    expect(outcomes.map((o) => o.rule.id)).toEqual(["b"]);
  });

  describe("status kind", () => {
    it("passes on a matching status", () => {
      const [outcome] = evaluateAssertions(
        [makeRule({ expected: "200" })],
        makeResult({ status: 200 }),
      );
      expect(outcome.passed).toBe(true);
      expect(outcome.message).toBe("Status is 200");
    });

    it("fails on a mismatched status", () => {
      const [outcome] = evaluateAssertions(
        [makeRule({ expected: "404" })],
        makeResult({ status: 200 }),
      );
      expect(outcome.passed).toBe(false);
      expect(outcome.message).toBe("Expected status 404, got 200");
    });

    it("fails when there is no response status", () => {
      const [outcome] = evaluateAssertions(
        [makeRule({ expected: "200" })],
        makeResult({ status: null }),
      );
      expect(outcome.passed).toBe(false);
      expect(outcome.message).toBe("Expected status 200, got no response");
    });

    it("fails on a non-numeric expected value", () => {
      const [outcome] = evaluateAssertions(
        [makeRule({ expected: "not-a-number" })],
        makeResult({ status: 200 }),
      );
      expect(outcome.passed).toBe(false);
    });
  });

  describe("jsonBody kind", () => {
    const body = JSON.stringify({ data: { token: "abc123" }, count: 2 });

    it("short-circuits every jsonBody rule when the body isn't valid JSON", () => {
      const rules = [makeRule({ kind: "jsonBody", operator: "exists", path: "data.token" })];
      const [outcome] = evaluateAssertions(rules, makeResult({ body: "not json" }));
      expect(outcome.passed).toBe(false);
      expect(outcome.message).toBe("Response is not valid JSON");
    });

    it("short-circuits every jsonBody rule without parsing when the body exceeds the render cap", () => {
      const hugeBody = `{"a":"${"x".repeat(MAX_RESPONSE_RENDER_LENGTH)}"}`;
      const rules = [makeRule({ kind: "jsonBody", operator: "exists", path: "a" })];
      const [outcome] = evaluateAssertions(rules, makeResult({ body: hugeBody }));
      expect(outcome.passed).toBe(false);
      expect(outcome.message).toBe("Response is too large to evaluate");
    });

    it("exists: passes when the path resolves, fails when it doesn't", () => {
      const rules = [
        makeRule({ id: "hit", kind: "jsonBody", operator: "exists", path: "data.token" }),
        makeRule({ id: "miss", kind: "jsonBody", operator: "exists", path: "data.missing" }),
      ];
      const [hit, miss] = evaluateAssertions(rules, makeResult({ body }));
      expect(hit.passed).toBe(true);
      expect(miss.passed).toBe(false);
      expect(miss.message).toBe("data.missing not found in response");
    });

    it("equals: passes on an exact match, fails otherwise", () => {
      const rules = [
        makeRule({ id: "hit", kind: "jsonBody", operator: "equals", path: "count", expected: "2" }),
        makeRule({
          id: "miss",
          kind: "jsonBody",
          operator: "equals",
          path: "count",
          expected: "3",
        }),
      ];
      const [hit, miss] = evaluateAssertions(rules, makeResult({ body }));
      expect(hit.passed).toBe(true);
      expect(miss.passed).toBe(false);
      expect(miss.message).toBe('count is "2", expected "3"');
    });

    it("contains: passes on a substring match, fails otherwise", () => {
      const rules = [
        makeRule({
          id: "hit",
          kind: "jsonBody",
          operator: "contains",
          path: "data.token",
          expected: "123",
        }),
        makeRule({
          id: "miss",
          kind: "jsonBody",
          operator: "contains",
          path: "data.token",
          expected: "zzz",
        }),
      ];
      const [hit, miss] = evaluateAssertions(rules, makeResult({ body }));
      expect(hit.passed).toBe(true);
      expect(miss.passed).toBe(false);
    });

    it("equals/contains fail when the path itself doesn't resolve", () => {
      const rules = [
        makeRule({ kind: "jsonBody", operator: "equals", path: "data.missing", expected: "x" }),
      ];
      const [outcome] = evaluateAssertions(rules, makeResult({ body }));
      expect(outcome.passed).toBe(false);
      expect(outcome.message).toBe("data.missing not found in response");
    });
  });

  describe("status operators", () => {
    it("notEquals, lessThan and greaterThan compare the status code", () => {
      const rules = [
        makeRule({ id: "ne", operator: "notEquals", expected: "500" }),
        makeRule({ id: "lt", operator: "lessThan", expected: "300" }),
        makeRule({ id: "gt", operator: "greaterThan", expected: "199" }),
        makeRule({ id: "bad", operator: "lessThan", expected: "400" }),
      ];
      const outcomes = evaluateAssertions(rules, makeResult({ status: 404 }));
      expect(outcomes.map((o) => [o.rule.id, o.passed])).toEqual([
        ["ne", true],
        ["lt", false],
        ["gt", true],
        ["bad", false],
      ]);
      expect(outcomes[1].message).toBe("Status is 404, is not less than 300");
    });

    it("reads an operator the kind doesn't offer as equals, as before", () => {
      const [outcome] = evaluateAssertions(
        [makeRule({ operator: "contains", expected: "200" })],
        makeResult({ status: 200 }),
      );
      expect(outcome.passed).toBe(true);
      expect(outcome.message).toBe("Status is 200");
    });

    it("fails a numeric comparison against a non-number instead of passing it", () => {
      const rules = [
        makeRule({ id: "ne", operator: "notEquals", expected: "abc" }),
        makeRule({ id: "lt", operator: "lessThan", expected: "" }),
      ];
      const outcomes = evaluateAssertions(rules, makeResult({ status: 200 }));
      expect(outcomes.every((o) => !o.passed)).toBe(true);
    });
  });

  describe("jsonBody operators", () => {
    const body = JSON.stringify({ count: 2, name: "reqlo", total: "12abc" });

    it("notEquals, lessThan and greaterThan", () => {
      const rules = [
        makeRule({
          id: "ne",
          kind: "jsonBody",
          path: "name",
          operator: "notEquals",
          expected: "x",
        }),
        makeRule({
          id: "lt",
          kind: "jsonBody",
          path: "count",
          operator: "lessThan",
          expected: "3",
        }),
        makeRule({
          id: "gt",
          kind: "jsonBody",
          path: "count",
          operator: "greaterThan",
          expected: "2",
        }),
      ];
      const outcomes = evaluateAssertions(rules, makeResult({ body }));
      expect(outcomes.map((o) => o.passed)).toEqual([true, true, false]);
      expect(outcomes[2].message).toBe('count is "2", is not greater than "2"');
    });

    it("refuses to compare a value that is only partly a number", () => {
      const [outcome] = evaluateAssertions(
        [makeRule({ kind: "jsonBody", path: "total", operator: "lessThan", expected: "100" })],
        makeResult({ body }),
      );
      expect(outcome.passed).toBe(false);
      expect(outcome.message).toBe('total: "12abc" is not a number');
    });
  });

  describe("header kind", () => {
    const headers = { "Content-Type": "application/json; charset=utf-8", "x-request-id": "r-1" };

    it("matches the header name case-insensitively", () => {
      const rules = [
        makeRule({ id: "exists", kind: "header", path: "content-type", operator: "exists" }),
        makeRule({
          id: "contains",
          kind: "header",
          path: "CONTENT-TYPE",
          operator: "contains",
          expected: "json",
        }),
        makeRule({
          id: "equals",
          kind: "header",
          path: "X-Request-Id",
          operator: "equals",
          expected: "r-2",
        }),
      ];
      const outcomes = evaluateAssertions(rules, makeResult({ headers }));
      expect(outcomes.map((o) => o.passed)).toEqual([true, true, false]);
      expect(outcomes[2].message).toBe('Header X-Request-Id is "r-1", is not "r-2"');
    });

    it("fails on a missing header, even for notEquals", () => {
      const rules = [
        makeRule({ id: "a", kind: "header", path: "etag", operator: "exists" }),
        makeRule({ id: "b", kind: "header", path: "etag", operator: "notEquals", expected: "x" }),
      ];
      const outcomes = evaluateAssertions(rules, makeResult({ headers }));
      expect(outcomes.map((o) => o.message)).toEqual([
        "Header etag not found in response",
        "Header etag not found in response",
      ]);
      expect(outcomes.every((o) => !o.passed)).toBe(true);
    });

    it("does not need a JSON body", () => {
      const [outcome] = evaluateAssertions(
        [makeRule({ kind: "header", path: "x-request-id", operator: "exists" })],
        makeResult({ headers, body: "<html>", responseKind: "html" }),
      );
      expect(outcome.passed).toBe(true);
    });

    it("fails a rule with no header name", () => {
      const [outcome] = evaluateAssertions(
        [makeRule({ kind: "header", path: " ", operator: "exists" })],
        makeResult({ headers }),
      );
      expect(outcome).toMatchObject({ passed: false, message: "No header name given" });
    });
  });

  describe("responseTime kind", () => {
    it("compares the duration in milliseconds", () => {
      const rules = [
        makeRule({ id: "fast", kind: "responseTime", operator: "lessThan", expected: "500" }),
        makeRule({ id: "slow", kind: "responseTime", operator: "lessThan", expected: "100" }),
        makeRule({ id: "gt", kind: "responseTime", operator: "greaterThan", expected: "100" }),
      ];
      const outcomes = evaluateAssertions(rules, makeResult({ durationMs: 123.6 }));
      expect(outcomes.map((o) => o.passed)).toEqual([true, false, true]);
      expect(outcomes[0].message).toBe("Response time is less than 500");
      expect(outcomes[1].message).toBe("Response time is 124, is not less than 100");
    });

    it("defaults to lessThan when the stored operator doesn't apply", () => {
      const [outcome] = evaluateAssertions(
        [makeRule({ kind: "responseTime", operator: "equals", expected: "50" })],
        makeResult({ durationMs: 10 }),
      );
      expect(outcome.passed).toBe(true);
    });
  });

  it("hasStatusAssertion only counts enabled status rules", () => {
    expect(hasStatusAssertion([makeRule({ enabled: false })])).toBe(false);
    expect(hasStatusAssertion([makeRule({ kind: "header", path: "etag" })])).toBe(false);
    expect(hasStatusAssertion([makeRule()])).toBe(true);
  });
});
