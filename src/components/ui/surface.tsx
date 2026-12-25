import * as React from "react";
import { Info } from "lucide-react";
import { cn } from "@/lib/utils";

/**
 * Layout surfaces shared by every screen: a bordered Panel with an optional
 * header, a dashed EmptyState, a muted Callout for explanatory notes, and an
 * uppercase SectionLabel. Screens used to each invent their own radius
 * (rounded-lg … rounded-[28px]) and drop shadow for these.
 */
export function Panel({ className, ...props }: React.HTMLAttributes<HTMLDivElement>) {
  return (
    <div
      className={cn("rounded-xl border border-border/80 bg-background/60 p-4", className)}
      {...props}
    />
  );
}

export function PanelHeader({
  title,
  description,
  actions,
  className,
}: {
  title: React.ReactNode;
  description?: React.ReactNode;
  actions?: React.ReactNode;
  className?: string;
}) {
  return (
    <div className={cn("mb-3 flex flex-wrap items-start justify-between gap-2", className)}>
      <div className="min-w-0">
        <div className="text-sm font-semibold tracking-tight">{title}</div>
        {description && <div className="text-2xs text-muted-foreground">{description}</div>}
      </div>
      {actions && <div className="flex flex-wrap items-center gap-2">{actions}</div>}
    </div>
  );
}

export function EmptyState({
  icon,
  title,
  children,
  className,
}: {
  icon?: React.ReactNode;
  title?: React.ReactNode;
  children?: React.ReactNode;
  className?: string;
}) {
  return (
    <div
      className={cn(
        "flex flex-col items-center gap-2 rounded-xl border border-dashed border-border bg-muted/20 px-4 py-8 text-center text-2xs leading-5 text-muted-foreground",
        className,
      )}
    >
      {icon && (
        <div className="grid h-9 w-9 place-items-center rounded-lg bg-primary/10 text-primary [&_svg]:size-4">
          {icon}
        </div>
      )}
      {title && <div className="text-xs font-medium text-foreground">{title}</div>}
      {children}
    </div>
  );
}

export function Callout({
  children,
  className,
  icon = true,
  tone = "muted",
}: {
  children: React.ReactNode;
  className?: string;
  icon?: boolean;
  /** "destructive" for inline errors (schema fetch failed, invalid JSON). */
  tone?: "muted" | "destructive";
}) {
  return (
    <p
      role={tone === "destructive" ? "alert" : undefined}
      className={cn(
        "flex gap-2 rounded-lg border px-3 py-2 text-2xs leading-5",
        tone === "destructive"
          ? "border-destructive/25 bg-destructive/5 text-destructive"
          : "border-border/60 bg-muted/30 text-muted-foreground",
        className,
      )}
    >
      {icon && <Info className="mt-1 h-3 w-3 shrink-0" aria-hidden="true" />}
      <span>{children}</span>
    </p>
  );
}

export function SectionLabel({ className, ...props }: React.HTMLAttributes<HTMLDivElement>) {
  return (
    <div
      className={cn(
        "text-3xs font-medium uppercase tracking-wider text-muted-foreground",
        className,
      )}
      {...props}
    />
  );
}

/** Small rounded counter/status pill (e.g. "3 active"). */
export function Pill({ className, ...props }: React.HTMLAttributes<HTMLSpanElement>) {
  return (
    <span
      className={cn(
        "inline-flex items-center rounded-full bg-muted px-2 py-0.5 text-3xs font-medium text-muted-foreground",
        className,
      )}
      {...props}
    />
  );
}
