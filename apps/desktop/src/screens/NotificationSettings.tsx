// Settings → Desktop notifications and Settings → Email (Additions 0.12): the
// same four events, on this computer or through the person's own mail server.

import { useEffect, useState } from "react";
import { Notification02Icon } from "../components/icons";
import * as api from "../lib/api";
import type { EmailSettings, NoticeKinds, NotificationSettings as Settings, SmtpSecurity } from "../lib/types";
import { Button, ErrorNote, Modal, ModalHeader, Select, Spinner, TextField, Toggle, useToast } from "../components/ui";
import { SettingsSection } from "./SettingsSection";
import { errorText, t } from "../i18n";

const KINDS = (): { key: keyof NoticeKinds; label: string; description: string }[] => [
  { key: "failed", label: t("notifications.kind.failed"), description: t("notifications.kind.failedDescription") },
  { key: "attention", label: t("notifications.kind.attention"), description: t("notifications.kind.attentionDescription") },
  { key: "reconnect", label: t("notifications.kind.reconnect"), description: t("notifications.kind.reconnectDescription") },
  { key: "published", label: t("notifications.kind.published"), description: t("notifications.kind.publishedDescription") },
];

const anyOn = (k: NoticeKinds) => k.published || k.failed || k.attention || k.reconnect;

const EMPTY_EMAIL: EmailSettings = { host: "", port: 0, security: "starttls", username: "", password: "", from: "", to: "" };

const SECURITY: { value: SmtpSecurity; port: number }[] = [
  { value: "starttls", port: 587 },
  { value: "tls", port: 465 },
  { value: "none", port: 25 },
];

const securityLabel = (v: SmtpSecurity): string =>
  v === "starttls" ? t("notifications.email.securityStarttls") : v === "tls" ? t("notifications.email.securityTls") : t("notifications.email.securityNone");

/** One side's switches. Both sides are saved together, so the other side is read again first. */
function useKinds(side: "desktop" | "email") {
  const [kinds, setKinds] = useState<NoticeKinds | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    api
      .notificationSettings()
      .then((s) => setKinds(s[side]))
      .catch((e: Error) => setError(errorText(e)));
  }, [side]);
  const save = async (next: NoticeKinds) => {
    const before = kinds;
    setKinds(next);
    setError(null);
    try {
      const now: Settings = await api.notificationSettings();
      setKinds((await api.setNotificationSettings({ ...now, [side]: next }))[side]);
    } catch (e) {
      setKinds(before);
      setError(errorText(e));
    }
  };
  return { kinds, save, error, setError };
}

export function NotificationSettings() {
  const toast = useToast();
  const { kinds, save, error, setError } = useKinds("desktop");
  const [asking, setAsking] = useState<NoticeKinds | null>(null);

  const change = (key: keyof NoticeKinds, on: boolean) => {
    if (!kinds) return;
    const next = { ...kinds, [key]: on };
    // The first one turned on: say what happens before the computer asks.
    if (on && !anyOn(kinds)) setAsking(next);
    else void save(next);
  };

  const confirmDesktop = async () => {
    if (!asking) return;
    const next = asking;
    setAsking(null);
    await save(next);
    try {
      await api.sendTestNotification();
      toast(t("notifications.testSent"));
    } catch (e) {
      setError(t("notifications.testFailed", { error: errorText(e) }));
    }
  };

  if (!kinds) {
    return error ? <ErrorNote message={error} /> : <Spinner />;
  }

  return (
    <>
      <SettingsSection
        description={t("notifications.desktopDescription")}
      >
        <div className="flex flex-col gap-4">
          {KINDS().map((k) => (
            <Toggle key={k.key} label={k.label} description={k.description} checked={kinds[k.key]} onChange={(on) => change(k.key, on)} />
          ))}
        </div>
        {anyOn(kinds) && (
          <div className="mt-4">
            <Button
              size="sm"
              onClick={() =>
                api
                  .sendTestNotification()
                  .then(() => toast(t("notifications.testSent")))
                  .catch((e: Error) => setError(errorText(e)))
              }
            >
              {t("notifications.sendTest")}
            </Button>
          </div>
        )}
        {error && (
          <div className="mt-3">
            <ErrorNote message={error} />
          </div>
        )}
      </SettingsSection>

      {asking && (
        <Modal label={t("notifications.turnOnTitle")} onClose={() => setAsking(null)} className="w-[420px]">
          <ModalHeader title={t("notifications.turnOnTitle")} onClose={() => setAsking(null)} />
          <div className="flex flex-col gap-3 px-5 py-4">
            <span className="flex h-9 w-9 items-center justify-center rounded-full bg-hover text-ink" aria-hidden>
              <Notification02Icon size={16} />
            </span>
            <p>{t("notifications.turnOnBody")}</p>
            <p className="text-muted">{t("notifications.turnOnSaidNo")}</p>
          </div>
          <div className="flex justify-end gap-2 border-t border-line px-5 py-3">
            <Button onClick={() => setAsking(null)}>{t("notifications.notNow")}</Button>
            <Button variant="primary" onClick={() => void confirmDesktop()}>
              {t("notifications.turnOn")}
            </Button>
          </div>
        </Modal>
      )}
    </>
  );
}

export function EmailNoticeSettings() {
  const toast = useToast();
  const { kinds, save, error, setError } = useKinds("email");
  const [email, setEmail] = useState<EmailSettings | null | undefined>(undefined);
  useEffect(() => {
    api
      .emailSettings()
      .then(setEmail)
      .catch((e: Error) => setError(errorText(e)));
  }, [setError]);
  return (
    <SettingsSection description={t("notifications.email.description")}>
      {error && (
        <div className="mb-3">
          <ErrorNote message={error} />
        </div>
      )}
      {email === undefined || !kinds ? (
        !error && <Spinner />
      ) : (
        <EmailForm
          saved={email}
          onSaved={setEmail}
          kinds={kinds}
          onKind={(key, on) => void save({ ...kinds, [key]: on })}
          onForget={async () => {
            await api.clearEmailSettings();
            setEmail(null);
            if (anyOn(kinds)) await save({ published: false, failed: false, attention: false, reconnect: false });
            toast(t("notifications.email.removedToast"));
          }}
        />
      )}
    </SettingsSection>
  );
}

function EmailForm({
  saved,
  onSaved,
  kinds,
  onKind,
  onForget,
}: {
  saved: EmailSettings | null;
  onSaved: (e: EmailSettings) => void;
  kinds: NoticeKinds;
  onKind: (key: keyof NoticeKinds, on: boolean) => void;
  onForget: () => Promise<void>;
}) {
  const toast = useToast();
  const [form, setForm] = useState<EmailSettings>(() => ({ ...EMPTY_EMAIL, ...(saved ?? {}), password: "" }));
  const [editing, setEditing] = useState(!saved);
  const [busy, setBusy] = useState<"save" | "test" | "forget" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const set = (patch: Partial<EmailSettings>) => setForm((f) => ({ ...f, ...patch }));

  const run = async (what: "save" | "test" | "forget", f: () => Promise<void>) => {
    setBusy(what);
    setError(null);
    try {
      await f();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(null);
    }
  };

  if (saved && !editing) {
    return (
      <div className="flex flex-col gap-4">
        <div className="flex items-start justify-between gap-4 rounded-btn border border-line px-4 py-3">
          <div className="min-w-0">
            <p className="font-medium">{t("notifications.email.goTo", { to: saved.to })}</p>
            <p className="mt-0.5 truncate text-muted">
              {t("notifications.email.fromThrough", { from: saved.from, server: `${saved.host}:${saved.port}` })}
            </p>
          </div>
          <div className="flex shrink-0 gap-2">
            <Button size="sm" busy={busy === "test"} onClick={() => void run("test", async () => toast(t("notifications.email.testSent", { to: await api.sendTestEmail(null) })))}>
              {t("notifications.email.sendTest")}
            </Button>
            <Button size="sm" onClick={() => setEditing(true)}>
              {t("notifications.email.change")}
            </Button>
          </div>
        </div>
        {error && <ErrorNote message={error} />}
        <div className="flex flex-col gap-4">
          {KINDS().map((k) => (
            <Toggle key={k.key} label={k.label} description={k.description} checked={kinds[k.key]} onChange={(on) => onKind(k.key, on)} />
          ))}
        </div>
      </div>
    );
  }

  return (
    <form
      className="flex max-w-[440px] flex-col gap-4"
      onSubmit={(e) => {
        e.preventDefault();
        void run("save", async () => {
          const s = await api.setEmailSettings(form);
          onSaved(s);
          setForm({ ...s, password: "" });
          setEditing(false);
          toast(t("notifications.email.savedToast"));
        });
      }}
    >
      <TextField
        label={t("notifications.email.server")}
        value={form.host}
        onChange={(host) => set({ host })}
        placeholder="smtp.example.com" // i18n-ignore: an example address
        hint={t("notifications.email.serverHint")}
      />
      <div className="flex gap-3">
        <div className="flex flex-1 flex-col gap-1.5">
          <label htmlFor="smtp-security" className="text-[13px] font-medium">
            {t("notifications.email.security")}
          </label>
          <Select
            id="smtp-security"
            value={form.security}
            onChange={(e) => set({ security: e.target.value as SmtpSecurity, port: 0 })}
            className="h-9"
          >
            {SECURITY.map((s) => (
              <option key={s.value} value={s.value}>
                {securityLabel(s.value)}
              </option>
            ))}
          </Select>
        </div>
        <div className="w-[96px]">
          <TextField
            label={t("notifications.email.port")}
            value={form.port ? String(form.port) : ""}
            onChange={(v) => set({ port: Number(v.replace(/\D/g, "")) || 0 })}
            placeholder={String(SECURITY.find((s) => s.value === form.security)?.port ?? "")}
          />
        </div>
      </div>
      <TextField label={t("notifications.email.userName")} value={form.username} onChange={(username) => set({ username })} placeholder={t("notifications.email.userNamePlaceholder")} />
      <TextField
        label={t("notifications.email.password")}
        kind="password"
        value={form.password}
        onChange={(password) => set({ password })}
        hint={saved?.passwordSaved ? t("notifications.email.passwordKeep") : t("notifications.email.passwordAppHint")}
      />
      <TextField
        label={t("notifications.email.sendFrom")}
        value={form.from}
        onChange={(from) => set({ from })}
        placeholder="you@example.com" // i18n-ignore: an example address
      />
      <TextField
        label={t("notifications.email.sendTo")}
        value={form.to}
        onChange={(to) => set({ to })}
        placeholder="you@example.com" // i18n-ignore: an example address
      />
      {error && <ErrorNote message={error} />}
      <div className="flex flex-wrap gap-2">
        <Button type="submit" variant="primary" busy={busy === "save"}>
          {t("common.save")}
        </Button>
        <Button busy={busy === "test"} onClick={() => void run("test", async () => toast(t("notifications.email.testSent", { to: await api.sendTestEmail(form) })))}>
          {t("notifications.email.sendTest")}
        </Button>
        {saved && <Button onClick={() => setEditing(false)}>{t("common.cancel")}</Button>}
        {saved && (
          <Button variant="ghost" busy={busy === "forget"} onClick={() => void run("forget", onForget)}>
            {t("notifications.email.forget")}
          </Button>
        )}
      </div>
    </form>
  );
}
