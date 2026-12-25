import { buttonVariants } from "@/components/ui/button-variants";
import { Route } from "lucide-react";
import { cn } from "@/lib/utils";

/** Off is the unusual state, so it is the one that gets a visible badge — a
 * request that stops at a 3xx shouldn't look like every other request. */
export function FollowRedirectsControl({
  follow,
  onChange,
}: {
  follow: boolean;
  onChange: (follow: boolean) => void;
}) {
  return (
    <button
      type="button"
      aria-pressed={!follow}
      aria-label="Don't follow redirects"
      title={
        follow
          ? "Redirects are followed. Click to stop at the 3xx response instead."
          : "Not following redirects — the 3xx response is shown as-is. Click to follow them."
      }
      onClick={() => onChange(!follow)}
      className={cn(
        buttonVariants({ variant: !follow ? "soft" : "outline" }),
        "px-2.5 text-2xs font-medium",
      )}
    >
      <Route className="h-3.5 w-3.5" />
      {follow ? null : "No redirects"}
    </button>
  );
}
