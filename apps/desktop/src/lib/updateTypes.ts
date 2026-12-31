// The shapes of src-tauri/src/updates.rs and dandipost_core::updates.

export interface UpdateProgress {
  received: number;
  total: number | null;
  secondsLeft: number | null;
}

export type FailureKind = "offline" | "connectionLost" | "server" | "diskFull" | "damaged" | "moveApp" | "other";

export type UpdateStatus =
  | { state: "idle" | "checking" | "upToDate" }
  | { state: "available" | "preparing" | "ready" | "waiting" | "installing"; version: string }
  | { state: "downloading"; version: string; progress: UpdateProgress }
  | { state: "failed"; version: string | null; install: boolean; reason: { kind: FailureKind; detail?: string } };

export interface UpdateView {
  /** False in every build but a release: nothing checks or installs. */
  supported: boolean;
  current: string;
  automatic: boolean;
  lastCheckedAt: string | null;
  /** `asks`: the system wants a password or a permission to install. */
  access: "free" | "asks" | "byHand";
  /** Ready, and nobody has looked since. */
  unseen: boolean;
  status: UpdateStatus;
}
