// Settings → General → Updates: the switch, and one row with this version and
// where the update is. Nothing here opens the alert.

import { useState } from "react";
import { DOWNLOAD_PAGE, UpdateBar, say, updateDetail } from "../components/Update";
import { Button, ErrorNote, Toggle } from "../components/ui";
import { openExternal } from "../lib/api";
import { checkForUpdate, requestRestart, setUpdateAutomatic, useUpdate } from "../lib/updateApi";
import { settingsWords, updateContent } from "../lib/updateWords";
import { errorText, t, tr } from "../i18n";
import { relativeTime } from "../i18n/format";

export function UpdateSettings() {
  const view = useUpdate();
  const [error, setError] = useState<string | null>(null);
  if (!view) return null;
  if (!view.supported)
    return (
      <p className="text-muted">
        {tr("updates.settings.notThisCopy", {
          link: (
            <a href={DOWNLOAD_PAGE} target="_blank" rel="noreferrer" className="underline underline-offset-2">
              GitHub
            </a>
          ),
        })}
      </p>
    );
  const attempt = (work: Promise<void>) => {
    setError(null);
    work.catch((e) => setError(errorText(e)));
  };
  const status = view.status;
  const s = status.state;
  const content = updateContent(view);
  const words = settingsWords(view);
  const line = words ? say(words) : content ? updateDetail(content) : view.lastCheckedAt && t("updates.settings.lastChecked", { when: relativeTime(new Date(view.lastCheckedAt)) });
  return (
    <div className="flex flex-col gap-5">
      <Toggle label={t("updates.settings.automatic")} description={view.access === "free" ? t("updates.settings.automaticDescription") : undefined} checked={view.automatic} onChange={(on) => attempt(setUpdateAutomatic(on))} />
      <div>
        <div className="flex min-h-8 flex-wrap items-center justify-between gap-x-6 gap-y-2">
          <p className="font-medium">{t("updates.settings.version", { version: view.current })}</p>
          <div className="flex items-center gap-3">
            <p className="text-muted tabular-nums" aria-live={s === "downloading" ? "off" : "polite"}>
              {line}
            </p>
            {s === "ready" && (
              <Button variant="primary" onClick={requestRestart}>
                {t("updates.settings.restart")}
              </Button>
            )}
            {s === "available" && (
              <Button variant="primary" onClick={() => void openExternal(DOWNLOAD_PAGE)}>
                {t("updates.action.download")}
              </Button>
            )}
            {(s === "idle" || s === "checking" || s === "upToDate" || s === "failed") && (
              <Button busy={s === "checking"} onClick={() => attempt(checkForUpdate())}>
                {t("updates.settings.checkNow")}
              </Button>
            )}
          </div>
        </div>
        {status.state === "failed" && <p className="mt-1 text-muted">{t(`updates.reason.${status.reason.kind}`)}</p>}
        {content && content.bar !== null && (s === "downloading" || s === "preparing") && (
          <div className="mt-3">
            <UpdateBar bar={content.bar} label={say(content.title)} />
          </div>
        )}
      </div>
      {error && <ErrorNote message={error} />}
    </div>
  );
}
