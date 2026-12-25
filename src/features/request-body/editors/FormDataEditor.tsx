import { IconButton } from "@/components/ui/button";
import { buttonVariants } from "@/components/ui/button-variants";
import { checkboxClass, inlineFieldClass } from "@/components/ui/field-variants";
import { useRef } from "react";
import { AnimatePresence, motion } from "framer-motion";
import { CopyPlus, FileUp, GripVertical, Plus, Rows3, TextCursorInput, Trash2 } from "lucide-react";
import { createEmptyFormDataRow, type FormDataRow } from "@/services/db";
import { TemplateInput } from "@/components/TemplateInput";
import { cn } from "@/lib/utils";
import { filesToStoredBlobs, readableFileSize } from "@/features/request-body/utils/body";

interface Props {
  rows: FormDataRow[];
  onChange: (rows: FormDataRow[]) => void;
}

export function FormDataEditor({ rows, onChange }: Props) {
  const dragRowId = useRef<string | null>(null);

  const updateRow = (id: string, patch: Partial<FormDataRow>) =>
    onChange(rows.map((row) => (row.id === id ? { ...row, ...patch } : row)));
  const addRow = (kind: FormDataRow["kind"] = "text") =>
    onChange([...rows, createEmptyFormDataRow(kind)]);
  const deleteRow = (id: string) => onChange(rows.filter((row) => row.id !== id));
  const duplicateRow = (id: string) => {
    const index = rows.findIndex((row) => row.id === id);
    if (index < 0) return;
    const row = rows[index];
    const next = rows.slice();
    next.splice(index + 1, 0, {
      ...row,
      id: createEmptyFormDataRow(row.kind).id,
      files: row.files.map((file) => ({ ...file })),
    });
    onChange(next);
  };

  const moveRow = (targetId: string) => {
    const sourceId = dragRowId.current;
    if (!sourceId || sourceId === targetId) return;
    const sourceIndex = rows.findIndex((row) => row.id === sourceId);
    const targetIndex = rows.findIndex((row) => row.id === targetId);
    if (sourceIndex < 0 || targetIndex < 0) return;
    const next = rows.slice();
    const [row] = next.splice(sourceIndex, 1);
    if (!row) return;
    next.splice(targetIndex, 0, row);
    onChange(next);
    dragRowId.current = null;
  };

  return (
    <div className="space-y-3">
      <div className="rounded-xl border border-border/80 bg-background/60 p-1.5">
        <div className="grid grid-cols-[36px_88px_minmax(120px,1fr)_minmax(180px,1.4fr)_minmax(120px,0.9fr)_100px] gap-2 px-2 pb-2 text-3xs font-medium uppercase tracking-wider text-muted-foreground0">
          <div />
          <div>Status</div>
          <div>Key</div>
          <div>Value / Files</div>
          <div>Content-Type</div>
          <div className="text-right">Actions</div>
        </div>
        <div className="space-y-1">
          <AnimatePresence initial={false}>
            {rows.map((row) => (
              <FormDataEditorRow
                key={row.id}
                row={row}
                onChange={(patch) => updateRow(row.id, patch)}
                onDelete={() => deleteRow(row.id)}
                onDuplicate={() => duplicateRow(row.id)}
                onDragStart={() => {
                  dragRowId.current = row.id;
                }}
                onDrop={() => moveRow(row.id)}
                onAddRow={() => addRow(row.kind)}
              />
            ))}
          </AnimatePresence>
        </div>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <button
          onClick={() => addRow("text")}
          className={buttonVariants({ variant: "dashed", size: "sm" })}
        >
          <Plus className="h-3.5 w-3.5" /> Add text field
        </button>
        <button
          onClick={() => addRow("file")}
          className={buttonVariants({ variant: "dashed", size: "sm" })}
        >
          <FileUp className="h-3.5 w-3.5" /> Add file field
        </button>
      </div>
    </div>
  );
}

interface RowProps {
  row: FormDataRow;
  onChange: (patch: Partial<FormDataRow>) => void;
  onDelete: () => void;
  onDuplicate: () => void;
  onDragStart: () => void;
  onDrop: () => void;
  onAddRow: () => void;
}

const fieldLabel = (row: FormDataRow) => row.key.trim() || "unnamed field";

function FormDataEditorRow({
  row,
  onChange,
  onDelete,
  onDuplicate,
  onDragStart,
  onDrop,
  onAddRow,
}: RowProps) {
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  const handleFiles = async (files: FileList | null) => {
    if (!files || files.length === 0) return;
    const nextFiles = await filesToStoredBlobs(files);
    onChange({ kind: "file", files: [...row.files, ...nextFiles] });
  };

  return (
    <motion.div
      layout
      draggable
      onDragStart={onDragStart}
      onDragOver={(event) => event.preventDefault()}
      onDrop={onDrop}
      initial={{ opacity: 0, y: 8 }}
      animate={{ opacity: 1, y: 0 }}
      exit={{ opacity: 0, y: -6 }}
      transition={{ duration: 0.16 }}
      className="grid grid-cols-[36px_88px_minmax(120px,1fr)_minmax(180px,1.4fr)_minmax(120px,0.9fr)_100px] items-center gap-2 rounded-lg border border-border/70 bg-background/80 p-1"
    >
      {/* Decoration, not a control: it has no action of its own — dragging is
          handled by the row — so it must not be a focusable button that
          announces itself and then does nothing when activated. */}
      <span
        aria-hidden="true"
        className="grid h-8 w-8 cursor-grab place-items-center rounded-md text-muted-foreground/60 transition hover:bg-accent hover:text-foreground active:cursor-grabbing"
      >
        <GripVertical className="h-3.5 w-3.5" />
      </span>
      <div className="flex items-center gap-2">
        <input
          type="checkbox"
          checked={row.enabled}
          onChange={(event) => onChange({ enabled: event.target.checked })}
          aria-label={`Include ${fieldLabel(row)}`}
          className={checkboxClass}
        />
        <button
          title={`Sending ${fieldLabel(row)} as ${row.kind} — click to switch`}
          onClick={() =>
            onChange({
              kind: row.kind === "text" ? "file" : "text",
              value: row.kind === "file" ? row.value : "",
              files: row.kind === "file" ? row.files : [],
            })
          }
          className={cn(
            buttonVariants({ variant: "ghost", size: "xs" }),
            "px-2",
            row.kind === "file" && "bg-accent text-foreground",
          )}
        >
          {row.kind === "file" ? (
            <Rows3 className="h-3.5 w-3.5" />
          ) : (
            <TextCursorInput className="h-3.5 w-3.5" />
          )}
          {row.kind}
        </button>
      </div>
      <TemplateInput
        value={row.key}
        onChange={(key) => onChange({ key })}
        placeholder="field"
        aria-label="Field name"
        className={cn(inlineFieldClass, "bg-muted/40", !row.enabled && "opacity-55")}
      />
      <div>
        {row.kind === "text" ? (
          <TemplateInput
            value={row.value}
            onChange={(value) => onChange({ value })}
            placeholder="value"
            aria-label={`Value for ${fieldLabel(row)}`}
            className={cn(inlineFieldClass, "bg-muted/40", !row.enabled && "opacity-55")}
            onKeyDown={(event) => {
              if (event.key === "Enter") {
                event.preventDefault();
                onAddRow();
              }
            }}
          />
        ) : (
          <div className="space-y-2 rounded-lg border border-dashed border-border bg-muted/30 px-2.5 py-2">
            <input
              ref={fileInputRef}
              type="file"
              multiple
              className="hidden"
              onChange={(event) => {
                void handleFiles(event.target.files);
                event.currentTarget.value = "";
              }}
            />
            <button
              onClick={() => fileInputRef.current?.click()}
              className={buttonVariants({ variant: "outline", size: "xs" })}
            >
              <FileUp className="h-3.5 w-3.5" /> Choose files
            </button>
            <div className="flex flex-wrap gap-1.5">
              {row.files.length === 0 && (
                <span className="text-2xs text-muted-foreground">No files selected</span>
              )}
              {row.files.map((file) => (
                <span
                  key={file.id}
                  className="inline-flex items-center gap-1 rounded-full border border-border/80 bg-background px-2 py-0.5 text-3xs text-foreground"
                >
                  <span className="truncate max-w-[140px]">{file.name}</span>
                  <span className="text-muted-foreground">{readableFileSize(file.size)}</span>
                </span>
              ))}
            </div>
          </div>
        )}
      </div>
      <input
        value={row.contentType ?? ""}
        onChange={(event) => onChange({ contentType: event.target.value || undefined })}
        placeholder={row.kind === "file" ? "override type" : "optional"}
        aria-label={`Content type for ${fieldLabel(row)}`}
        className={cn(inlineFieldClass, "bg-muted/40")}
      />
      <div className="flex items-center justify-end gap-0.5">
        <IconButton onClick={onDuplicate} aria-label="Duplicate row" icon={<CopyPlus />} />
        <IconButton
          variant="ghost-destructive"
          onClick={onDelete}
          aria-label="Delete row"
          icon={<Trash2 />}
        />
      </div>
    </motion.div>
  );
}
