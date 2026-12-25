import { buttonVariants } from "@/components/ui/button-variants";
import { useRef } from "react";
import { FileArchive, FileUp, Trash2 } from "lucide-react";
import type { BinaryBodyDraft } from "@/features/request-body/types";
import { filesToStoredBlobs, readableFileSize } from "@/features/request-body/utils/body";

interface Props {
  value: BinaryBodyDraft;
  onChange: (value: BinaryBodyDraft) => void;
}

export function BinaryBodyEditor({ value, onChange }: Props) {
  const inputRef = useRef<HTMLInputElement | null>(null);
  const file = value.file;

  return (
    <div className="rounded-xl border border-border/80 bg-background/60 p-4">
      <input
        ref={inputRef}
        type="file"
        className="hidden"
        onChange={async (event) => {
          const files = event.target.files;
          if (!files?.[0]) return;
          const [stored] = await filesToStoredBlobs(files);
          onChange({ file: stored ?? null });
          event.currentTarget.value = "";
        }}
      />
      <div className="flex flex-wrap items-center gap-2">
        <button
          onClick={() => inputRef.current?.click()}
          className={buttonVariants({ variant: "outline", size: "sm" })}
        >
          <FileUp className="h-3.5 w-3.5" /> Choose binary file
        </button>
        {file && (
          <button
            onClick={() => onChange({ file: null })}
            className={buttonVariants({ variant: "destructive-soft", size: "sm" })}
          >
            <Trash2 className="h-3.5 w-3.5" /> Clear
          </button>
        )}
      </div>
      <div className="mt-3 rounded-lg border border-border/60 bg-muted/30 p-3">
        {file ? (
          <div className="flex items-start gap-3">
            <div className="grid h-9 w-9 place-items-center rounded-lg bg-primary/10 text-primary">
              <FileArchive className="h-4 w-4" />
            </div>
            <div className="min-w-0 space-y-1">
              <div className="truncate text-xs font-medium">{file.name}</div>
              <div className="flex flex-wrap gap-3 text-2xs text-muted-foreground">
                <span>{file.type || "application/octet-stream"}</span>
                <span>{readableFileSize(file.size)}</span>
                <span>{new Date(file.lastModified).toLocaleString()}</span>
              </div>
            </div>
          </div>
        ) : (
          <div className="text-2xs leading-5 text-muted-foreground">
            Attach a binary file. Reqlo keeps the file draft locally so you can retry without
            rebuilding the payload.
          </div>
        )}
      </div>
    </div>
  );
}
