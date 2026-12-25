import { buttonVariants } from "@/components/ui/button-variants";
import { useEffect, useRef } from "react";
import { ChevronDown, ChevronUp, Search, X } from "lucide-react";

export function ResponseSearchBar({
  query,
  onQueryChange,
  matchCount,
  activeIndex,
  onNext,
  onPrev,
  onClose,
}: {
  query: string;
  onQueryChange: (value: string) => void;
  matchCount: number;
  activeIndex: number;
  onNext: () => void;
  onPrev: () => void;
  onClose: () => void;
}) {
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  return (
    <div className="flex items-center gap-1.5 border-b border-border bg-surface px-3 py-1.5">
      <Search className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
      <input
        ref={inputRef}
        value={query}
        onChange={(event) => onQueryChange(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === "Enter") {
            event.preventDefault();
            if (event.shiftKey) onPrev();
            else onNext();
          }
          if (event.key === "Escape") {
            event.preventDefault();
            onClose();
          }
        }}
        placeholder="Find in response"
        aria-label="Find in response"
        className="h-7 min-w-0 flex-1 bg-transparent text-xs outline-none placeholder:text-muted-foreground/70"
      />
      <span className="min-w-[42px] shrink-0 text-right font-mono text-3xs text-muted-foreground">
        {matchCount ? `${activeIndex + 1}/${matchCount}` : "0/0"}
      </span>
      <button
        type="button"
        onClick={onPrev}
        disabled={!matchCount}
        className={buttonVariants({ variant: "ghost", size: "icon-sm" })}
        title="Previous match (Shift+Enter)"
      >
        <ChevronUp />
      </button>
      <button
        type="button"
        onClick={onNext}
        disabled={!matchCount}
        className={buttonVariants({ variant: "ghost", size: "icon-sm" })}
        title="Next match (Enter)"
      >
        <ChevronDown />
      </button>
      <button
        type="button"
        onClick={onClose}
        className={buttonVariants({ variant: "ghost", size: "icon-sm" })}
        title="Close (Esc)"
      >
        <X />
      </button>
    </div>
  );
}
