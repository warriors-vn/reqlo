import { Plus } from "lucide-react";
import { fieldVariants } from "@/components/ui/field-variants";
import { buttonVariants } from "@/components/ui/button-variants";
import { cn } from "@/lib/utils";

export function NewCollectionForm({
  value,
  onChange,
  onSubmit,
}: {
  value: string;
  onChange: (value: string) => void;
  onSubmit: () => void;
}) {
  return (
    <div className="mt-3 rounded-xl border border-border/80 bg-background/50 p-2">
      <div className="mb-2 flex items-center gap-2 px-1 text-2xs font-medium text-muted-foreground">
        <Plus className="h-3.5 w-3.5" /> New collection
      </div>
      <div className="flex items-center gap-2">
        <input
          value={value}
          onChange={(event) => onChange(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter") {
              event.preventDefault();
              onSubmit();
            }
          }}
          placeholder="Collection name"
          aria-label="Collection name"
          className={cn(fieldVariants(), "flex-1")}
        />
        <button
          type="button"
          onClick={onSubmit}
          disabled={!value.trim()}
          className={buttonVariants()}
        >
          Add
        </button>
      </div>
    </div>
  );
}
