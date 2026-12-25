import { cva, type VariantProps } from "class-variance-authority";

/**
 * The two tab looks the app uses, shared by Radix <Tabs> (components/ui/tabs)
 * and the hand-rolled role="tablist" strips that can't use Radix:
 *
 * - `segment` — a pill group (also used for aria-pressed icon toggles) for switching between sibling views inside a
 *   panel (body type, response view, script phase, settings sections).
 * - `underline` — the top-level strip of a pane (request tabs, response tabs).
 */
export const tabListVariants = cva("inline-flex max-w-full items-center text-muted-foreground", {
  variants: {
    variant: {
      segment: "flex-wrap gap-0.5 rounded-lg border border-border/80 bg-muted/40 p-0.5",
      underline: "h-9 gap-1",
    },
  },
  defaultVariants: { variant: "segment" },
});

export const tabTriggerVariants = cva(
  "relative inline-flex items-center justify-center gap-1.5 whitespace-nowrap text-2xs font-medium cursor-pointer outline-none transition-colors focus-visible:ring-2 focus-visible:ring-ring/40 disabled:pointer-events-none disabled:opacity-50 [&_svg]:size-3.5 [&_svg]:shrink-0",
  {
    variants: {
      variant: {
        segment:
          "h-7 rounded-md px-2.5 hover:text-foreground data-[state=active]:bg-background data-[state=active]:text-foreground data-[state=active]:shadow-sm aria-selected:bg-background aria-selected:text-foreground aria-selected:shadow-sm aria-pressed:bg-background aria-pressed:text-foreground aria-pressed:shadow-sm",
        underline:
          "h-9 rounded-none px-2.5 text-xs hover:text-foreground data-[state=active]:text-foreground aria-selected:text-foreground",
      },
    },
    defaultVariants: { variant: "segment" },
  },
);

export type TabVariantProps = VariantProps<typeof tabListVariants>;
