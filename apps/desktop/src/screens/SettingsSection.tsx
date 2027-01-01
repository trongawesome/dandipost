import type { ReactNode } from "react";

/**
 * One part of a setting's form. The first part has no title: the setting's row
 * in the panel (SettingsPanel) already says what it is.
 */
export function SettingsSection({ title, description, action, children }: { title?: string; description?: ReactNode; action?: ReactNode; children: ReactNode }) {
  return (
    <section className="not-first:mt-6 not-first:border-t not-first:border-line not-first:pt-6">
      {(title || description || action) && (
        <div className="mb-4 flex items-start gap-4">
          <div className="flex-1">
            {title && <h3 className="font-medium">{title}</h3>}
            {description && <div className={`text-muted ${title ? "mt-1" : ""}`}>{description}</div>}
          </div>
          {action}
        </div>
      )}
      {children}
    </section>
  );
}
