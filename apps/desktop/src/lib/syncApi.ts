// The sync commands (one workspace on several computers), in
// src-tauri/src/sync_commands.rs. Inside Tauri they go through `invoke`; in a
// plain browser to ./syncMock.ts.

import { invoke } from "@tauri-apps/api/core";
import { inTauri, DandipostError } from "./api";
import type { Coded } from "../i18n";
import { syncMock } from "./syncMock";
import { reloadWorkspaces } from "./workspaceApi";
import type { Workspace } from "./workspaceTypes";
import { others } from "./sync";
import type { KeptVersion, LostComputer, SyncStatus } from "./syncTypes";

type SyncMock = typeof syncMock;

async function call<K extends keyof SyncMock>(name: K, args: Parameters<SyncMock[K]>[0] | Record<string, never> = {}): Promise<Awaited<ReturnType<SyncMock[K]>>> {
  if (inTauri) {
    try {
      return (await invoke(name, { args })) as Awaited<ReturnType<SyncMock[K]>>;
    } catch (e) {
      if (e instanceof Error) throw e;
      if (e && typeof e === "object" && "message" in e) {
        const o = e as { code?: unknown; message?: unknown; coded?: Coded | null };
        throw new DandipostError(typeof o.code === "string" ? o.code : "unknown", String(o.message), (o.coded as DandipostError["coded"]) ?? null);
      }
      throw new DandipostError("unknown", String(e));
    }
  }
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  return (syncMock[name] as (a: any) => any)(args);
}

/** What syncing is doing (no network). */
export const syncStatus = (): Promise<SyncStatus> => call("sync_status");
/** What this computer is called, to suggest as its name. */
export const syncComputerName = (): Promise<string> => call("sync_computer_name");
/** Makes the workspace's key and sends everything to the relay. */
export const syncTurnOn = (name: string): Promise<void> => call("sync_turn_on", { name });
/** Only when no other computer has the workspace. */
export const syncTurnOff = (): Promise<void> => call("sync_turn_off");
/** Sends and fetches now instead of at the next minute. */
export const syncNow = (): Promise<SyncStatus> => call("sync_now");
/** The code that opens the workspace on another computer. */
export const syncPairingCode = (): Promise<string> => call("sync_pairing_code");
/** Takes this computer out; the app then restarts into the workspace that is left. */
export const syncRemoveThisComputer = (): Promise<void> => call("sync_remove_this_computer");
export const syncRemoveLost = (deviceId: string): Promise<LostComputer> => call("sync_remove_lost", { deviceId });
export const syncLostComputer = (): Promise<LostComputer | null> => call("sync_lost_computer");
export const syncLostComputerDone = (): Promise<void> => call("sync_lost_computer_done");
/** Tries the token first. */
export const syncSetCloudflareToken = (token: string): Promise<void> => call("sync_set_cloudflare_token", { token });
/** Every version another computer's change replaced in the last 30 days. */
export const syncKeptVersions = (): Promise<KeptVersion[]> => call("sync_kept_versions");
export const syncRestorePrevious = (seq: number): Promise<void> => call("sync_restore_previous", { seq });
export const syncDiscardPrevious = (seq: number): Promise<void> => call("sync_discard_previous", { seq });
/** Post id → the other computer that is sending it. */
export const syncSendingFrom = (): Promise<Record<string, string>> => call("sync_sending_from");
/** Fetches a picture or video that isn't on this computer yet. */
export const syncFetchMedia = (id: string): Promise<void> => call("sync_fetch_media", { id });

/** The workspace of a pairing code: a new one here, or one that takes the new keys. */
export const syncJoin = async (code: string, name: string): Promise<Workspace> => {
  const w = await call("sync_join", { code, name });
  await reloadWorkspaces();
  return w;
};

/** What syncing means for the posts on screen; empty while sync is off. The store keeps it. */
export interface PostSync {
  kept: KeptVersion[];
  sendingFrom: Record<string, string>;
  /** Other computers have the workspace too: any of them can send. */
  shared: boolean;
}

export const NO_SYNC: PostSync = { kept: [], sendingFrom: {}, shared: false };

export const postSync = (): Promise<PostSync> =>
  Promise.all([syncKeptVersions(), syncSendingFrom(), syncStatus()]).then(
    ([kept, sendingFrom, status]) => ({ kept, sendingFrom, shared: others(status).length > 0 }),
    () => NO_SYNC,
  );
