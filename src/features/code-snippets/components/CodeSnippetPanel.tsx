import { useEffect, useMemo, useRef, useState } from "react";
import { AnimatePresence, motion } from "framer-motion";
import {
  Check,
  ChevronLeft,
  ChevronRight,
  Code2,
  Copy,
  Expand,
  GripVertical,
  Shrink,
} from "lucide-react";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { snippetGenerators } from "@/features/code-snippets/registry";
import { useGeneratedSnippet } from "@/features/code-snippets/hooks/useGeneratedSnippet";
import {
  clampPanelWidth,
  useCodeSnippetPanelStore,
} from "@/features/code-snippets/stores/useCodeSnippetPanelStore";
import { LazySnippetCodeEditor as SnippetCodeEditor } from "@/features/code-snippets/components/LazySnippetCodeEditor";
import { copyTextToClipboard } from "@/features/code-snippets/utils/clipboard";
import type { SnippetLanguage } from "@/features/code-snippets/types";
import type { ApiRequest, Environment } from "@/services/db";
import { toast } from "sonner";
import { buttonVariants } from "@/components/ui/button-variants";
import { Pill } from "@/components/ui/surface";
import { cn } from "@/lib/utils";

const COLLAPSED_WIDTH = 68;
const MIN_WIDTH = 320;

interface Props {
  request?: ApiRequest | null;
  environment?: Environment | null;
}

export function CodeSnippetPanel({ request, environment }: Props) {
  const selectedLanguage = useCodeSnippetPanelStore((state) => state.selectedLanguage);
  const setSelectedLanguage = useCodeSnippetPanelStore((state) => state.setSelectedLanguage);
  const persistedWidth = useCodeSnippetPanelStore((state) => state.panelWidth);
  const setPersistedWidth = useCodeSnippetPanelStore((state) => state.setPanelWidth);
  const collapsed = useCodeSnippetPanelStore((state) => state.collapsed);
  const toggleCollapsed = useCodeSnippetPanelStore((state) => state.toggleCollapsed);
  const wrapLines = useCodeSnippetPanelStore((state) => state.wrapLines);
  const setWrapLines = useCodeSnippetPanelStore((state) => state.setWrapLines);
  const fullscreen = useCodeSnippetPanelStore((state) => state.fullscreen);
  const setFullscreen = useCodeSnippetPanelStore((state) => state.setFullscreen);
  const generated = useGeneratedSnippet(request, environment);
  const [copied, setCopied] = useState(false);
  const [panelWidth, setPanelWidth] = useState(persistedWidth);
  const widthRef = useRef(persistedWidth);

  useEffect(() => {
    const nextWidth = clampInlineWidth(persistedWidth);
    setPanelWidth(nextWidth);
    widthRef.current = nextWidth;
  }, [persistedWidth]);

  useEffect(() => {
    const onResize = () => {
      const nextWidth = clampInlineWidth(widthRef.current);
      widthRef.current = nextWidth;
      setPanelWidth(nextWidth);
      setPersistedWidth(nextWidth);
    };

    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, [setPersistedWidth]);

  const activeMeta = generated.meta;
  const panelWidthPx = collapsed ? COLLAPSED_WIDTH : panelWidth;

  const requestSummary = useMemo(() => {
    if (!request) return "Select a request to generate code";
    const kind = request.protocol === "websocket" ? "WS" : request.method;
    return `${kind} · ${request.name || "Untitled request"}`;
  }, [request]);

  const handleCopy = async () => {
    try {
      await copyTextToClipboard(generated.code);
      setCopied(true);
      toast.success(`Copied ${activeMeta.label} snippet`, {
        description: request ? request.name || "Untitled request" : "No active request",
      });
      window.setTimeout(() => setCopied(false), 1400);
    } catch {
      toast.error("Unable to copy snippet");
    }
  };

  const startResize = (event: React.PointerEvent<HTMLButtonElement>) => {
    if (collapsed) return;
    const startX = event.clientX;
    const startWidth = widthRef.current;
    document.body.style.cursor = "col-resize";
    document.body.style.userSelect = "none";

    const onMove = (moveEvent: PointerEvent) => {
      const delta = startX - moveEvent.clientX;
      const next = clampInlineWidth(startWidth + delta);
      widthRef.current = next;
      setPanelWidth(next);
    };

    const onUp = () => {
      document.body.style.cursor = "";
      document.body.style.userSelect = "";
      setPersistedWidth(widthRef.current);
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
    };

    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  };

  return (
    <>
      <motion.aside
        initial={false}
        animate={{ width: panelWidthPx, opacity: 1 }}
        transition={{ type: "spring", stiffness: 260, damping: 30, mass: 0.9 }}
        className="relative flex h-full shrink-0 border-l border-border bg-surface"
      >
        {!collapsed && (
          <button
            type="button"
            onPointerDown={startResize}
            className="absolute inset-y-0 left-0 z-30 flex w-3 -translate-x-1/2 items-center justify-center text-muted-foreground/60 transition hover:text-foreground"
            aria-label="Resize code snippet panel"
          >
            <span className="flex h-16 w-2 items-center justify-center rounded-full border border-border bg-surface-elevated">
              <GripVertical className="h-3.5 w-3.5" />
            </span>
          </button>
        )}

        {collapsed ? (
          <CollapsedRail
            languageLabel={activeMeta.label}
            onExpand={toggleCollapsed}
            onCopy={handleCopy}
            copied={copied}
          />
        ) : (
          <PanelSurface
            activeMeta={activeMeta}
            code={generated.code}
            hasRequest={!!request}
            requestSummary={requestSummary}
            selectedLanguage={selectedLanguage}
            onSelectLanguage={setSelectedLanguage}
            onCopy={handleCopy}
            copied={copied}
            onToggleCollapse={toggleCollapsed}
            wrapLines={wrapLines}
            onWrapLinesChange={setWrapLines}
            fullscreen={false}
            onToggleFullscreen={() => setFullscreen(true)}
            environment={environment ?? null}
          />
        )}
      </motion.aside>

      <AnimatePresence>
        {fullscreen && (
          <motion.div
            initial={{ opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={{ opacity: 0 }}
            className="fixed inset-0 z-50 flex items-center justify-end bg-slate-950/24 p-4 backdrop-blur-md"
          >
            <motion.div
              initial={{ x: 48, opacity: 0.6, scale: 0.98 }}
              animate={{ x: 0, opacity: 1, scale: 1 }}
              exit={{ x: 48, opacity: 0, scale: 0.98 }}
              transition={{ type: "spring", stiffness: 230, damping: 28 }}
              className="h-[calc(100vh-2rem)] w-full max-w-[min(960px,calc(100vw-2rem))]"
            >
              <PanelSurface
                activeMeta={activeMeta}
                code={generated.code}
                hasRequest={!!request}
                requestSummary={requestSummary}
                selectedLanguage={selectedLanguage}
                onSelectLanguage={setSelectedLanguage}
                onCopy={handleCopy}
                copied={copied}
                onToggleCollapse={toggleCollapsed}
                wrapLines={wrapLines}
                onWrapLinesChange={setWrapLines}
                fullscreen
                onToggleFullscreen={() => setFullscreen(false)}
                environment={environment ?? null}
              />
            </motion.div>
          </motion.div>
        )}
      </AnimatePresence>
    </>
  );
}

function PanelSurface({
  activeMeta,
  code,
  hasRequest,
  requestSummary,
  selectedLanguage,
  onSelectLanguage,
  onCopy,
  copied,
  onToggleCollapse,
  wrapLines,
  onWrapLinesChange,
  fullscreen,
  onToggleFullscreen,
  environment,
}: {
  activeMeta: (typeof snippetGenerators)[number]["meta"];
  code: string;
  hasRequest: boolean;
  requestSummary: string;
  selectedLanguage: string;
  onSelectLanguage: (value: SnippetLanguage) => void;
  onCopy: () => void;
  copied: boolean;
  onToggleCollapse: () => void;
  wrapLines: boolean;
  onWrapLinesChange: (value: boolean) => void;
  fullscreen: boolean;
  onToggleFullscreen: () => void;
  environment: Environment | null;
}) {
  return (
    <div className="relative flex h-full min-h-0 w-full flex-col overflow-hidden">
      <div className="flex items-center justify-between gap-3 border-b border-border px-4 py-3">
        <div className="min-w-0">
          <div className="flex items-center gap-2">
            <div className="grid h-8 w-8 shrink-0 place-items-center rounded-lg bg-primary/10 text-primary">
              <Code2 className="h-4 w-4" />
            </div>
            <div className="min-w-0">
              <div className="truncate text-sm font-semibold tracking-tight">Code snippets</div>
              <div className="truncate text-2xs text-muted-foreground">{requestSummary}</div>
            </div>
          </div>
          <div className="mt-2 flex flex-wrap items-center gap-1.5 text-3xs font-medium uppercase tracking-wider text-muted-foreground">
            <Pill className="text-foreground/80">{activeMeta.family}</Pill>
            {environment && <Pill className="text-foreground/80">{environment.name}</Pill>}
            <span>{activeMeta.description}</span>
          </div>
        </div>

        <div className="flex items-center gap-1 self-start">
          <button
            type="button"
            onClick={onToggleFullscreen}
            className={buttonVariants({ variant: "ghost", size: "icon" })}
            title={fullscreen ? "Exit fullscreen" : "Open fullscreen"}
          >
            {fullscreen ? <Shrink /> : <Expand />}
          </button>
          {!fullscreen && (
            <button
              type="button"
              onClick={onToggleCollapse}
              className={buttonVariants({ variant: "ghost", size: "icon" })}
              title="Collapse snippets"
            >
              <ChevronRight />
            </button>
          )}
          {fullscreen && (
            <button
              type="button"
              onClick={onToggleFullscreen}
              className={buttonVariants({ variant: "ghost", size: "icon" })}
              title="Close fullscreen"
            >
              <ChevronRight className="rotate-180" />
            </button>
          )}
        </div>
      </div>

      <div className="flex flex-wrap items-center gap-2 border-b border-border px-4 py-2.5">
        <Select value={selectedLanguage} onValueChange={onSelectLanguage}>
          <SelectTrigger aria-label="Snippet language" className="h-8 min-w-[220px] text-xs">
            <SelectValue placeholder="Choose language">{activeMeta.label}</SelectValue>
          </SelectTrigger>
          <SelectContent>
            {snippetGenerators.map((generator) => (
              <SelectItem key={generator.meta.id} value={generator.meta.id} className="py-2">
                <div className="flex flex-col">
                  <span className="text-sm font-medium text-foreground">
                    {generator.meta.label}
                  </span>
                  <span className="text-2xs text-muted-foreground">
                    {generator.meta.description}
                  </span>
                </div>
              </SelectItem>
            ))}
          </SelectContent>
        </Select>

        <button
          type="button"
          onClick={onCopy}
          className={buttonVariants({ variant: "outline", size: "sm" })}
        >
          {copied ? <Check className="text-status-success" /> : <Copy />}
          {copied ? "Copied" : "Copy snippet"}
          <kbd className="rounded border border-border bg-muted/50 px-1 font-mono text-3xs text-muted-foreground">
            ⌘⇧Y
          </kbd>
        </button>

        <div className="ml-auto flex items-center gap-1.5 text-2xs text-muted-foreground">
          <span
            aria-hidden
            className={cn(
              "h-1.5 w-1.5 rounded-full",
              hasRequest ? "bg-status-success" : "bg-muted-foreground/50",
            )}
          />
          {hasRequest ? "Live updates enabled" : "Waiting for an active request"}
        </div>
      </div>

      <div className="min-h-0 flex-1 p-4">
        <SnippetCodeEditor
          language={activeMeta.monacoLanguage}
          code={code}
          wrapLines={wrapLines}
          onWrapLinesChange={onWrapLinesChange}
          fullscreen={fullscreen}
        />
      </div>
    </div>
  );
}

function CollapsedRail({
  languageLabel,
  onExpand,
  onCopy,
  copied,
}: {
  languageLabel: string;
  onExpand: () => void;
  onCopy: () => void;
  copied: boolean;
}) {
  return (
    <div className="flex h-full w-full flex-col items-center justify-between py-4">
      <div className="flex flex-col items-center gap-3">
        <button
          type="button"
          onClick={onExpand}
          className={buttonVariants({ variant: "soft", size: "icon" })}
          title="Expand code snippet panel (⌘⇧C)"
        >
          <Code2 />
        </button>
        <button
          type="button"
          onClick={onExpand}
          aria-label="Expand code snippet panel"
          className={buttonVariants({ variant: "ghost", size: "icon" })}
        >
          <ChevronLeft />
        </button>
      </div>

      <div className="flex rotate-180 flex-col items-center gap-3 [writing-mode:vertical-rl]">
        <span className="text-3xs font-semibold uppercase tracking-[0.22em] text-muted-foreground">
          {languageLabel}
        </span>
        <button
          type="button"
          onClick={onCopy}
          className={buttonVariants({ variant: "ghost", size: "icon" })}
          title="Copy current snippet"
        >
          {copied ? <Check className="text-status-success" /> : <Copy />}
        </button>
      </div>
    </div>
  );
}

function clampInlineWidth(width: number) {
  if (typeof window === "undefined") return clampPanelWidth(width);
  const maxWidth = Math.max(MIN_WIDTH, Math.min(820, Math.round(window.innerWidth * 0.56)));
  return Math.max(MIN_WIDTH, Math.min(maxWidth, clampPanelWidth(width)));
}
