// What the app works out about a workspace on several computers, from what
// the core says. No texts here: the screens have those.

import type { Post, RelayStatus } from "./types";
import type { GuideCheck } from "./guides";
import type { KeptVersion, LostComputer, SyncDevice, SyncStatus } from "./syncTypes";

export const others = (s: SyncStatus): SyncDevice[] => s.devices.filter((d) => !d.thisComputer);

export type SyncState = { kind: "off" | "problem" | "starting" } | { kind: "waiting"; count: number } | { kind: "synced"; at: string };

/** The one thing to say about syncing now. */
export function syncState(s: SyncStatus): SyncState {
  if (!s.enabled) return { kind: "off" };
  if (s.problem) return { kind: "problem" };
  if (s.waiting > 0) return { kind: "waiting", count: s.waiting };
  return s.lastPullAt ? { kind: "synced", at: s.lastPullAt } : { kind: "starting" };
}

/** This computer goes on only with a new pairing code. */
export const needsNewCode = (s: SyncStatus): boolean => ["sync_removed", "sync_keys_changed"].includes(s.problemCoded?.code ?? "");

export interface SetupStep {
  id: "relay" | "bucket" | "update";
  done: boolean;
  /** The first one that isn't done. */
  next: boolean;
}

/** What has to be there before sync can be turned on. `bucket`: the R2 bucket in Media hosting. */
export function setupSteps(relay: Pick<RelayStatus, "setUp" | "bucket" | "deployedVersion" | "bundledVersion">, bucket: string | null): SetupStep[] {
  const relayDone = relay.setUp;
  const bucketDone = relayDone && !!bucket;
  const done = {
    relay: relayDone,
    bucket: bucketDone,
    update: bucketDone && !!relay.bucket && (relay.deployedVersion ?? 0) >= relay.bundledVersion,
  };
  const ids = ["relay", "bucket", "update"] as const;
  const next = ids.find((id) => !done[id]);
  return ids.map((id) => ({ id, done: done[id], next: id === next }));
}

export type LostCheck = Extract<GuideCheck, "new_token" | "old_token" | "computers_back">;

/** What Dandipost sees about a step of the guide for a lost computer. */
export function guideCheck(check: LostCheck, lost: LostComputer): "done" | "todo" | "later" | "unknown" {
  switch (check) {
    case "new_token":
      return lost.newToken ? "done" : "todo";
    case "old_token":
      if (!lost.newToken) return "later";
      return lost.oldTokenWorks == null ? "unknown" : lost.oldTokenWorks ? "todo" : "done";
    case "computers_back":
      return lost.waiting.length ? "todo" : "done";
  }
}

/** The version of this post that was replaced last, if one is kept. */
export function keptFor(post: Pick<Post, "groupId">, kept: KeptVersion[]): KeptVersion | null {
  const of = kept.filter((k) => k.kind === "post_content" && k.id === post.groupId);
  return of.length ? of.reduce((a, b) => (b.seq > a.seq ? b : a)) : null;
}

/** The computer that is sending one of these posts, when it is another one. */
export function senderOf(posts: Pick<Post, "id">[], sendingFrom: Record<string, string>): string | null {
  return posts.map((p) => sendingFrom[p.id]).find(Boolean) ?? null;
}

/** Whether what a person can edit about a post is no longer what the editor loaded. */
export function changedMeanwhile(opened: Post, now: Post): boolean {
  const time = (p: Post) => (p.publishAt ? Date.parse(p.publishAt) : null);
  const media = (p: Post) => p.media.map((m) => m.id).join();
  return opened.content !== now.content || time(opened) !== time(now) || media(opened) !== media(now) || JSON.stringify(opened.settings ?? {}) !== JSON.stringify(now.settings ?? {});
}

/** [`changedMeanwhile`] for a post and its replies. An empty list isn't read yet, or gone. */
export function threadChanged(opened: Post[], now: Post[]): boolean {
  if (!opened.length || !now.length) return false;
  return opened.length !== now.length || opened.some((p, i) => p.id !== now[i].id || (p.delayMinutes ?? 0) !== (now[i].delayMinutes ?? 0) || changedMeanwhile(p, now[i]));
}

/** A synced setting (records.rs, SYNCED_SETTINGS) and what it is called here. */
export const SETTING_NAMES: Record<string, string> = {
  "late_window_minutes": "sync.setting.late",
  "oauth_sign_in_page_url": "sync.setting.signInPage",
  "time_zone": "sync.setting.timeZone",
  "notification_settings": "sync.setting.notifications",
  "email_settings": "sync.setting.email",
  "link_shortener": "sync.setting.links",
  "relay.auto": "sync.setting.relayAuto",
  "comment_replies_at_relay": "sync.setting.repliesAtRelay",
};
