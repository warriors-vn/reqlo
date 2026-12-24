import { useState } from "react";
import { Overlay } from "./Overlay";
import { useStore } from "@/stores/useStore";
import { parseCurl } from "@/services/curl";
import { MethodBadge } from "./MethodBadge";
import { Button } from "@/components/ui/button";
import { fieldVariants } from "@/components/ui/field-variants";
import { SectionLabel } from "@/components/ui/surface";
import { cn } from "@/lib/utils";

const PLACEHOLDER = `curl -X POST https://api.example.com/v1/items \\
  -H 'Content-Type: application/json' \\
  -H 'Authorization: Bearer TOKEN' \\
  -d '{"name":"Reqlo"}'`;

export function ImportCurlModal() {
  const open = useStore((s) => s.overlays["import-curl"]);
  const close = () => useStore.getState().closeOverlay("import-curl");
  const workspace = useStore((s) => s.workspace);
  const importCurl = useStore((s) => s.importCurl);

  const [text, setText] = useState("");
  const trimmed = text.trim();
  const looksLikeCurl = trimmed.toLowerCase().startsWith("curl");
  const preview = workspace && looksLikeCurl ? parseCurl(text, workspace.id, null) : null;

  // Import silently disables itself when nothing parses — say why, so pasting
  // something malformed doesn't look like the button is simply broken.
  const blockedReason = !trimmed
    ? null
    : !looksLikeCurl
      ? "Doesn't look like a cURL command — paste one starting with curl."
      : !preview?.url
        ? "Couldn't find a URL in this command."
        : null;

  const submit = async () => {
    const r = await importCurl(text);
    if (r) {
      setText("");
      close();
    }
  };

  return (
    <Overlay
      open={open}
      onClose={close}
      title="Import cURL"
      subtitle="Paste a cURL command"
      maxW="max-w-2xl"
      footer={
        <>
          <Button variant="outline" size="sm" onClick={close}>
            Cancel
          </Button>
          <Button size="sm" onClick={submit} disabled={!preview?.url}>
            Import
          </Button>
        </>
      }
    >
      <div className="space-y-3">
        <textarea
          autoFocus
          value={text}
          onChange={(e) => setText(e.target.value)}
          placeholder={PLACEHOLDER}
          aria-label="cURL command"
          spellCheck={false}
          className={cn(fieldVariants({ size: "area" }), "block h-40 resize-none font-mono")}
        />

        {preview && preview.url && (
          <div className="rounded-xl border border-border/80 bg-muted/20 p-3">
            <SectionLabel className="mb-2">Preview</SectionLabel>
            <div className="flex items-center gap-2 text-xs">
              <MethodBadge method={preview.method} className="w-12 text-right" />
              <span className="truncate font-mono">{preview.url}</span>
            </div>
            {(preview.headers.length > 0 ||
              preview.body ||
              preview.bodyType === "form-data" ||
              preview.bodyType === "x-www-form-urlencoded") && (
              <div className="mt-2 space-y-1 text-2xs text-muted-foreground">
                {preview.headers.length > 0 && (
                  <div>
                    {preview.headers.length} header{preview.headers.length === 1 ? "" : "s"}
                  </div>
                )}
                {preview.bodyType === "form-data" && (
                  <div>
                    {preview.bodyDrafts.formData.length} form field
                    {preview.bodyDrafts.formData.length === 1 ? "" : "s"}
                  </div>
                )}
                {preview.bodyType === "x-www-form-urlencoded" && (
                  <div>
                    {preview.bodyDrafts.urlEncoded.length} url-encoded field
                    {preview.bodyDrafts.urlEncoded.length === 1 ? "" : "s"}
                  </div>
                )}
                {preview.body && preview.bodyType !== "x-www-form-urlencoded" && (
                  <div>
                    Body: {preview.body.length} bytes ({preview.bodyType})
                  </div>
                )}
              </div>
            )}
          </div>
        )}

        {blockedReason && (
          <p role="alert" className="text-2xs text-muted-foreground">
            {blockedReason}
          </p>
        )}
      </div>
    </Overlay>
  );
}
