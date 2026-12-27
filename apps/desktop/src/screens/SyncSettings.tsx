// Settings → Sync: one workspace on several computers, through the person's
// own relay. Turning it on, the computers, a lost one, replaced versions, and
// taking this computer out.

import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import { encode } from "uqr";
import { LaptopIcon, RefreshIcon, Tick02Icon } from "../components/icons";
import * as api from "../lib/api";
import { routeHref, useStore } from "../lib/store";
import type { RelayStatus } from "../lib/types";
import { guideFor } from "../lib/guides";
import { guideCheck, needsNewCode, others, setupSteps, syncState, type LostCheck } from "../lib/sync";
import {
  syncComputerName,
  syncKeptVersions,
  syncLostComputer,
  syncLostComputerDone,
  syncNow,
  syncPairingCode,
  syncRemoveLost,
  syncRemoveThisComputer,
  syncSetCloudflareToken,
  syncTurnOff,
  syncStatus,
  syncTurnOn,
} from "../lib/syncApi";
import type { KeptVersion, LostComputer, SyncDevice, SyncStatus } from "../lib/syncTypes";
import { CopyBox, GuideLimits, GuideSteps, GuideTroubleshooting } from "../components/Guide";
import { JoinForm } from "../components/SyncJoin";
import { KeptActions, kindLabel, versionText } from "../components/SyncNotices";
import { Button, ErrorNote, Modal, ModalHeader, Spinner, TextField, useToast } from "../components/ui";
import { SettingsSection } from "./AppearanceSettings";
import { coreMessage, errorText, t } from "../i18n";
import { formatList, formatNumber, relativeTime } from "../i18n/format";

const since = (at: string) => relativeTime(new Date(at));

/** Read again on every change, and every few seconds: "last synced" goes on. */
function useSyncStatus(): { status: SyncStatus | null; error: unknown; reload: () => Promise<void> } {
  const { postsVersion } = useStore();
  const [status, setStatus] = useState<SyncStatus | null>(null);
  const [error, setError] = useState<unknown>(null);
  const reload = useCallback(
    () =>
      syncStatus().then(
        (s) => {
          setStatus(s);
          setError(null);
        },
        (e: unknown) => setError(e),
      ),
    [],
  );
  useEffect(() => {
    void reload();
    const every = window.setInterval(() => void reload(), 5000);
    return () => window.clearInterval(every);
  }, [reload, postsVersion]);
  return { status, error, reload };
}

export function SyncSettings() {
  const { status, error, reload } = useSyncStatus();
  if (!status) return <SettingsSection title={t("sync.title")}>{error ? <ErrorNote message={errorText(error)} /> : <Spinner />}</SettingsSection>;
  if (!status.enabled)
    return (
      <>
        <SetUp onOn={reload} />
        <Join />
      </>
    );
  return <Running status={status} reload={reload} />;
}

/** `folded`: this workspace syncs already, so joining another one is rare. */
function Join({ folded = false }: { folded?: boolean }) {
  const [open, setOpen] = useState(!folded);
  return (
    <SettingsSection title={t("sync.join.title")} description={t("sync.join.description")}>
      {open ? <JoinForm /> : <Button onClick={() => setOpen(true)}>{t("sync.join.enter")}</Button>}
    </SettingsSection>
  );
}

// ---------------------------------------------------------------- turning it on

/** The media bucket's name when it is a Cloudflare R2 bucket. */
const r2Bucket = () => api.storageSettings().then((s) => (s && s.endpoint.includes("r2.cloudflarestorage.com") ? s.bucket : null));

function SetUp({ onOn }: { onOn: () => Promise<void> }) {
  const toast = useToast();
  const { postsVersion } = useStore();
  const [relay, setRelay] = useState<RelayStatus | null>(null);
  const [bucket, setBucket] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [busy, setBusy] = useState<"update" | "on" | null>(null);
  const [error, setError] = useState<string | null>(null);

  const look = useCallback(async () => {
    const [r, b] = await Promise.all([api.relayStatus(), r2Bucket()]);
    setRelay(r);
    setBucket(b);
  }, []);
  useEffect(() => {
    look().catch((e) => setError(errorText(e)));
  }, [look, postsVersion]);
  useEffect(() => {
    syncComputerName().then((n) => setName((now) => now || n)).catch(() => {});
  }, []);

  const run = async (what: "update" | "on", work: () => Promise<unknown>) => {
    setBusy(what);
    setError(null);
    try {
      await work();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(null);
    }
  };

  const steps = relay && setupSteps(relay, bucket);
  const ready = !!steps?.every((s) => s.done);
  const link = (tab: "relay" | "media-hosting", text: string) => (
    <a href={routeHref({ name: "settings", tab })} className="text-ink underline underline-offset-2">
      {text}
    </a>
  );
  const words = {
    relay: { done: t("sync.need.relayDone"), todo: t("sync.need.relay"), later: t("sync.need.relay"), act: link("relay", t("sync.need.relayLink")) },
    bucket: { done: t("sync.need.bucketDone", { bucket: bucket ?? "" }), todo: t("sync.need.bucket"), later: t("sync.need.bucket"), act: link("media-hosting", t("sync.need.bucketLink")) },
    update: {
      done: t("sync.need.updateDone"),
      todo: t("sync.need.update"),
      later: t("sync.need.updateLater"),
      act: (
        <Button size="sm" busy={busy === "update"} onClick={() => void run("update", async () => setRelay(await api.relayUpdate()))}>
          {t("relay.update")}
        </Button>
      ),
    },
  };

  return (
    <SettingsSection
      title={t("sync.title")}
      description={
        <>
          {t("sync.intro")} {t("sync.privacy")}
        </>
      }
    >
      {!steps ? (
        error ? <ErrorNote message={error} /> : <Spinner />
      ) : (
        <form
          className="flex flex-col gap-5"
          onSubmit={(e) => {
            e.preventDefault();
            if (!ready || busy) return;
            void run("on", async () => {
              await syncTurnOn(name);
              toast(t("sync.turnedOnToast"));
              await onOn();
            });
          }}
        >
          <div>
            <h3 className="font-medium">{t("sync.need")}</h3>
            <ul className="mt-2 divide-y divide-line rounded-btn border border-line">
              {steps.map((s) => (
                <li key={s.id} className="flex min-h-11 items-center gap-3 px-3 py-2">
                  <span className={`grid h-5 w-5 shrink-0 place-items-center rounded-full ${s.done ? "bg-ok-bg text-ok-ink" : "border border-line-strong"}`} aria-hidden>
                    {s.done && <Tick02Icon size={12} />}
                  </span>
                  <span className={`min-w-0 flex-1 ${s.done || s.next ? "" : "text-muted"}`}>{words[s.id][s.done ? "done" : s.next ? "todo" : "later"]}</span>
                  {s.next && <span className="shrink-0">{words[s.id].act}</span>}
                </li>
              ))}
            </ul>
          </div>
          {ready && <TextField label={t("sync.computerName")} value={name} onChange={setName} hint={t("sync.computerNameHint")} />}
          {error && <ErrorNote message={error} />}
          <div className="flex items-center gap-3">
            <Button type="submit" variant="primary" busy={busy === "on"} disabled={!ready || !!busy}>
              {t("sync.turnOn")}
            </Button>
            {busy === "on" && (
              <p role="status" className="text-[12px] text-muted">
                {t("sync.turningOn")}
              </p>
            )}
          </div>
        </form>
      )}
    </SettingsSection>
  );
}

// ---------------------------------------------------------------- while it is on

function stateLine(s: SyncStatus): string {
  const now = syncState(s);
  switch (now.kind) {
    case "synced":
      return t("sync.state.synced", { when: since(now.at) });
    case "waiting":
      return t("sync.state.waiting", { count: formatNumber(now.count) });
    case "problem":
      return t("sync.state.problem");
    default:
      return t("sync.state.starting");
  }
}

function Running({ status, reload }: { status: SyncStatus; reload: () => Promise<void> }) {
  const [lost, setLost] = useState<LostComputer | null>(null);
  const [pairing, setPairing] = useState(false);
  const [removing, setRemoving] = useState<SyncDevice | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const loadLost = useCallback(() => syncLostComputer().then(setLost).catch(() => {}), []);
  const names = status.devices.map((d) => d.id).join();
  useEffect(() => {
    void loadLost();
  }, [loadLost, names]);

  const blocked = needsNewCode(status);
  const rest = others(status);
  const now = async () => {
    setBusy(true);
    setError(null);
    try {
      await syncNow();
    } catch (e) {
      setError(errorText(e));
    } finally {
      await reload();
      setBusy(false);
    }
  };

  return (
    <>
      <SettingsSection title={t("sync.title")} description={stateLine(status)}>
        <div className="flex flex-col gap-4">
          {(status.problem || error) && <ErrorNote message={coreMessage(status.problem, status.problemCoded) ?? error ?? ""} />}
          {blocked && (
            <div className="rounded-btn border border-line px-4 py-3.5">
              <h3 className="mb-3 font-medium">{t("sync.newCode.title")}</h3>
              <JoinForm askName={false} onRenewed={() => void reload()} />
            </div>
          )}
          <div>
            <h3 className="font-medium">{t("sync.computers")}</h3>
            <ul className="mt-2 divide-y divide-line rounded-btn border border-line">
              {[...status.devices.filter((d) => d.thisComputer), ...rest].map((d) => (
                <li key={d.id} className="flex min-h-12 items-center gap-3 px-3 py-2">
                  <LaptopIcon size={16} className="shrink-0 text-muted" aria-hidden />
                  <div className="min-w-0 flex-1">
                    <p className="truncate font-medium">{d.name}</p>
                    <p className="text-[12px] text-muted">
                      {d.thisComputer ? t("sync.thisComputer") : t("sync.seen", { when: since(d.lastSeen) })}
                      {!blocked && status.sender === d.name && (
                        <span title={t("sync.sendsHint")}>
                          {" · "}
                          {t("sync.sends")}
                        </span>
                      )}
                    </p>
                  </div>
                  {!d.thisComputer && !blocked && (
                    <Button size="sm" variant="ghost" className="text-st-failed" onClick={() => setRemoving(d)}>
                      {t("sync.lost.button")}
                    </Button>
                  )}
                </li>
              ))}
            </ul>
            {rest.length > 0 && !blocked && <p className="mt-2 text-[12px] text-muted">{t("sync.sendsHint")}</p>}
          </div>
          {status.waiting > 0 && (
            <p className="text-muted">
              {t("sync.waitingRow")}: <span className="text-ink tabular-nums">{formatNumber(status.waiting)}</span>
            </p>
          )}
          {!blocked && (
            <div className="flex flex-wrap items-center gap-2">
              <Button variant="primary" disabled={!!lost && !lost.finished} onClick={() => setPairing(true)}>
                {t("sync.add")}
              </Button>
              <Button busy={busy} onClick={() => void now()}>
                {!busy && <RefreshIcon size={14} aria-hidden />}
                {t("sync.now")}
              </Button>
            </div>
          )}
        </div>
      </SettingsSection>
      {lost && !blocked && (
        <LostGuide
          lost={lost}
          onChange={setLost}
          reload={loadLost}
          onShowCode={() => setPairing(true)}
          onAgain={() => setRemoving(status.devices.find((d) => d.name === lost.computer) ?? null)}
        />
      )}
      <Kept />
      {!blocked && <Join folded />}
      {rest.length > 0 || blocked ? <Leave /> : <TurnOff onOff={reload} />}
      {pairing && <PairingCode onClose={() => setPairing(false)} />}
      {removing && (
        <RemoveLost
          device={removing}
          onClose={() => setRemoving(null)}
          onRemoved={(l) => {
            setRemoving(null);
            setLost(l);
            void reload();
          }}
          onFailed={() => void loadLost()}
        />
      )}
    </>
  );
}

// ---------------------------------------------------------------- the pairing code

/** The code as a picture. Always dark on white: cameras need the contrast. */
function QrCode({ text }: { text: string }) {
  const { path, size } = useMemo(() => {
    const qr = encode(text, { ecc: "L", border: 3 });
    let d = "";
    qr.data.forEach((row, y) => row.forEach((dark, x) => dark && (d += `M${x} ${y}h1v1h-1z`)));
    return { path: d, size: qr.size };
  }, [text]);
  return (
    <svg viewBox={`0 0 ${size} ${size}`} role="img" aria-label={t("sync.pair.qr")} className="mx-auto [shape-rendering:crispEdges] h-[300px] w-[300px] rounded-btn">
      <rect width={size} height={size} fill="#fff" />
      <path d={path} fill="#000" />
    </svg>
  );
}

function PairingCode({ onClose }: { onClose: () => void }) {
  const [code, setCode] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [qr, setQr] = useState(false);
  useEffect(() => {
    syncPairingCode()
      .then(setCode)
      .catch((e) => setError(errorText(e)));
  }, []);
  return (
    <Modal label={t("sync.pair.title")} onClose={onClose} className="w-[min(480px,100%)]">
      <ModalHeader title={t("sync.pair.title")} onClose={onClose} />
      <div className="scroll-quiet flex min-h-0 flex-col gap-4 overflow-y-auto p-5">
        <p>{t("sync.pair.how")}</p>
        {error ? (
          <ErrorNote message={error} />
        ) : !code ? (
          <Spinner />
        ) : (
          <>
            <CopyBox value={code} label={t("sync.pair.copy")} />
            <p className="text-[12px] text-muted">{t("sync.pair.warning")}</p>
            {qr && <QrCode text={code} />}
            <div className="flex justify-between gap-2">
              <Button variant="ghost" aria-expanded={qr} onClick={() => setQr((q) => !q)}>
                {qr ? t("sync.pair.hideQr") : t("sync.pair.showQr")}
              </Button>
              <Button onClick={onClose}>{t("common.done")}</Button>
            </div>
          </>
        )}
      </div>
    </Modal>
  );
}

// ---------------------------------------------------------------- a lost computer

function RemoveLost({ device, onClose, onRemoved, onFailed }: { device: SyncDevice; onClose: () => void; onRemoved: (l: LostComputer) => void; onFailed: () => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const remove = async () => {
    setBusy(true);
    setError(null);
    try {
      onRemoved(await syncRemoveLost(device.id));
    } catch (e) {
      setError(errorText(e));
      setBusy(false);
      onFailed();
    }
  };
  const title = t("sync.lost.title", { name: device.name });
  return (
    <Modal label={title} onClose={() => !busy && onClose()} className="w-[min(480px,100%)]">
      <ModalHeader title={title} onClose={() => !busy && onClose()} />
      <div className="flex flex-col gap-3 p-5">
        <p>{t("sync.lost.stillHave")}</p>
        <p>{t("sync.lost.explains")}</p>
        {error && <ErrorNote message={error} />}
        {busy && (
          <p role="status" className="text-[12px] text-muted">
            {t("sync.lost.busy")}
          </p>
        )}
        <div className="mt-2 flex justify-end gap-2">
          <Button onClick={onClose} disabled={busy}>
            {t("common.cancel")}
          </Button>
          <Button variant="danger" busy={busy} onClick={() => void remove()}>
            {t("sync.lost.confirm")}
          </Button>
        </div>
      </div>
    </Modal>
  );
}

function LostGuide({
  lost,
  onChange,
  reload,
  onShowCode,
  onAgain,
}: {
  lost: LostComputer;
  onChange: (l: LostComputer | null) => void;
  reload: () => Promise<void>;
  onShowCode: () => void;
  onAgain: () => void;
}) {
  const guide = guideFor("sync-lost-computer")!;
  const [error, setError] = useState<string | null>(null);

  if (!lost.finished)
    return (
      <SettingsSection title={t("sync.lost.halfTitle", { name: lost.computer })} description={t("sync.lost.half")}>
        <Button variant="primary" onClick={onAgain}>
          {t("sync.lost.again")}
        </Button>
      </SettingsSection>
    );

  const done = async () => {
    try {
      await syncLostComputerDone();
      onChange(null);
    } catch (e) {
      setError(errorText(e));
    }
  };
  const line = (state: ReturnType<typeof guideCheck>, text: string, action?: ReactNode) => (
    <div className={`mt-2 flex flex-wrap items-center gap-2 text-[12px] ${state === "done" ? "text-ok-ink" : "text-muted"}`}>
      {state === "done" && <Tick02Icon size={13} className="shrink-0" aria-hidden />}
      <span>{text}</span>
      {action}
    </div>
  );
  const checkAgain = (
    <Button size="sm" onClick={() => void reload()}>
      {t("sync.lost.checkAgain")}
    </Button>
  );
  const seen = (check: string): { done: boolean; note: ReactNode } | null => {
    if (check !== "new_token" && check !== "old_token" && check !== "computers_back") return null;
    const state = guideCheck(check satisfies LostCheck, lost);
    const note =
      check === "new_token" ? (
        state === "done" ? (
          line(state, t("sync.lost.tokenSaved"))
        ) : (
          <NewToken onSaved={reload} />
        )
      ) : check === "old_token" ? (
        line(
          state,
          state === "later" ? t("sync.lost.oldLater") : state === "done" ? t("sync.lost.oldGone") : state === "todo" ? t("sync.lost.oldWorks") : t("sync.lost.oldUnknown"),
          (state === "todo" || state === "unknown") && checkAgain,
        )
      ) : (
        <>
          <Button size="sm" className="mt-2" onClick={onShowCode}>
            {t("sync.lost.showCode")}
          </Button>
          {line(state, state === "done" ? t("sync.lost.allBack") : t("sync.lost.waiting", { names: formatList(lost.waiting) }))}
        </>
      );
    return { done: state === "done", note };
  };

  return (
    <SettingsSection title={t("sync.lost.guideTitle", { name: lost.computer })}>
      <GuideLimits guide={guide} title={t("sync.lost.limits")} />
      <GuideSteps guide={guide} values={{}} checks={seen} />
      <GuideTroubleshooting guide={guide} values={{}} />
      {error && (
        <div className="mt-4">
          <ErrorNote message={error} />
        </div>
      )}
      <Button className="mt-6" onClick={() => void done()}>
        {t("sync.lost.done")}
      </Button>
    </SettingsSection>
  );
}

function NewToken({ onSaved }: { onSaved: () => Promise<void> }) {
  const [token, setToken] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      await syncSetCloudflareToken(token.trim());
      setToken("");
      await onSaved();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <form
      className="mt-3 flex flex-col gap-3"
      onSubmit={(e) => {
        e.preventDefault();
        if (token.trim() && !busy) void save();
      }}
    >
      <TextField label={t("sync.lost.newToken")} kind="password" value={token} onChange={setToken} hint={t("relay.tokenHint")} />
      {error && <ErrorNote message={error} />}
      <div>
        <Button type="submit" variant="primary" busy={busy} disabled={!token.trim()}>
          {t("sync.lost.useToken")}
        </Button>
      </div>
    </form>
  );
}

// ---------------------------------------------------------------- replaced versions

function Kept() {
  const { postsVersion } = useStore();
  const [kept, setKept] = useState<KeptVersion[] | null>(null);
  const load = useCallback(() => syncKeptVersions().then(setKept).catch(() => setKept([])), []);
  useEffect(() => {
    void load();
  }, [load, postsVersion]);
  return (
    <SettingsSection title={t("sync.kept.title")} description={t("sync.kept.description")}>
      {!kept ? (
        <Spinner />
      ) : !kept.length ? (
        <p className="text-muted">{t("sync.kept.empty")}</p>
      ) : (
        <ul className="divide-y divide-line rounded-btn border border-line">
          {kept.map((k) => (
            <li key={k.seq} className="flex flex-wrap items-center gap-x-3 gap-y-2 px-3 py-2.5">
              <div className="min-w-[200px] flex-1">
                <p dir="auto" className="line-clamp-2 break-words">
                  {versionText(k)}
                </p>
                <p className="text-[12px] text-muted">{t("sync.kept.from", { kind: kindLabel(k.kind), name: k.deviceName, when: since(k.keptAt) })}</p>
              </div>
              <KeptActions version={k} onDone={load} />
            </li>
          ))}
        </ul>
      )}
    </SettingsSection>
  );
}

// ---------------------------------------------------------------- the end

function Leave() {
  const [asked, setAsked] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const leave = async () => {
    setBusy(true);
    setError(null);
    try {
      await syncRemoveThisComputer();
    } catch (e) {
      setError(errorText(e));
      setBusy(false);
    }
  };
  return (
    <SettingsSection title={t("sync.leave.title")} description={t("sync.leave.description")}>
      <div className="flex flex-col gap-3">
        {error && <ErrorNote message={error} />}
        <div className="flex flex-wrap items-center gap-2">
          <Button variant={asked ? "danger" : "secondary"} busy={busy} onClick={() => (asked ? void leave() : setAsked(true))}>
            {asked ? t("sync.leave.confirm") : t("sync.leave.button")}
          </Button>
          {asked && !busy && (
            <Button variant="ghost" onClick={() => setAsked(false)}>
              {t("common.cancel")}
            </Button>
          )}
          {asked && (
            <p role="status" className="text-[12px] text-muted">
              {busy ? t("sync.leave.busy") : t("sync.leave.running")}
            </p>
          )}
        </div>
      </div>
    </SettingsSection>
  );
}

function TurnOff({ onOff }: { onOff: () => Promise<void> }) {
  const toast = useToast();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const off = async () => {
    setBusy(true);
    setError(null);
    try {
      await syncTurnOff();
      toast(t("sync.off.toast"));
      await onOff();
    } catch (e) {
      setError(errorText(e));
      setBusy(false);
    }
  };
  return (
    <SettingsSection title={t("sync.off.title")} description={t("sync.off.description")}>
      <div className="flex flex-col items-start gap-3">
        {error && <ErrorNote message={error} />}
        <Button busy={busy} onClick={() => void off()}>
          {t("sync.off.button")}
        </Button>
      </div>
    </SettingsSection>
  );
}
