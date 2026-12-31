// The What's New screen after a big update: src/whats-new/<version>/page.json with
// its clips beside it (src/whats-new/README.md). Most releases have none.

import { invoke } from "@tauri-apps/api/core";
import { inTauri } from "./api";
import type { LanguageCode } from "../i18n/languages";

/** The icons a page may use (components/WhatsNew.tsx draws them). */
export const WHATS_NEW_ICONS = ["calendar", "clock", "image", "video", "chat", "chart", "at", "globe", "copy", "terminal", "bookmark", "heart"] as const;
export type WhatsNewIcon = (typeof WHATS_NEW_ICONS)[number];

export interface WhatsNewWords {
  title: string;
  summary: string;
  features: { name: string; text: string }[];
}

export interface WhatsNewPage {
  /** In the order they play. */
  features: { icon: WhatsNewIcon; clip: string }[];
  words: Record<LanguageCode, WhatsNewWords>;
}

export interface LoadedPage {
  version: string;
  page: WhatsNewPage;
  /** Each feature's clip, as an address. */
  clips: string[];
}

const pages = import.meta.glob<WhatsNewPage>("../whats-new/*/page.json", { eager: true, import: "default" });
const clips = import.meta.glob<string>("../whats-new/*/*.mp4", { eager: true, import: "default", query: "?url" });

/** The page of the highest version, or null. */
export function newestPage(): LoadedPage | null {
  const versions = Object.keys(pages).map((path) => path.split("/")[2]);
  const version = versions.sort((a, b) => a.localeCompare(b, "en", { numeric: true })).pop();
  if (!version) return null;
  const page = pages[`../whats-new/${version}/page.json`];
  return { version, page, clips: page.features.map((f) => clips[`../whats-new/${version}/${f.clip}`]) };
}

/** What's New was chosen in the app's menu. Returns the way to stop listening. */
export function onOpenWhatsNew(cb: () => void): () => void {
  if (!inTauri) return () => {};
  const listening = import("@tauri-apps/api/event").then(({ listen }) => listen("whats-new://open", cb));
  return () => void listening.then((stop) => stop());
}

/** In a plain browser: localStorage["dandipost.mock.whatsNew"] = "1" shows the newest page. */
export const whatsNewDue = (page: string): Promise<boolean> =>
  inTauri ? invoke<boolean>("whats_new_due", { args: { page } }) : Promise.resolve(localStorage.getItem("dandipost.mock.whatsNew") === "1");

export const whatsNewSeen = (page: string): Promise<void> => (inTauri ? invoke<void>("whats_new_seen", { args: { page } }) : Promise.resolve());
