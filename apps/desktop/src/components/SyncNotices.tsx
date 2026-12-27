// What a person sees about a post that lives on several computers: another
// one changed it (and the version that was replaced), or is sending it.

import { useState } from "react";
import { LaptopIcon } from "./icons";
import { useStore } from "../lib/store";
import { keptFor, senderOf, SETTING_NAMES } from "../lib/sync";
import { syncDiscardPrevious, syncRestorePrevious, type PostSync } from "../lib/syncApi";
import type { KeptVersion } from "../lib/syncTypes";
import type { Post } from "../lib/types";
import { Button, useToast } from "./ui";
import { errorText, hasMessage, t, type MessageKey } from "../i18n";
import { formatDate } from "../i18n/format";

export const kindLabel = (kind: string): string => {
  const key = `sync.kind.${kind}`;
  return t((hasMessage(key) ? key : "sync.kind.other") as MessageKey);
};

/** What a replaced version is recognised by. */
export const versionText = (v: KeptVersion): string => {
  if (v.kind === "setting") return SETTING_NAMES[v.id] ? t(SETTING_NAMES[v.id] as MessageKey) : v.id;
  return v.text || (v.kind === "post_content" ? t("sync.kept.noText") : kindLabel(v.kind));
};

const keptUntil = (k: KeptVersion) => formatDate(new Date(new Date(k.keptAt).getTime() + 30 * 86_400_000), "EEE d MMM");

/** Put a replaced version back, or delete it. */
export function KeptActions({ version, canRestore = true, onDone }: { version: KeptVersion; canRestore?: boolean; onDone?: () => void }) {
  const toast = useToast();
  const { postsChanged } = useStore();
  const [busy, setBusy] = useState<"restore" | "discard" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const run = async (what: "restore" | "discard") => {
    setBusy(what);
    setError(null);
    try {
      await (what === "restore" ? syncRestorePrevious : syncDiscardPrevious)(version.seq);
      if (what === "restore") toast(t("sync.kept.restored"));
      postsChanged();
      onDone?.();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(null);
    }
  };
  return (
    <>
      {canRestore && (
        <Button size="sm" busy={busy === "restore"} disabled={!!busy} onClick={() => void run("restore")}>
          {t("sync.kept.restore")}
        </Button>
      )}
      <Button size="sm" variant="ghost" busy={busy === "discard"} disabled={!!busy} onClick={() => void run("discard")}>
        {t("sync.kept.discard")}
      </Button>
      {error && (
        <p role="alert" className="basis-full text-[12px] text-danger-ink">
          {error}
        </p>
      )}
    </>
  );
}

/** "Changed on Home iMac", with the version that was replaced. Nothing when none is kept. */
export function ChangedElsewhere({ post, sync, onRestored }: { post: Post; sync: PostSync; onRestored?: () => void }) {
  const [open, setOpen] = useState(false);
  const k = keptFor(post, sync.kept);
  if (!k) return null;
  const sent = post.status === "published" || post.status === "publishing";
  return (
    <div role="note" className="flex flex-col gap-2 rounded-btn border border-line bg-side px-3 py-2.5">
      <p>
        <span className="font-medium">{t("sync.kept.postTitle", { name: k.deviceName })}</span>{" "}
        <span className="text-ink-soft">{t(sent ? "sync.kept.postSent" : "sync.kept.post", { date: keptUntil(k) })}</span>
      </p>
      {open && (
        <p dir="auto" className="max-h-40 overflow-y-auto border-s-2 border-line-strong ps-3 break-words whitespace-pre-wrap text-ink-soft">
          {k.text || t("sync.kept.noText")}
        </p>
      )}
      <div className="flex flex-wrap items-center gap-2">
        <Button size="sm" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
          {open ? t("sync.kept.hide") : t("sync.kept.see")}
        </Button>
        <KeptActions key={k.seq} version={k} canRestore={!sent} onDone={onRestored} />
      </div>
    </div>
  );
}

/** The small mark on a calendar line: another computer sends it, or changed it. */
export function SyncMark({ posts }: { posts: Post[] }) {
  const { sync } = useStore();
  const sender = senderOf(posts, sync.sendingFrom);
  const changed = posts.map((p) => keptFor(p, sync.kept)).find(Boolean);
  if (!sender && !changed) return null;
  const label = sender ? t("sync.sendingFrom", { name: sender }) : t("sync.kept.postTitle", { name: changed!.deviceName });
  return (
    <span role="img" aria-label={label} title={label} className="pointer-events-auto inline-flex shrink-0 text-muted">
      <LaptopIcon size={13} aria-hidden />
    </span>
  );
}

/** "Sending from Home iMac". Nothing when no other computer is. */
export function SendingFrom({ posts, sync, className = "" }: { posts: Post[]; sync: PostSync; className?: string }) {
  const name = senderOf(posts, sync.sendingFrom);
  if (!name) return null;
  return (
    <p role="status" className={`inline-flex items-center gap-2 text-muted ${className}`}>
      <LaptopIcon size={14} className="shrink-0" aria-hidden />
      {t("sync.sendingFrom", { name })}
    </p>
  );
}
