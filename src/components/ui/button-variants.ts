import { cva, type VariantProps } from "class-variance-authority";

/**
 * The one button style for the whole app. Every screen (modals, sidebar,
 * request editors, environments) used to hand-roll its own button classes —
 * rounded-md/lg/xl/2xl, h-7 to h-10, opacity vs. bg hover — so the same kind of
 * action looked different depending on which screen it lived on. Use these
 * variants (directly, or through <Button>) instead of writing new classes.
 */
export const buttonVariants = cva(
  "inline-flex shrink-0 items-center justify-center gap-1.5 whitespace-nowrap rounded-lg text-xs font-medium cursor-pointer transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring/40 disabled:pointer-events-none disabled:opacity-50 [&_svg]:pointer-events-none [&_svg]:size-3.5 [&_svg]:shrink-0",
  {
    variants: {
      variant: {
        default: "bg-primary font-semibold text-primary-foreground shadow-sm hover:bg-primary/90",
        destructive:
          "bg-destructive font-semibold text-destructive-foreground shadow-sm hover:bg-destructive/90",
        outline:
          "border border-border bg-background text-foreground hover:bg-accent hover:text-accent-foreground",
        secondary: "bg-secondary text-secondary-foreground hover:bg-secondary/80",
        /** Tinted primary — a secondary action that should still read as "go". */
        soft: "border border-primary/25 bg-primary/10 font-semibold text-primary hover:bg-primary/15",
        /** Tinted destructive — Stop, Reset, Confirm delete inside a panel. */
        "destructive-soft":
          "border border-destructive/30 bg-destructive/5 text-destructive hover:bg-destructive/10",
        ghost: "text-muted-foreground hover:bg-accent hover:text-foreground",
        /** Quiet until hovered, then destructive — remove-row and delete icons. */
        "ghost-destructive": "text-muted-foreground hover:bg-destructive/10 hover:text-destructive",
        /** Ghost that stays highlighted while aria-pressed (Wrap, Raw, Secret). */
        toggle:
          "text-muted-foreground hover:bg-accent hover:text-foreground aria-pressed:bg-accent aria-pressed:text-foreground",
        /** Dashed outline — "+ Add row" style affordances under a list. */
        dashed:
          "border border-dashed border-border text-muted-foreground hover:border-foreground/20 hover:bg-accent/60 hover:text-foreground",
        link: "text-primary underline-offset-4 hover:underline",
      },
      size: {
        /** Toolbar actions inside a panel header (Format, Wrap, Fetch schema). */
        xs: "h-7 px-2.5 text-2xs",
        sm: "h-8 px-3",
        default: "h-9 px-3.5",
        icon: "h-8 w-8",
        "icon-sm": "h-7 w-7 rounded-md",
        /** Inline in dense rows (tree items, search bar): still a 24px hit area. */
        "icon-xs": "h-6 w-6 rounded-md [&_svg]:size-3",
      },
    },
    defaultVariants: {
      variant: "default",
      size: "default",
    },
  },
);

export type ButtonVariantProps = VariantProps<typeof buttonVariants>;
