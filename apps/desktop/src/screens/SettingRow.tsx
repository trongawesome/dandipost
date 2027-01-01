// One setting in the panel: icon, name, at most one short line, and on the
// right its control, or its value and an arrow that opens its form.

import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { ArrowRight01Icon, type Icon } from "../components/icons";
import { ErrorNote } from "../components/ui";
import type { SettingId } from "../lib/store";

/** What the panel gives every row. */
export interface RowBase {
  id: SettingId;
  icon: Icon;
  name: string;
  line?: ReactNode;
  /** The row Enter acts on. */
  active: boolean;
  open: boolean;
  onToggle: () => void;
}

export function SettingRow({ id, icon: RowIcon, name, line, active, open, onToggle, control, value, error, form }: RowBase & { control?: ReactNode; value?: ReactNode; error?: string | null; form?: ReactNode }) {
  const formId = useId();
  const row = useRef<HTMLDivElement>(null);
  // A form stays once opened, so that what was typed survives closing the row.
  const [seen, setSeen] = useState(open);
  if (open && !seen) setSeen(true);
  // It may have opened below the edge of the list.
  const show = () => row.current?.scrollIntoView({ block: "nearest" });
  useEffect(() => {
    if (open) show();
  }, [open]);

  const arrow = <ArrowRight01Icon size={16} aria-hidden className={`shrink-0 text-muted transition-transform duration-300 ease-snap motion-reduce:transition-none ${open ? "rotate-90" : "rtl:-scale-x-100"}`} />;
  const label = (
    <>
      <span className="grid h-[34px] w-[34px] shrink-0 place-items-center rounded-btn bg-selected text-ink-soft" aria-hidden>
        <RowIcon size={18} />
      </span>
      <span className="min-w-0 flex-1">
        <span className="block text-[14px] leading-5 font-medium">{name}</span>
        {line && <span className="block text-[12px] leading-4 text-muted">{line}</span>}
      </span>
    </>
  );
  const head = "flex min-h-14 w-full items-center gap-3.5 rounded-card px-3 py-2 text-start";

  return (
    <div ref={row} data-setting={id} className={`scroll-my-2 rounded-card transition-[background-color,margin] duration-150 motion-reduce:transition-none ${open ? "my-1" : ""} ${open || active ? "bg-hover" : ""}`}>
      {form && !control ? (
        <button type="button" data-act aria-expanded={open} aria-controls={formId} onClick={onToggle} className={`${head} transition-colors duration-150 ${open ? "" : "hover:bg-hover"}`}>
          {label}
          <span className="flex min-w-0 max-w-[45%] items-center gap-2 text-muted">
            {value}
            {arrow}
          </span>
        </button>
      ) : (
        <div className={head}>
          {label}
          <div data-act className="shrink-0">
            {control}
          </div>
          {form && (
            <button type="button" aria-label={name} aria-expanded={open} aria-controls={formId} onClick={onToggle} className="-me-1.5 grid h-7 w-7 shrink-0 place-items-center rounded-btn hover:bg-selected">
              {arrow}
            </button>
          )}
        </div>
      )}
      {error && (
        <div className="ps-[60px] pe-3 pb-3">
          <ErrorNote message={error} />
        </div>
      )}
      {form && (
        <div
          id={formId}
          role="region"
          aria-label={name}
          inert={!open}
          onTransitionEnd={(e) => {
            if (open && e.target === e.currentTarget) show();
          }}
          className={`grid transition-[grid-template-rows] duration-300 ease-snap motion-reduce:transition-none ${open ? "grid-rows-[1fr]" : "grid-rows-[0fr]"}`}
        >
          <div className="min-h-0 overflow-hidden">{seen && <div className="settings-form ps-[60px] pe-4 pt-1.5 pb-5">{form}</div>}</div>
        </div>
      )}
    </div>
  );
}
