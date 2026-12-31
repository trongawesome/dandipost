// Everything about an update outside Settings, all drawn from one state
// (lib/updateApi.ts): the rail's button with a ring that fills, the alert it
// opens, and the question before a restart that would lose an open post.

import { useEffect, useRef, useState } from "react";
import { ArrowDown02Icon } from "./icons";
import { Button, Modal, escapeLayer } from "./ui";
import { openExternal } from "../lib/api";
import { checkForUpdate, closeUpdateAlert, openUpdateAlert, requestRestart, restartToUpdate, setRestartHost, useUpdate, useUpdateAlertOpen } from "../lib/updateApi";
import { amount, timeLeft, updateContent, type UpdateAction, type UpdateContent, type Words } from "../lib/updateWords";
import { t, type MessageKey } from "../i18n";
import { formatNumber } from "../i18n/format";

export const DOWNLOAD_PAGE = "https://github.com/trongawesome/dandipost/releases/latest";

export const say = (w: Words): string => t(w.key as MessageKey, w.params);

/** The line under the title: a download's megabytes and time left, or the state's own words. */
export function updateDetail(c: UpdateContent): string | null {
  if (!c.progress) return c.detail && say(c.detail);
  const a = amount(c.progress);
  if (!a) return null;
  const n = (v: number) => formatNumber(v, { minimumFractionDigits: a.decimals, maximumFractionDigits: a.decimals });
  const size = a.total === null ? t("updates.amountOnly", { received: n(a.received) }) : t("updates.amount", { received: n(a.received), total: n(a.total) });
  const left = timeLeft(c.progress);
  return left ? t("updates.amountAndTime", { amount: size, time: say(left) }) : size;
}

export function UpdateBar({ bar, label }: { bar: number | "moving"; label: string }) {
  const moving = bar === "moving";
  return (
    <div
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={moving ? undefined : Math.floor(bar * 100)}
      className="h-1.5 overflow-hidden rounded-full bg-track"
    >
      <div className={`h-full rounded-full bg-accent ${moving ? "update-moving w-1/3" : "transition-[width] duration-300 ease-linear"}`} style={moving ? undefined : { width: `${bar * 100}%` }} />
    </div>
  );
}

/** Above Settings in the rail while an update is on its way or waiting. */
export function RailUpdate() {
  const view = useUpdate();
  if (!view) return null;
  const s = view.status;
  if (!["available", "downloading", "preparing", "ready", "waiting", "installing"].includes(s.state)) return null;
  const c = updateContent(view)!;
  const label = say(c.title);
  const ring = c.bar;
  const round = 2 * Math.PI * 12;
  return (
    <button
      type="button"
      onClick={openUpdateAlert}
      aria-label={label}
      title={label}
      className="relative flex h-9 w-9 items-center justify-center rounded-item text-muted transition-colors hover:bg-hover hover:text-ink"
    >
      <svg width="28" height="28" viewBox="0 0 28 28" fill="none" aria-hidden className={`absolute ${ring === "moving" ? "animate-spin" : "-rotate-90"}`}>
        <circle cx="14" cy="14" r="12" strokeWidth="2" className="stroke-track" />
        {ring !== null && (
          <circle cx="14" cy="14" r="12" strokeWidth="2" strokeLinecap="round" strokeDasharray={round} strokeDashoffset={round * (1 - (ring === "moving" ? 0.25 : ring))} className="stroke-accent transition-[stroke-dashoffset] duration-300" />
        )}
      </svg>
      <ArrowDown02Icon size={14} aria-hidden />
      {(view.unseen || s.state === "available") && <span className="absolute top-[3px] end-[3px] h-[7px] w-[7px] rounded-full bg-accent ring-2 ring-window" aria-hidden />}
    </button>
  );
}

const act: Record<UpdateAction, () => void> = {
  hide: closeUpdateAlert,
  later: closeUpdateAlert,
  ok: closeUpdateAlert,
  restart: requestRestart,
  download: () => {
    void openExternal(DOWNLOAD_PAGE);
    closeUpdateAlert();
  },
  tryAgain: () => void checkForUpdate(),
};

/** The alert, beside the rail's button. Never opens by itself, and covers nothing: work goes on under it. */
function UpdateAlert() {
  const view = useUpdate();
  const open = useUpdateAlertOpen();
  const box = useRef<HTMLDivElement>(null);
  const content = view && open ? updateContent(view) : null;
  const shown = !!content;
  useEffect(() => {
    if (!shown) return;
    const before = document.activeElement as HTMLElement | null;
    box.current?.focus();
    return () => {
      if (!document.activeElement || document.activeElement === document.body) before?.focus?.();
    };
  }, [shown]);
  // The menu can open it over the post editor: Escape is then the alert's, not
  // the editor's. No blur comes when the focused alert closes, so `shown` counts too.
  const [focused, setFocused] = useState(false);
  const takesEscape = shown && focused;
  useEffect(() => {
    if (!takesEscape) return;
    escapeLayer.open();
    return () => escapeLayer.close();
  }, [takesEscape]);
  useEffect(() => {
    if (!shown) setFocused(false);
  }, [shown]);
  if (!content) return null;
  const title = say(content.title);
  return (
    <div
      ref={box}
      role="dialog"
      aria-label={title}
      tabIndex={-1}
      onFocus={() => setFocused(true)}
      onBlur={() => setFocused(false)}
      onKeyDown={(e) => {
        if (e.key !== "Escape") return;
        e.stopPropagation();
        closeUpdateAlert();
      }}
      className="anim-pop fixed start-[68px] bottom-4 z-50 w-[272px] rounded-dialog bg-elevated px-4 pt-[18px] pb-4 shadow-dialog outline-none"
    >
      <img src="/dandipost.svg" alt="" className="logo-mark h-14 w-14" />
      <div className="mt-[11px] px-[3px]">
        <h2 className="text-[13px] font-semibold" aria-live="polite">
          {title}
        </h2>
        {/* The line stays while a download has nothing to say yet, so the alert keeps its height. */}
        <p className="mt-[3px] min-h-[18px] text-[12px] text-muted tabular-nums">{updateDetail(content)}</p>
        {content.bar !== null && (
          <div className="mt-3.5 mb-0.5">
            <UpdateBar bar={content.bar} label={title} />
          </div>
        )}
      </div>
      {content.primary && (
        <div className="mt-4 flex gap-2">
          {[content.secondary, content.primary].map(
            (action) =>
              // Another action is another button: Hide, held down until the update was ready, must not restart.
              action && (
                <Button key={action} variant={action === content.primary && action !== "hide" ? "primary" : "secondary"} className="min-w-0 flex-1" onClick={act[action]}>
                  {t(`updates.action.${action}`)}
                </Button>
              ),
          )}
        </div>
      )}
    </div>
  );
}

export function UpdateHost({ editorOpen }: { editorOpen: boolean }) {
  const [asking, setAsking] = useState(false);
  const editor = useRef(editorOpen);
  editor.current = editorOpen;
  useEffect(() => {
    setRestartHost(() => {
      if (editor.current) setAsking(true);
      else void restartToUpdate();
    });
    return () => setRestartHost(null);
  }, []);
  return (
    <>
      <UpdateAlert />
      {asking && (
        <Modal label={t("updates.unsavedTitle")} onClose={() => setAsking(false)} className="w-[min(420px,100%)]">
          <div className="p-5">
            <h2 className="text-[15px] font-medium">{t("updates.unsavedTitle")}</h2>
            <p className="mt-2 text-muted">{t("updates.unsavedWarning")}</p>
            <div className="mt-5 flex justify-end gap-2">
              <Button onClick={() => setAsking(false)}>{t("workspaceSwitcher.keepEditing")}</Button>
              <Button
                variant="danger"
                onClick={() => {
                  setAsking(false);
                  void restartToUpdate();
                }}
              >
                {t("updates.discardAndRestart")}
              </Button>
            </div>
          </div>
        </Modal>
      )}
    </>
  );
}
