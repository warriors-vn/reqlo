import { cn } from "@/lib/utils";
import { buttonVariants } from "@/components/ui/button-variants";
import { Button } from "@/components/ui/button";
import { checkboxClass, inlineFieldClass } from "@/components/ui/field-variants";
import { useStore } from "@/stores/useStore";
import { createEmptyExtractRule, type ApiRequest } from "@/services/db";
import { resolveExtractPath, stringifyExtractedValue } from "@/services/extract";
import type { ExecutionResult } from "@/services/execution";
import { Plus, X } from "lucide-react";

interface Props {
  request: ApiRequest;
  result: ExecutionResult | null;
}

export function RequestExtractEditor({ request, result }: Props) {
  const updateRequest = useStore((state) => state.updateRequest);

  const update = (id: string, patch: Partial<(typeof request.extracts)[number]>) =>
    void updateRequest(request.id, {
      extracts: request.extracts.map((rule) => (rule.id === id ? { ...rule, ...patch } : rule)),
    });
  const remove = (id: string) =>
    void updateRequest(request.id, {
      extracts: request.extracts.filter((rule) => rule.id !== id),
    });
  const add = () =>
    void updateRequest(request.id, { extracts: [...request.extracts, createEmptyExtractRule()] });

  return (
    <div className="space-y-3">
      <p className="text-2xs text-muted-foreground">
        After this request sends, pull a field out of the JSON response straight into an environment
        variable — the usual reason people reach for scripting is just chaining an auth token into
        the next request.
      </p>

      {request.extracts.length === 0 && (
        <div className="rounded-xl border border-dashed border-border bg-muted/20 px-4 py-8 text-center text-2xs leading-5 text-muted-foreground">
          No extract rules yet. Nothing is saved after sending this request.
        </div>
      )}

      {request.extracts.map((rule) => (
        <div
          key={rule.id}
          className="grid items-center gap-2 rounded-xl border border-border/80 bg-background/60 px-3 py-2 md:grid-cols-[auto_1fr_auto_1fr_auto]"
        >
          <input
            type="checkbox"
            checked={rule.enabled}
            onChange={(event) => update(rule.id, { enabled: event.target.checked })}
            className={checkboxClass}
          />
          <input
            value={rule.path}
            onChange={(event) => update(rule.id, { path: event.target.value })}
            placeholder="data.token"
            spellCheck={false}
            className={inlineFieldClass}
          />
          <span className="justify-self-center text-3xs uppercase tracking-wide text-muted-foreground">
            into
          </span>
          <input
            value={rule.variableName}
            onChange={(event) => update(rule.id, { variableName: event.target.value })}
            placeholder="AUTH_TOKEN"
            spellCheck={false}
            className={inlineFieldClass}
          />
          <button
            onClick={() => remove(rule.id)}
            aria-label={rule.variableName ? `Remove rule for ${rule.variableName}` : "Remove rule"}
            className={cn(
              buttonVariants({ variant: "ghost-destructive", size: "icon-sm" }),
              "shrink-0",
            )}
          >
            <X />
          </button>
        </div>
      ))}

      <Button variant="dashed" size="sm" onClick={add}>
        <Plus /> Add extract rule
      </Button>

      <LastResponsePreview request={request} result={result} />
    </div>
  );
}

function LastResponsePreview({
  request,
  result,
}: {
  request: ApiRequest;
  result: ExecutionResult | null;
}) {
  if (!result || result.responseKind !== "json" || !result.body || !request.extracts.length) {
    return null;
  }

  let parsed: unknown;
  try {
    parsed = JSON.parse(result.body);
  } catch {
    return null;
  }

  return (
    <div className="rounded-xl border border-border/80 bg-background/60 p-4">
      <div className="text-sm font-semibold tracking-tight">Last response preview</div>
      <div className="mt-3 space-y-2 text-2xs">
        {request.extracts
          .filter((rule) => rule.enabled && rule.path.trim())
          .map((rule) => {
            const resolved = resolveExtractPath(parsed, rule.path);
            return (
              <div
                key={rule.id}
                className="grid gap-2 rounded-lg border border-border/60 bg-muted/20 px-3 py-2 md:grid-cols-[120px_1fr]"
              >
                <span className="truncate text-muted-foreground">{rule.path || "—"}</span>
                <span className="truncate font-mono text-foreground/90">
                  {resolved.ok
                    ? stringifyExtractedValue(resolved.value)
                    : "Not found in last response"}
                </span>
              </div>
            );
          })}
      </div>
    </div>
  );
}
