import { EmptyState } from "@/components/ui/surface";
import { Check, CopyPlus, Globe, Trash2 } from "lucide-react";
import { KeyValueGrid } from "@/features/request-body/components/KeyValueGrid";
import type { Environment, KV } from "@/services/db";
import { fieldLabelClass, fieldVariants } from "@/components/ui/field-variants";
import { buttonVariants } from "@/components/ui/button-variants";
import { cn } from "@/lib/utils";

interface Props {
  viewingGlobals: boolean;
  selectedEnvironment: Environment | null;
  activeEnvId: string | null;
  globals: KV[];
  onGlobalsChange: (next: KV[]) => void;
  nameDraft: string;
  onNameDraftChange: (value: string) => void;
  onCommitName: () => void;
  onNameEnter: (event: React.KeyboardEvent<HTMLInputElement>) => void;
  onNameEscape: (event: React.KeyboardEvent<HTMLInputElement>) => void;
  onSetActive: (id: string) => void;
  onDuplicate: () => void;
  deleteArmId: string | null;
  onArmDelete: (id: string) => void;
  onCancelDeleteArm: () => void;
  onConfirmDelete: () => void;
  onEnvironmentVariablesChange: (variables: KV[]) => void;
}

/** The middle panel: either the Globals variables grid, or the selected environment's name/actions/variables grid. */
export function VariablesPanel({
  viewingGlobals,
  selectedEnvironment,
  activeEnvId,
  globals,
  onGlobalsChange,
  nameDraft,
  onNameDraftChange,
  onCommitName,
  onNameEnter,
  onNameEscape,
  onSetActive,
  onDuplicate,
  deleteArmId,
  onArmDelete,
  onCancelDeleteArm,
  onConfirmDelete,
  onEnvironmentVariablesChange,
}: Props) {
  if (viewingGlobals) {
    return (
      <>
        <div className="rounded-xl border border-border/80 bg-background/60 p-4">
          <div className="flex items-center gap-2">
            <div className="grid h-8 w-8 shrink-0 place-items-center rounded-lg bg-primary/10 text-primary">
              <Globe className="h-4 w-4" />
            </div>
            <div>
              <div className="text-sm font-semibold tracking-tight">Globals</div>
              <p className="text-2xs leading-5 text-muted-foreground">
                Always merged into template resolution, regardless of which environment is active.
                An environment variable with the same key takes precedence.
              </p>
            </div>
          </div>
        </div>

        <div className="rounded-xl border border-border/80 bg-background/60 p-4">
          <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
            <div>
              <div className="text-sm font-semibold tracking-tight">Variables</div>
              <div className="text-2xs text-muted-foreground">
                Available to every environment via template expressions like {"{{API_VERSION}}"}.
              </div>
            </div>
            <span className="rounded-full bg-muted px-2 py-0.5 text-3xs font-medium uppercase tracking-wider text-muted-foreground">
              {`${globals.filter((item) => item.enabled && item.key.trim()).length} active`}
            </span>
          </div>
          <KeyValueGrid
            rows={globals}
            onChange={onGlobalsChange}
            keyLabel="Variable"
            valueLabel="Value"
            supportsSecret
            templatable={false}
          />
        </div>
      </>
    );
  }

  if (!selectedEnvironment) {
    return (
      <EmptyState title="No environment selected" className="py-14">
        Create an environment on the left to start managing variables and switching context.
      </EmptyState>
    );
  }

  return (
    <>
      <div className="rounded-xl border border-border/80 bg-background/60 p-4">
        <div className="flex flex-col gap-4 xl:flex-row xl:items-start xl:justify-between">
          <div className="min-w-0 flex-1 space-y-2">
            <div className="flex flex-wrap items-center gap-2">
              <span
                className={cn(
                  "rounded-full px-2 py-0.5 text-3xs font-medium uppercase tracking-wider",
                  selectedEnvironment.id === activeEnvId
                    ? "bg-primary/10 text-primary"
                    : "bg-muted text-muted-foreground",
                )}
              >
                {selectedEnvironment.id === activeEnvId ? "Active" : "Inactive"}
              </span>
              <span className="rounded-full border border-border/70 px-2 py-0.5 text-3xs font-medium text-muted-foreground">
                {selectedEnvironment.variables.length} variable
                {selectedEnvironment.variables.length === 1 ? "" : "s"}
              </span>
            </div>
            <label className="block space-y-1.5">
              <span className={fieldLabelClass}>Environment name</span>
              <input
                value={nameDraft}
                onChange={(event) => onNameDraftChange(event.target.value)}
                onBlur={onCommitName}
                onKeyDown={(event) => {
                  if (event.key === "Enter") onNameEnter(event);
                  if (event.key === "Escape") onNameEscape(event);
                }}
                className={fieldVariants()}
              />
            </label>
            <p className="text-2xs leading-5 text-muted-foreground">
              Use short, memorable names like Local, Staging, or Production. Templates resolve
              against the active environment across send, snippets, and auth preview.
            </p>
          </div>

          <div className="flex flex-wrap items-center gap-2 xl:justify-end">
            {selectedEnvironment.id !== activeEnvId && (
              <button
                type="button"
                onClick={() => onSetActive(selectedEnvironment.id)}
                className={buttonVariants({ variant: "soft" })}
              >
                <Check /> Set active
              </button>
            )}
            <button
              type="button"
              onClick={onDuplicate}
              className={buttonVariants({ variant: "outline" })}
            >
              <CopyPlus /> Duplicate
            </button>
            {deleteArmId === selectedEnvironment.id ? (
              <>
                <button
                  type="button"
                  onClick={onCancelDeleteArm}
                  className={buttonVariants({ variant: "outline" })}
                >
                  Cancel
                </button>
                <button
                  type="button"
                  onClick={onConfirmDelete}
                  className={buttonVariants({ variant: "destructive-soft" })}
                >
                  <Trash2 /> Confirm delete
                </button>
              </>
            ) : (
              <button
                type="button"
                onClick={() => onArmDelete(selectedEnvironment.id)}
                className={buttonVariants({ variant: "ghost-destructive" })}
              >
                <Trash2 /> Delete
              </button>
            )}
          </div>
        </div>
      </div>

      <div className="rounded-xl border border-border/80 bg-background/60 p-4">
        <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
          <div>
            <div className="text-sm font-semibold tracking-tight">Variables</div>
            <div className="text-2xs text-muted-foreground">
              Enabled keys are available to template expressions like {"{{API_TOKEN}}"}.
            </div>
          </div>
          <span className="rounded-full bg-muted px-2 py-0.5 text-3xs font-medium uppercase tracking-wider text-muted-foreground">
            {`${selectedEnvironment.variables.filter((item) => item.enabled && item.key.trim()).length} active`}
          </span>
        </div>
        <KeyValueGrid
          rows={selectedEnvironment.variables}
          onChange={onEnvironmentVariablesChange}
          keyLabel="Variable"
          valueLabel="Value"
          supportsSecret
          templatable={false}
        />
      </div>
    </>
  );
}
