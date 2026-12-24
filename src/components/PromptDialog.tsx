import { useEffect, useState } from "react";
import { Overlay } from "./Overlay";
import { useStore } from "@/stores/useStore";
import { Button } from "@/components/ui/button";
import { fieldVariants } from "@/components/ui/field-variants";

/** Renders text-input prompts requested imperatively via requestPrompt() — the
 * styled replacement for window.prompt() used by command-palette actions that
 * have no owning component of their own to hold dialog state. */
export function PromptDialog() {
  const request = useStore((s) => s.promptRequest);
  const resolvePrompt = useStore((s) => s.resolvePrompt);
  const [value, setValue] = useState("");

  useEffect(() => {
    if (request) setValue(request.defaultValue);
  }, [request]);

  const submit = () => {
    const trimmed = value.trim();
    if (!trimmed) return;
    resolvePrompt(trimmed);
  };

  return (
    <Overlay
      open={request !== null}
      onClose={() => resolvePrompt(null)}
      title={request?.title ?? ""}
      footer={
        <>
          <Button variant="outline" size="sm" onClick={() => resolvePrompt(null)}>
            Cancel
          </Button>
          <Button size="sm" onClick={submit} disabled={!value.trim()}>
            {request?.confirmLabel ?? "Save"}
          </Button>
        </>
      }
    >
      <div>
        <input
          autoFocus
          value={value}
          onChange={(event) => setValue(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter") {
              event.preventDefault();
              submit();
            }
          }}
          className={fieldVariants()}
        />
      </div>
    </Overlay>
  );
}
