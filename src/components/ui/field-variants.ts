import { cva, type VariantProps } from "class-variance-authority";

/**
 * Shared look for text inputs, textareas and native selects. Pass it to
 * TemplateInput's className too, so a templated field matches a plain one.
 */
export const fieldVariants = cva(
  "w-full min-w-0 rounded-lg border border-border/80 bg-background/80 px-3 text-xs text-foreground outline-none transition-colors placeholder:text-muted-foreground/60 focus:border-ring/60 focus-visible:ring-2 focus-visible:ring-ring/20 disabled:cursor-not-allowed disabled:opacity-50",
  {
    variants: {
      size: {
        sm: "h-8",
        default: "h-9",
        /** Multi-line: no fixed height, vertical padding instead. */
        area: "py-2 leading-relaxed",
      },
    },
    defaultVariants: { size: "default" },
  },
);

export type FieldVariantProps = VariantProps<typeof fieldVariants>;

/** Small label above a form field. */
export const fieldLabelClass = "text-2xs font-medium text-muted-foreground";

/**
 * A field that sits inside a table row (params, headers, form-data, assertions):
 * borderless until hovered or focused, then it takes the regular field focus
 * ring. Keeps dense key/value grids readable without a box around every cell.
 */
export const inlineFieldClass =
  "h-8 w-full min-w-0 rounded-md border border-transparent bg-transparent px-2 font-mono text-xs text-foreground outline-none transition-colors placeholder:text-muted-foreground/60 hover:bg-muted/40 focus:border-ring/60 focus:bg-background focus-visible:ring-2 focus-visible:ring-ring/20 disabled:cursor-not-allowed disabled:opacity-50";

/** Native checkbox, tinted with the primary color. */
export const checkboxClass = "h-3.5 w-3.5 shrink-0 cursor-pointer accent-primary";
