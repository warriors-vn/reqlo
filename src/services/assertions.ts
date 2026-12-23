import type { AssertionKind, AssertionOperator, AssertionRule } from "@/services/db";
import type { ExecutionResult } from "@/services/execution";
import { resolveExtractPath, stringifyExtractedValue } from "@/services/extract";
import { isTooLargeToParse } from "@/lib/response-body-view";

export interface AssertionOutcome {
  rule: AssertionRule;
  passed: boolean;
  message: string;
}

/** The operators each kind offers, default first. A rule whose stored operator
 * isn't in its kind's list (say, a "contains" left over from switching a body
 * rule to Status) is evaluated with that default. */
export const OPERATORS_BY_KIND: Record<AssertionKind, AssertionOperator[]> = {
  status: ["equals", "notEquals", "lessThan", "greaterThan"],
  jsonBody: ["exists", "equals", "notEquals", "contains", "lessThan", "greaterThan"],
  header: ["exists", "equals", "notEquals", "contains"],
  responseTime: ["lessThan", "greaterThan"],
};

export const OPERATOR_LABELS: Record<AssertionOperator, string> = {
  equals: "equals",
  notEquals: "not equals",
  exists: "exists",
  contains: "contains",
  lessThan: "less than",
  greaterThan: "greater than",
};

export function effectiveOperator(rule: AssertionRule): AssertionOperator {
  const allowed = OPERATORS_BY_KIND[rule.kind] ?? OPERATORS_BY_KIND.status;
  return allowed.includes(rule.operator) ? rule.operator : allowed[0];
}

export function evaluateAssertions(
  rules: AssertionRule[],
  result: ExecutionResult | null,
): AssertionOutcome[] {
  if (!result) return [];

  let parsedBody: unknown;
  // JSON.parse on a body this large is itself the tab-freezing operation the
  // response-render cap was meant to prevent — skip parsing rather than
  // block the main thread on it. jsonBody rules below report why explicitly,
  // same as the "not valid JSON" case does.
  const tooLargeToParse = isTooLargeToParse(result.body);
  if (result.responseKind === "json" && result.body && !tooLargeToParse) {
    try {
      parsedBody = JSON.parse(result.body);
    } catch {
      parsedBody = undefined;
    }
  }

  return rules
    .filter((rule) => rule.enabled)
    .map((rule) => evaluateOne(rule, result, parsedBody, tooLargeToParse));
}

/** A whole-string number, so "12abc" or "" never compare as numbers. */
function toNumber(value: string): number | null {
  const trimmed = value.trim();
  if (!trimmed) return null;
  const number = Number(trimmed);
  return Number.isFinite(number) ? number : null;
}

/** Compares `actual` with the rule's expected value for the operators that
 * take one. Returns why it can't when a numeric comparison gets a non-number. */
function compare(
  operator: AssertionOperator,
  actual: string,
  expected: string,
): { passed: boolean } | { invalid: string } {
  switch (operator) {
    case "equals":
      return { passed: actual === expected };
    case "notEquals":
      return { passed: actual !== expected };
    case "contains":
      return { passed: actual.includes(expected) };
    case "lessThan":
    case "greaterThan": {
      const a = toNumber(actual);
      const b = toNumber(expected);
      if (b === null) return { invalid: `"${expected}" is not a number` };
      if (a === null) return { invalid: `"${actual}" is not a number` };
      return { passed: operator === "lessThan" ? a < b : a > b };
    }
    case "exists":
      return { passed: true };
  }
}

const PHRASES: Record<AssertionOperator, [pass: string, fail: string]> = {
  equals: ["equals", "is not"],
  notEquals: ["is not", "equals"],
  contains: ["contains", "doesn't contain"],
  lessThan: ["is less than", "is not less than"],
  greaterThan: ["is greater than", "is not greater than"],
  exists: ["exists", "not found"],
};

function evaluateOne(
  rule: AssertionRule,
  result: ExecutionResult,
  parsedBody: unknown,
  tooLargeToParse: boolean,
): AssertionOutcome {
  const operator = effectiveOperator(rule);
  const outcome = (passed: boolean, message: string): AssertionOutcome => ({
    rule,
    passed,
    message,
  });
  // "<subject> is "<actual>", <phrase> "<expected>"" for a failure, "<subject>
  // <phrase> "<expected>"" for a pass.
  const describe = (subject: string, actual: string, quote = true) => {
    const verdict = compare(operator, actual, rule.expected);
    if ("invalid" in verdict) return outcome(false, `${subject}: ${verdict.invalid}`);
    const [passPhrase, failPhrase] = PHRASES[operator];
    const expected = quote ? `"${rule.expected}"` : rule.expected;
    const shownActual = quote ? `"${actual}"` : actual;
    return verdict.passed
      ? outcome(true, `${subject} ${passPhrase} ${expected}`)
      : outcome(false, `${subject} is ${shownActual}, ${failPhrase} ${expected}`);
  };

  if (rule.kind === "status") {
    if (result.status === null) {
      return outcome(false, `Expected status ${rule.expected || "?"}, got no response`);
    }
    if (operator === "equals") {
      // Kept word for word: existing tests and users know these messages.
      const passed = result.status === toNumber(rule.expected);
      return outcome(
        passed,
        passed
          ? `Status is ${result.status}`
          : `Expected status ${rule.expected || "?"}, got ${result.status}`,
      );
    }
    if (operator === "notEquals" && toNumber(rule.expected) === null) {
      return outcome(false, `Status: "${rule.expected}" is not a number`);
    }
    return describe("Status", String(result.status), false);
  }

  if (rule.kind === "responseTime") {
    return describe("Response time", String(Math.round(result.durationMs)), false);
  }

  if (rule.kind === "header") {
    const name = rule.path.trim();
    if (!name) return outcome(false, "No header name given");
    const wanted = name.toLowerCase();
    const entry = Object.entries(result.headers).find(([key]) => key.toLowerCase() === wanted);
    if (operator === "exists") {
      return entry
        ? outcome(true, `Header ${name} exists`)
        : outcome(false, `Header ${name} not found in response`);
    }
    if (!entry) return outcome(false, `Header ${name} not found in response`);
    return describe(`Header ${name}`, entry[1]);
  }

  if (parsedBody === undefined) {
    return outcome(
      false,
      tooLargeToParse ? "Response is too large to evaluate" : "Response is not valid JSON",
    );
  }

  const resolved = resolveExtractPath(parsedBody, rule.path);
  if (operator === "exists") {
    return resolved.ok
      ? outcome(true, `${rule.path} exists`)
      : outcome(false, `${rule.path} not found in response`);
  }
  if (!resolved.ok) return outcome(false, `${rule.path} not found in response`);

  const actual = stringifyExtractedValue(resolved.value);
  if (operator === "equals") {
    // Kept word for word, as for status.
    const passed = actual === rule.expected;
    return outcome(
      passed,
      passed
        ? `${rule.path} equals "${rule.expected}"`
        : `${rule.path} is "${actual}", expected "${rule.expected}"`,
    );
  }
  return describe(rule.path, actual);
}

/** Whether the rules settle a request's status themselves: then an expected
 * 4xx/5xx is a pass, not a failure, as long as those rules hold. */
export function hasStatusAssertion(rules: AssertionRule[]): boolean {
  return rules.some((rule) => rule.enabled && rule.kind === "status");
}
