// "Join a synced workspace": a pairing code from another computer brings its
// workspace here. Used in Settings, Sync and on the first screen.

import { useEffect, useId, useState } from "react";
import { requestSwitch, useWorkspaces } from "../lib/workspaceApi";
import type { Workspace } from "../lib/workspaceTypes";
import { syncComputerName, syncJoin } from "../lib/syncApi";
import { Button, ErrorNote, TextField, useToast } from "./ui";
import { errorText, t } from "../i18n";

export function JoinForm({ openAtOnce = false, askName = true, onRenewed }: { openAtOnce?: boolean; askName?: boolean; onRenewed?: () => void }) {
  const toast = useToast();
  const before = useWorkspaces();
  const codeId = useId();
  const [code, setCode] = useState("");
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [joined, setJoined] = useState<Workspace | null>(null);
  useEffect(() => {
    if (askName) syncComputerName().then((n) => setName((now) => now || n)).catch(() => {});
  }, [askName]);

  const join = async () => {
    setBusy(true);
    setError(null);
    try {
      const w = await syncJoin(code, name);
      setCode("");
      if (before?.some((b) => b.id === w.id)) {
        // It was here already and took the new keys.
        toast(t("sync.join.renewed"));
        onRenewed?.();
      } else if (openAtOnce) requestSwitch({ id: w.id });
      else setJoined(w);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  if (joined)
    return (
      <div role="status" className="flex flex-wrap items-center gap-3 rounded-btn border border-ok-line bg-ok-bg px-3 py-2.5">
        <p className="min-w-0 flex-1 text-ok-ink">{t("sync.join.done", { name: joined.name })}</p>
        <Button onClick={() => requestSwitch({ id: joined.id })}>{t("sync.join.open", { name: joined.name })}</Button>
      </div>
    );
  return (
    <form
      className="flex flex-col gap-4"
      onSubmit={(e) => {
        e.preventDefault();
        if (code.trim() && !busy) void join();
      }}
    >
      <div className="flex flex-col gap-1.5">
        <label htmlFor={codeId} className="text-[13px] font-medium">
          {t("sync.join.code")}
        </label>
        <textarea
          id={codeId}
          value={code}
          onChange={(e) => setCode(e.target.value)}
          rows={3}
          spellCheck={false}
          autoComplete="off"
          aria-describedby={`${codeId}-hint`}
          className="resize-none rounded-btn border border-line-strong bg-field px-3 py-2 font-mono text-[12px] break-all outline-none focus:border-ink"
        />
        <p id={`${codeId}-hint`} className="text-[12px] text-muted">
          {t("sync.join.codeHint")}
        </p>
      </div>
      {askName && <TextField label={t("sync.computerName")} value={name} onChange={setName} hint={t("sync.computerNameHint")} />}
      {error && <ErrorNote message={error} />}
      <div className="flex items-center gap-3">
        <Button type="submit" variant="primary" busy={busy} disabled={!code.trim()}>
          {t("sync.join.button")}
        </Button>
        {busy && (
          <p role="status" className="text-[12px] text-muted">
            {t("sync.join.busy")}
          </p>
        )}
      </div>
    </form>
  );
}
