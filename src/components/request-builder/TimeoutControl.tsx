import { buttonVariants } from "@/components/ui/button-variants";
import { Timer } from "lucide-react";
import { cn } from "@/lib/utils";
import { Popover, PopoverTrigger, PopoverContent } from "@/components/ui/popover";
import { fieldVariants } from "@/components/ui/field-variants";

function formatTimeoutBadge(timeoutMs: number) {
  if (timeoutMs % 1000 === 0) return `${timeoutMs / 1000}s`;
  return `${timeoutMs}ms`;
}

export function TimeoutControl({
  timeoutMs,
  onChange,
}: {
  timeoutMs: number;
  onChange: (timeoutMs: number) => void;
}) {
  return (
    <Popover>
      <PopoverTrigger asChild>
        <button
          type="button"
          title={
            timeoutMs > 0 ? `Times out after ${formatTimeoutBadge(timeoutMs)}` : "No timeout set"
          }
          className={cn(
            buttonVariants({ variant: timeoutMs > 0 ? "soft" : "outline" }),
            "px-2.5 text-2xs font-medium",
          )}
        >
          <Timer className="h-3.5 w-3.5" />
          {timeoutMs > 0 ? formatTimeoutBadge(timeoutMs) : null}
        </button>
      </PopoverTrigger>
      <PopoverContent align="end" sideOffset={8} className="w-64 space-y-2 p-3">
        <div>
          <div className="text-xs font-semibold tracking-tight">Timeout</div>
          <p className="mt-0.5 text-2xs text-muted-foreground">
            Auto-cancel this request if it hasn't finished within this many milliseconds.
          </p>
        </div>
        <input
          value={timeoutMs || ""}
          onChange={(event) => onChange(Math.max(0, Number(event.target.value) || 0))}
          placeholder="No timeout"
          inputMode="numeric"
          className={cn(fieldVariants(), "font-mono")}
        />
      </PopoverContent>
    </Popover>
  );
}
