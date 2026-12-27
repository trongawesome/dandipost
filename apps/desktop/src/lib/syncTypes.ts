// What the sync commands (src-tauri/src/sync_commands.rs) take and return.

import type { Coded } from "../i18n";

export interface SyncDevice {
  id: string;
  name: string;
  lastSeen: string;
  thisComputer: boolean;
}

export interface SyncStatus {
  enabled: boolean;
  /** This computer's name, as the others see it. */
  deviceName: string;
  devices: SyncDevice[];
  lastPullAt?: string | null;
  /** Changes made here that the relay doesn't have yet. */
  waiting: number;
  /** The computer that sends what the relay can't. */
  sender?: string | null;
  problem?: string | null;
  problemCoded?: Coded | null;
}

/** What is left to do after a lost computer was removed. */
export interface LostComputer {
  computer: string;
  /** False: the removal stopped halfway and has to be done again. */
  finished: boolean;
  /** Computers that still need the new pairing code. */
  waiting: string[];
  newToken: boolean;
  /** Whether the token the lost computer has still works; null: Cloudflare didn't say. */
  oldTokenWorks?: boolean | null;
  tokenUrl: string;
}

/** A version that another computer's change replaced. Kept for 30 days. */
export interface KeptVersion {
  seq: number;
  kind: string;
  /** The record's id; for `post_content` the post's groupId. */
  id: string;
  /** When this version was made. */
  changedAt: string;
  keptAt: string;
  /** The other computer. */
  deviceName: string;
  /** Its text or name, to recognise it by. */
  text: string;
}
