// What an update says and offers in each state, as catalogue keys: the alert,
// the rail and Settings all read it here.

import type { UpdateProgress, UpdateView } from "./updateTypes";

export interface Words {
  key: string;
  params?: Record<string, string | number>;
}

export type UpdateAction = "hide" | "later" | "ok" | "restart" | "download" | "tryAgain";

export interface UpdateContent {
  title: Words;
  /** Null while a download has nothing to say yet; `progress` says its own. */
  detail: Words | null;
  progress?: UpdateProgress;
  /** 0 to 1; "moving" with no way to tell how far; null for no bar. */
  bar: number | "moving" | null;
  secondary?: UpdateAction;
  /** Return's button. */
  primary?: UpdateAction;
}

/** "2.0.0" reads as 2.0; 1.3.1 stays. */
export const shortVersion = (v: string) => v.replace(/^(\d+\.\d+)\.0$/, "$1");

/** Null when there is nothing to say, which closes the alert. */
export function updateContent({ status: s, current, access }: Pick<UpdateView, "status" | "current" | "access">): UpdateContent | null {
  switch (s.state) {
    case "idle":
      return null;
    case "checking":
      return { title: { key: "updates.checking" }, detail: { key: "updates.checkingDetail", params: { version: current } }, bar: "moving" };
    case "upToDate":
      return { title: { key: "updates.upToDate" }, detail: { key: "updates.upToDateDetail", params: { version: current } }, bar: null, primary: "ok" };
    case "available":
      return { title: { key: "updates.available", params: { version: shortVersion(s.version) } }, detail: { key: "updates.availableDetail" }, bar: null, secondary: "later", primary: "download" };
    case "downloading":
      return { title: { key: "updates.downloading", params: { version: shortVersion(s.version) } }, detail: null, progress: s.progress, bar: fraction(s.progress) ?? "moving", primary: "hide" };
    case "preparing":
      return { title: { key: "updates.preparing", params: { version: shortVersion(s.version) } }, detail: { key: "updates.preparingDetail" }, bar: "moving", primary: "hide" };
    case "ready":
      return {
        title: { key: "updates.ready", params: { version: shortVersion(s.version) } },
        detail: { key: access === "asks" ? "updates.readyAsksDetail" : "updates.readyDetail" },
        bar: null,
        secondary: "later",
        primary: "restart",
      };
    case "waiting":
      return { title: { key: "updates.ready", params: { version: shortVersion(s.version) } }, detail: { key: "updates.waitingDetail" }, bar: null, primary: "hide" };
    case "installing":
      return { title: { key: "updates.installing", params: { version: shortVersion(s.version) } }, detail: { key: "updates.installingDetail" }, bar: "moving" };
    case "failed":
      return {
        title: s.version ? { key: s.install ? "updates.installFailed" : "updates.downloadFailed", params: { version: shortVersion(s.version) } } : { key: "updates.checkFailed" },
        detail: { key: `updates.reason.${s.reason.kind}` },
        bar: null,
        secondary: "ok",
        primary: "tryAgain",
      };
  }
}

/** 0 to 1, or null when the size isn't known. */
export function fraction(p: UpdateProgress): number | null {
  return p.total ? Math.min(1, p.received / p.total) : null;
}

/** Megabytes to show, as numbers: one decimal below 10 MB. Null before anything worth a figure has arrived. */
export function amount(p: UpdateProgress): { received: number; total: number | null; decimals: 0 | 1 } | null {
  const size = p.total ?? p.received;
  if (p.received <= 0 || size < 50_000) return null;
  const decimals = size < 9_950_000 ? 1 : 0;
  const unit = decimals ? 100_000 : 1_000_000;
  const show = (units: number) => (decimals ? units / 10 : units);
  // What has arrived is rounded down and the size to the nearest, so a finished download takes the size's figure for both.
  const total = p.total ? show(Math.round(p.total / unit)) : null;
  const received = total !== null && p.received >= p.total! ? total : show(Math.floor(p.received / unit));
  return { received, total, decimals };
}

/** The time left, in steps that don't change every second. Null when unknown, or an hour or more. */
export function timeLeft(p: UpdateProgress): Words | null {
  const s = p.secondsLeft;
  if (s === null || s >= 3570) return null;
  if (s < 8) return { key: "updates.fewSecondsLeft" };
  if (s < 55) return { key: "updates.secondsLeft", params: { count: Math.round(s / 5) * 5 } };
  return { key: "updates.minutesLeft", params: { count: Math.max(1, Math.round(s / 60)) } };
}

/** The same in the few words of the Settings row. Null for a download, which shows its megabytes. */
export function settingsWords({ status: s }: Pick<UpdateView, "status">): Words | null {
  switch (s.state) {
    case "idle":
    case "downloading":
      return null;
    case "checking":
    case "upToDate":
    case "preparing":
      return { key: `updates.status.${s.state}` };
    case "waiting":
      return { key: "updates.waitingDetail" };
    case "available":
    case "ready":
    case "installing":
      return { key: `updates.status.${s.state}`, params: { version: shortVersion(s.version) } };
    case "failed":
      return s.version ? { key: s.install ? "updates.status.installFailed" : "updates.status.downloadFailed", params: { version: shortVersion(s.version) } } : { key: "updates.checkFailed" };
  }
}
