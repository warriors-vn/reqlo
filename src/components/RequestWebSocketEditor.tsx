import { Plus, X } from "lucide-react";
import { useStore } from "@/stores/useStore";
import {
  createEmptyWebSocketMessageDraft,
  type ApiRequest,
  type WebSocketMessageDraft,
} from "@/services/db";
import { fieldVariants } from "@/components/ui/field-variants";
import { buttonVariants } from "@/components/ui/button-variants";
import { cn } from "@/lib/utils";

/**
 * The WebSocket request's own settings: the subprotocols offered during the
 * handshake, and the message bodies saved for re-sending. Everything else a
 * WebSocket needs (URL, query params, variables) is shared with HTTP and
 * edited in the same places.
 */
export function RequestWebSocketEditor({ request }: { request: ApiRequest }) {
  const updateRequest = useStore((s) => s.updateRequest);
  const config = request.websocket;

  const patch = (next: Partial<typeof config>) =>
    void updateRequest(request.id, { websocket: { ...config, ...next } });

  const updateDraft = (id: string, next: Partial<WebSocketMessageDraft>) =>
    patch({
      messageDrafts: config.messageDrafts.map((draft) =>
        draft.id === id ? { ...draft, ...next } : draft,
      ),
    });

  return (
    <div className="space-y-5">
      <section className="space-y-2">
        <div>
          <h3 className="text-xs font-semibold tracking-tight">Subprotocols</h3>
          <p className="mt-0.5 text-2xs text-muted-foreground">
            Offered as <code className="font-mono">Sec-WebSocket-Protocol</code> during the
            handshake; the server picks one. Comma-separated. This is the only handshake header a
            browser lets a page set — see the Headers tab.
          </p>
        </div>
        <input
          value={config.subprotocols.join(", ")}
          onChange={(e) =>
            patch({
              subprotocols: e.target.value
                .split(",")
                .map((value) => value.trim())
                .filter(Boolean),
            })
          }
          placeholder="graphql-transport-ws, json"
          spellCheck={false}
          aria-label="Subprotocols"
          className={cn(fieldVariants(), "font-mono")}
        />
      </section>

      <section className="space-y-2">
        <div className="flex items-start justify-between gap-3">
          <div>
            <h3 className="text-xs font-semibold tracking-tight">Saved messages</h3>
            <p className="mt-0.5 text-2xs text-muted-foreground">
              Bodies you send often — a subscribe frame, a ping. They appear as buttons above the
              composer once connected. Saved with the request; the message log is not.
            </p>
          </div>
          <button
            onClick={() =>
              patch({
                messageDrafts: [
                  ...config.messageDrafts,
                  createEmptyWebSocketMessageDraft(`Message ${config.messageDrafts.length + 1}`),
                ],
              })
            }
            className={buttonVariants({ variant: "outline", size: "xs" })}
          >
            <Plus aria-hidden /> Add
          </button>
        </div>

        {config.messageDrafts.length === 0 ? (
          <p className="rounded-xl border border-dashed border-border bg-muted/20 px-4 py-6 text-center text-2xs leading-5 text-muted-foreground">
            No saved messages. Anything typed in the composer is still sendable without saving it
            here.
          </p>
        ) : (
          <ul className="space-y-2">
            {config.messageDrafts.map((draft) => (
              <li
                key={draft.id}
                className="space-y-1.5 rounded-lg border border-border/80 bg-background/60 p-2"
              >
                <div className="flex items-center gap-2">
                  <input
                    value={draft.name}
                    onChange={(e) => updateDraft(draft.id, { name: e.target.value })}
                    placeholder="Name"
                    aria-label="Message name"
                    className={cn(fieldVariants({ size: "sm" }), "h-7 flex-1 px-2")}
                  />
                  <select
                    value={draft.contentType}
                    onChange={(e) =>
                      updateDraft(draft.id, {
                        contentType: e.target.value as WebSocketMessageDraft["contentType"],
                      })
                    }
                    aria-label="Message format"
                    className={cn(
                      fieldVariants({ size: "sm" }),
                      "h-7 w-auto cursor-pointer px-2 text-2xs",
                    )}
                  >
                    <option value="json">JSON</option>
                    <option value="text">Text</option>
                  </select>
                  <button
                    onClick={() =>
                      patch({
                        messageDrafts: config.messageDrafts.filter((item) => item.id !== draft.id),
                      })
                    }
                    aria-label={`Remove ${draft.name || "message"}`}
                    className={cn(
                      buttonVariants({ variant: "ghost-destructive", size: "icon-sm" }),
                      "shrink-0",
                    )}
                  >
                    <X aria-hidden />
                  </button>
                </div>
                <textarea
                  value={draft.body}
                  onChange={(e) => updateDraft(draft.id, { body: e.target.value })}
                  rows={3}
                  spellCheck={false}
                  placeholder={
                    draft.contentType === "json" ? `{"type":"subscribe"}` : "Message body"
                  }
                  aria-label={`${draft.name || "Message"} body`}
                  className={cn(fieldVariants({ size: "area" }), "resize-y px-2 font-mono")}
                />
              </li>
            ))}
          </ul>
        )}
      </section>
    </div>
  );
}
