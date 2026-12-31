// Updates of Dandipost itself: the commands in src-tauri/src/update_commands.rs,
// one shared view for everything that shows an update, and the alert's
// open state. In a plain browser they go to ./updateMock.ts.

import { useSyncExternalStore } from "react";
import { invoke } from "@tauri-apps/api/core";
import { inTauri } from "./api";
import { onMockUpdate, updateMock } from "./updateMock";
import type { UpdateView } from "./updateTypes";

const CHANGED_EVENT = "updates://changed";
const OPEN_EVENT = "updates://open";

let view: UpdateView | null = null;
let alertOpen = false;
let started = false;
const listeners = new Set<() => void>();

const tell = () => listeners.forEach((l) => l());

function show(v: UpdateView) {
  view = v;
  if (v.status.state === "idle") alertOpen = false;
  tell();
  // On show in the open alert is seen.
  if (alertOpen && v.unseen) void call("update_seen");
}

type Name = keyof typeof updateMock;

async function call(name: Name, args: Record<string, unknown> = {}): Promise<void> {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  show(inTauri ? await invoke<UpdateView>(name, { args }) : await (updateMock[name] as (a: any) => Promise<UpdateView>)(args));
}

function start() {
  if (started) return;
  started = true;
  if (inTauri) {
    void import("@tauri-apps/api/event").then(({ listen }) => {
      void listen<UpdateView>(CHANGED_EVENT, (e) => show(e.payload));
      void listen(OPEN_EVENT, openUpdateAlert);
    });
  } else onMockUpdate(show);
  call("update_status").catch(() => {});
}

const subscribe = (l: () => void) => {
  listeners.add(l);
  start();
  return () => {
    listeners.delete(l);
  };
};

/** Where the update is; null until the app has answered. */
export const useUpdate = (): UpdateView | null => useSyncExternalStore(subscribe, () => view);
export const useUpdateAlertOpen = (): boolean => useSyncExternalStore(subscribe, () => alertOpen);

export function openUpdateAlert() {
  alertOpen = true;
  tell();
  if (view?.unseen) void call("update_seen");
}

/** Closes the alert and nothing else: a download goes on, a ready update still installs. */
export function closeUpdateAlert() {
  alertOpen = false;
  tell();
}

export const checkForUpdate = () => call("update_check");
export const setUpdateAutomatic = (on: boolean) => call("set_update_automatic", { on });

// ---------------------------------------------------------------- restarting

/** Restarts into a ready update, once no post is being sent. */
export const restartToUpdate = () => call("update_restart");

let host: (() => void) | null = null;

/** Called by <UpdateHost>, which asks first when a post is open. */
export function setRestartHost(fn: (() => void) | null) {
  host = fn;
}

export function requestRestart() {
  if (host) host();
  else void restartToUpdate();
}
