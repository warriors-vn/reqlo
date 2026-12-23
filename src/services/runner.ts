import { executeRequest, type ExecuteRequestOptions } from "@/services/executor";
import {
  createRequestSnapshot,
  mergeEnvironmentVariables,
  uid,
  type ApiRequest,
  type Environment,
  type Folder,
  type HistoryEntry,
  type KV,
} from "@/services/db";
import {
  getExecutionResultExcerpt,
  isTextualResponse,
  type ExecutionResult,
} from "@/services/execution";
import { resolveExtractPath, stringifyExtractedValue } from "@/services/extract";
import {
  evaluateAssertions,
  hasStatusAssertion,
  type AssertionOutcome,
} from "@/services/assertions";
import { isTooLargeToParse } from "@/lib/response-body-view";
import type { RequestAncestors } from "@/services/inheritance";
import { mergeGlobalsIntoEnvironment } from "@/features/code-snippets/utils/request-resolver";

const MAX_HISTORY_RESPONSE_BODY = 40_000;

export interface RunSingleRequestDeps {
  workspaceId: string;
  /** Workspace globals, resolved beneath the environment. Passed separately
   * rather than pre-merged into `environment` because everything this
   * function writes back (Extract rules, script patches) targets the real
   * environment row — a merged copy would carry every global into it. */
  globals: KV[];
  addHistory: (entry: HistoryEntry) => Promise<void>;
  updateEnvironment: (id: string, patch: { variables: KV[] }) => Promise<void>;
  updateRequest: (id: string, patch: Partial<ApiRequest>) => Promise<void>;
}

export interface RunSingleRequestOutcome {
  result: ExecutionResult;
  assertionOutcomes: AssertionOutcome[];
  extractedVariables: string[];
  extractFailures: string[];
  noActiveEnvironment: boolean;
  /** True when a pre-request script returned an `environment` patch but there
   * was no active environment to persist it into — the patch was dropped. */
  scriptEnvironmentDropped: boolean;
}

/**
 * The single-request pipeline (execute → extract → assert → log to history) —
 * shared by interactive Send (Workspace.tsx) and the collection runner
 * (CollectionRunnerModal.tsx) so there's exactly one execution path, not two.
 * Unlike Send, this never toasts directly — it returns a structured outcome and
 * lets each caller decide how to surface it (a toast per send vs. aggregated
 * rows in a batch run).
 */
export async function runSingleRequest(
  request: ApiRequest,
  environment: Environment | null,
  ancestors: RequestAncestors,
  deps: RunSingleRequestDeps,
  options?: ExecuteRequestOptions,
): Promise<RunSingleRequestOutcome> {
  const result = await executeRequest(
    request,
    mergeGlobalsIntoEnvironment(environment, deps.globals),
    ancestors,
    options,
  );

  // When a cached token got auto-refreshed, log history and persist the
  // request against the refreshed copy — the stale/expired token isn't what
  // was actually sent, and would confuse anyone inspecting history later.
  let effectiveRequest = request;
  if (result.refreshedOAuth2Token && request.auth.type === "oauth2" && request.auth.oauth2) {
    effectiveRequest = {
      ...request,
      auth: {
        ...request.auth,
        oauth2: { ...request.auth.oauth2, cachedToken: result.refreshedOAuth2Token },
      },
    };
    try {
      await deps.updateRequest(request.id, { auth: effectiveRequest.auth });
    } catch {
      // updateRequest's own DB-write-failure path already toasts the user —
      // don't let a failed persist of the refreshed token abort history/
      // extract/assert for a request that otherwise completed successfully.
      // Worst case, the next send just refreshes again from the same stale
      // cached token.
    }
  }

  const scriptUpdates = Object.entries(result.scriptEnvironmentPatch ?? {}).map(([key, value]) => ({
    key,
    value,
  }));
  const scriptEnvironmentDropped = scriptUpdates.length > 0 && !environment;
  // Extract rules below write the whole variables list too, so they have to
  // start from what the script just left, not from the pre-send environment.
  let currentEnvironment = environment;
  if (environment && scriptUpdates.length) {
    currentEnvironment = await upsertEnvironmentVariables(
      environment,
      scriptUpdates,
      deps.updateEnvironment,
    );
  }

  const responseExcerpt = getExecutionResultExcerpt(result);
  const responseBody =
    isTextualResponse(result.responseKind) && result.body.length > MAX_HISTORY_RESPONSE_BODY
      ? result.body.slice(0, MAX_HISTORY_RESPONSE_BODY)
      : isTextualResponse(result.responseKind)
        ? result.body
        : "";

  let extractedVariables: string[] = [];
  let extractFailures: string[] = [];
  let noActiveEnvironment = false;
  if (result.responseKind === "json" && result.body) {
    const outcome = await applyExtractRules(
      request,
      result.body,
      currentEnvironment,
      deps.updateEnvironment,
    );
    extractedVariables = outcome.extracted;
    extractFailures = outcome.failed;
    noActiveEnvironment = outcome.noActiveEnvironment;
  }

  const assertionOutcomes = evaluateAssertions(request.assertions, result);

  await deps.addHistory({
    id: uid(),
    workspaceId: deps.workspaceId,
    requestId: request.id,
    requestName: request.name,
    method: request.method,
    url: request.url,
    resolvedUrl: result.resolvedUrl,
    status: result.status,
    ok: result.ok,
    durationMs: result.durationMs,
    sizeBytes: result.sizeBytes,
    executedAt: Date.now(),
    environmentId: environment?.id ?? null,
    environmentName: environment?.name ?? null,
    favorite: false,
    pinned: false,
    snapshot: createRequestSnapshot(effectiveRequest),
    responseKind: result.responseKind,
    responseContentType: result.contentType,
    responseHeaders: { ...result.headers },
    responseBody,
    responseBodyTruncated:
      isTextualResponse(result.responseKind) && result.body.length > MAX_HISTORY_RESPONSE_BODY,
    searchText: [
      request.name,
      request.method,
      request.url,
      result.resolvedUrl,
      result.status,
      environment?.name,
      responseExcerpt,
      result.error,
    ]
      .filter(Boolean)
      .join(" ")
      .toLowerCase(),
    errorMessage: result.error,
    responseExcerpt,
  });

  return {
    result,
    assertionOutcomes,
    extractedVariables,
    extractFailures,
    noActiveEnvironment,
    scriptEnvironmentDropped,
  };
}

async function applyExtractRules(
  request: ApiRequest,
  responseBody: string,
  environment: Environment | null,
  updateEnvironment: RunSingleRequestDeps["updateEnvironment"],
): Promise<{ extracted: string[]; failed: string[]; noActiveEnvironment: boolean }> {
  const rules = request.extracts.filter(
    (rule) => rule.enabled && rule.path.trim() && rule.variableName.trim(),
  );
  if (!rules.length) return { extracted: [], failed: [], noActiveEnvironment: false };
  if (!environment) return { extracted: [], failed: [], noActiveEnvironment: true };

  // Report every rule as failed rather than silently skip, so the "couldn't
  // extract" toast at least tells the user something happened.
  if (isTooLargeToParse(responseBody)) {
    return {
      extracted: [],
      failed: rules.map((rule) => rule.variableName.trim() || rule.path),
      noActiveEnvironment: false,
    };
  }

  let parsed: unknown;
  try {
    parsed = JSON.parse(responseBody);
  } catch {
    return { extracted: [], failed: [], noActiveEnvironment: false };
  }

  const updates: { key: string; value: string }[] = [];
  const failed: string[] = [];
  for (const rule of rules) {
    const resolved = resolveExtractPath(parsed, rule.path);
    if (resolved.ok) {
      updates.push({
        key: rule.variableName.trim(),
        value: stringifyExtractedValue(resolved.value),
      });
    } else {
      failed.push(rule.variableName.trim() || rule.path);
    }
  }

  if (updates.length) await upsertEnvironmentVariables(environment, updates, updateEnvironment);

  return { extracted: updates.map((u) => u.key), failed, noActiveEnvironment: false };
}

/** Upserts `{key,value}` pairs into an environment's variables by key — shared
 * by Extract rule writes and script `environment` patches. Returns the
 * environment as written. */
async function upsertEnvironmentVariables(
  environment: Environment,
  updates: { key: string; value: string }[],
  updateEnvironment: RunSingleRequestDeps["updateEnvironment"],
): Promise<Environment> {
  const variables = mergeEnvironmentVariables(environment.variables, updates);
  await updateEnvironment(environment.id, { variables });
  return { ...environment, variables };
}

export type RunTarget = { type: "collection" | "folder"; id: string };

/**
 * Every request under a collection or folder, in the same order the sidebar
 * renders them: each level's child folders first (depth-first, position order),
 * then that level's own direct requests.
 */
export function collectRequestsInTreeOrder(
  target: RunTarget,
  requests: ApiRequest[],
  folders: Folder[],
): ApiRequest[] {
  const collectionId =
    target.type === "collection"
      ? target.id
      : folders.find((f) => f.id === target.id)?.collectionId;
  if (!collectionId) return [];
  const rootFolderId = target.type === "folder" ? target.id : null;
  return walkTree(collectionId, rootFolderId, requests, folders);
}

/**
 * Splits a run's requests into the ones a run can actually perform and the
 * WebSocket ones it can't. A run is a sequence of one-request/one-response
 * exchanges with tests against each response; a WebSocket connection is
 * neither, and running one would mean HTTP-sending a wss:// URL — a guaranteed
 * failure row that explains nothing. The caller reports `skipped` rather than
 * letting those requests silently vanish from a collection whose size the user
 * knows.
 */
export function partitionRunnableRequests(requests: ApiRequest[]): {
  runnable: ApiRequest[];
  skipped: ApiRequest[];
} {
  return {
    runnable: requests.filter((r) => r.protocol !== "websocket"),
    skipped: requests.filter((r) => r.protocol === "websocket"),
  };
}

function walkTree(
  collectionId: string,
  parentFolderId: string | null,
  requests: ApiRequest[],
  folders: Folder[],
): ApiRequest[] {
  const childFolders = folders
    .filter((f) => f.collectionId === collectionId && f.parentFolderId === parentFolderId)
    .sort((a, b) => a.position - b.position || a.createdAt - b.createdAt);
  const ownRequests = requests
    .filter(
      (r) => (r.collectionId ?? null) === collectionId && (r.folderId ?? null) === parentFolderId,
    )
    .sort((a, b) => a.position - b.position);

  const out: ApiRequest[] = [];
  for (const folder of childFolders) {
    out.push(...walkTree(collectionId, folder.id, requests, folders));
  }
  out.push(...ownRequests);
  return out;
}

/** Waits `ms`, or less if the run is stopped meanwhile — Stop must not leave
 * the user watching a countdown. */
export function waitBetweenRequests(ms: number, signal: AbortSignal): Promise<void> {
  if (ms <= 0 || signal.aborted) return Promise.resolve();
  return new Promise((resolve) => {
    const done = () => {
      clearTimeout(timer);
      signal.removeEventListener("abort", done);
      resolve();
    };
    const timer = setTimeout(done, ms);
    signal.addEventListener("abort", done, { once: true });
  });
}

/** Whether a request counts as passed: it got a good response, no script
 * failed, and every assertion and script test held. A request with its own
 * status rule gets a pass for the status that rule expects, 4xx and 5xx
 * included, instead of for any 2xx. */
export function outcomePassed(outcome: RunSingleRequestOutcome | undefined): boolean {
  if (!outcome) return false;
  return (
    !outcome.result.error &&
    !outcome.result.scriptError &&
    // A post-response script that couldn't run leaves its tests unanswered,
    // which is not the same as them passing.
    !outcome.result.postScriptError &&
    (outcome.result.ok || hasStatusAssertion(outcome.assertionOutcomes.map((o) => o.rule))) &&
    outcome.assertionOutcomes.every((o) => o.passed) &&
    (outcome.result.scriptTests ?? []).every((test) => test.passed)
  );
}
