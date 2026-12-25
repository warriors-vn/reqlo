import { tabListVariants, tabTriggerVariants } from "@/components/ui/segment-variants";
import { BODY_TYPE_OPTIONS, type RequestBodyType } from "@/features/request-body/types";

interface Props {
  value: RequestBodyType;
  onChange: (value: RequestBodyType) => void;
}

export function BodyTypeTabs({ value, onChange }: Props) {
  return (
    <div role="tablist" aria-label="Body type" className={tabListVariants()}>
      {BODY_TYPE_OPTIONS.map((item) => (
        <button
          key={item.id}
          type="button"
          role="tab"
          aria-selected={value === item.id}
          title={item.label}
          onClick={() => onChange(item.id)}
          className={tabTriggerVariants()}
        >
          {item.shortLabel}
        </button>
      ))}
    </div>
  );
}
