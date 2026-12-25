import { EmptyState } from "@/components/ui/surface";
import { Check, Globe, Plus } from "lucide-react";
import { cn } from "@/lib/utils";
import type { Environment, KV } from "@/services/db";
import { fieldVariants } from "@/components/ui/field-variants";
import { buttonVariants } from "@/components/ui/button-variants";

interface Props {
  environments: Environment[];
  activeEnvId: string | null;
  selectedEnvId: string | null;
  viewingGlobals: boolean;
  globals: KV[];
  newName: string;
  onNewNameChange: (value: string) => void;
  onCreate: () => void;
  onSelectGlobals: () => void;
  onSelectEnvironment: (id: string) => void;
  onSetActive: (id: string) => void;
}

/** The left-hand rail: the Globals entry, every environment, and the "New environment" form. */
export function EnvironmentList({
  environments,
  activeEnvId,
  selectedEnvId,
  viewingGlobals,
  globals,
  newName,
  onNewNameChange,
  onCreate,
  onSelectGlobals,
  onSelectEnvironment,
  onSetActive,
}: Props) {
  const globalsEnabledCount = globals.filter((item) => item.enabled && item.key.trim()).length;

  return (
    <aside className="space-y-4 rounded-xl border border-border/80 bg-background/60 p-4">
      <div className="flex items-center justify-between gap-3">
        <div>
          <div className="text-sm font-semibold tracking-tight">Workspace environments</div>
          <div className="text-2xs text-muted-foreground">
            {environments.length} total · {activeEnvId ? "1 active" : "No active env"}
          </div>
        </div>
        <div className="grid h-8 w-8 place-items-center rounded-lg bg-primary/10 text-primary">
          <Globe className="h-4 w-4" />
        </div>
      </div>

      <div className="space-y-2">
        <button
          type="button"
          onClick={onSelectGlobals}
          aria-pressed={viewingGlobals}
          className={cn(
            "flex w-full items-center gap-2 rounded-lg border p-2 text-left transition-colors focus-ring",
            viewingGlobals
              ? "border-primary/30 bg-primary/10"
              : "border-border/70 bg-background/60 hover:border-foreground/15 hover:bg-accent/40",
          )}
        >
          <div className="grid h-8 w-8 shrink-0 place-items-center rounded-lg bg-primary/10 text-primary">
            <Globe className="h-3.5 w-3.5" />
          </div>
          <div className="min-w-0 flex-1 px-1 py-0.5">
            <div className="truncate text-xs font-medium tracking-tight">Globals</div>
            <div className="mt-0.5 text-2xs text-muted-foreground">
              {globalsEnabledCount} enabled variable{globalsEnabledCount === 1 ? "" : "s"} · always
              active
            </div>
          </div>
        </button>
        {environments.map((environment) => {
          const selected = !viewingGlobals && environment.id === selectedEnvId;
          const active = environment.id === activeEnvId;
          const enabledCount = environment.variables.filter(
            (item) => item.enabled && item.key.trim(),
          ).length;

          return (
            <div
              key={environment.id}
              className={cn(
                "flex items-center gap-2 rounded-lg border p-1.5 transition-colors",
                selected
                  ? "border-primary/30 bg-primary/10"
                  : "border-border/70 bg-background/60 hover:border-foreground/15 hover:bg-accent/40",
              )}
            >
              <button
                type="button"
                onClick={() => onSelectEnvironment(environment.id)}
                aria-pressed={selected}
                className="min-w-0 flex-1 rounded-md px-2 py-1.5 text-left focus-ring"
              >
                <div className="truncate text-xs font-medium tracking-tight">
                  {environment.name}
                </div>
                <div className="mt-0.5 text-2xs text-muted-foreground">
                  {enabledCount} enabled variable{enabledCount === 1 ? "" : "s"}
                </div>
              </button>
              <button
                type="button"
                onClick={() => onSetActive(environment.id)}
                className={buttonVariants({ variant: active ? "soft" : "outline", size: "xs" })}
                title={active ? "Active environment" : "Set active environment"}
              >
                {active ? <Check /> : null}
                {active ? "Active" : "Use"}
              </button>
            </div>
          );
        })}

        {environments.length === 0 && (
          <EmptyState>
            No environments yet. Create one to start resolving templates like {"{{BASE_URL}}"}.
          </EmptyState>
        )}
      </div>

      <div className="rounded-lg border border-border/60 bg-muted/30 p-3">
        <div className="text-3xs font-medium uppercase tracking-wider text-muted-foreground">
          New environment
        </div>
        <input
          value={newName}
          onChange={(event) => onNewNameChange(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter") {
              event.preventDefault();
              onCreate();
            }
          }}
          placeholder="Environment name"
          aria-label="New environment name"
          className={cn(fieldVariants(), "mt-2")}
        />
        <button type="button" onClick={onCreate} className={cn(buttonVariants(), "mt-2 w-full")}>
          <Plus /> Create environment
        </button>
        <p className="mt-2 text-2xs leading-5 text-muted-foreground">
          Variables resolve in URLs, auth, headers, query params, request bodies, and code snippets.
        </p>
      </div>
    </aside>
  );
}
