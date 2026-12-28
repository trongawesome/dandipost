// Browser-preview versions of the sync commands (sync_commands.rs).
// `?sync=on` starts with two computers, `?sync=offline` with changes that
// wait, `?sync=removed` on a computer that was taken out, `?sync=lost` in the
// middle of the guide for a lost computer. A pairing code works when it
// starts with "dandipost-sync-1:".

import { DandipostError } from "./errors";
import { samplePosts } from "./mock";
import type { KeptVersion, LostComputer, SyncDevice, SyncStatus } from "./syncTypes";
import { workspaceMock } from "./workspaceMock";
import type { Workspace } from "./workspaceTypes";

const scene = typeof window !== "undefined" ? new URLSearchParams(window.location.search).get("sync") : null;
const delay = (ms = 200) => new Promise((r) => setTimeout(r, ms));
const ago = (minutes: number) => new Date(Date.now() - minutes * 60_000).toISOString();
const invalid = (message: string, code: string) => new DandipostError("invalid", message, { code, params: {} });

let on = !!scene;
let name = "Work MacBook";
let problem: { text: string; code: string } | null =
  scene === "removed"
    ? { text: "This computer was removed from sync.", code: "sync_removed" }
    : scene === "offline"
      ? { text: "Your relay could not be reached.", code: "relay_unreachable" }
      : null;
let otherComputers: SyncDevice[] = on
  ? [
      { id: "home", name: "Home iMac", lastSeen: ago(125), thisComputer: false },
      { id: "travel", name: "Travel laptop", lastSeen: ago(9 * 24 * 60), thisComputer: false },
    ]
  : [];
let lost: LostComputer | null = null;
let sampled = false;
let kept: KeptVersion[] = on
  ? [
      { seq: 2, kind: "template", id: "t1", changedAt: ago(300), keptAt: ago(200), deviceName: "Home iMac", text: "Friday market" },
      { seq: 1, kind: "signature", id: "s1", changedAt: ago(600), keptAt: ago(400), deviceName: "Travel laptop", text: "Kiln & Co, open Tue to Sat" },
    ]
  : [];

const start = (computer: string): LostComputer => ({
  computer,
  finished: true,
  waiting: otherComputers.map((d) => d.name),
  newToken: false,
  oldTokenWorks: true,
  tokenUrl: "https://dash.cloudflare.com/profile/api-tokens",
});
if (scene === "lost") {
  otherComputers = otherComputers.filter((d) => d.id !== "travel");
  lost = start("Travel laptop");
}

const code = () => `dandipost-sync-1:${"q7Zk2mVx9TfBd4WnLsYhRgCj".repeat(24)}`;

const status = (): SyncStatus => ({
  enabled: on,
  deviceName: on ? name : "",
  devices: on ? [{ id: "work", name, lastSeen: ago(0), thisComputer: true }, ...otherComputers] : [],
  lastPullAt: on ? ago(scene === "offline" ? 42 : 0.2) : null,
  waiting: scene === "offline" ? 3 : 0,
  sender: on ? name : null,
  problem: problem?.text ?? null,
  problemCoded: problem ? { code: problem.code, params: {} } : null,
});

export const syncMock = {
  async sync_status(): Promise<SyncStatus> {
    await delay(60);
    return status();
  },
  async sync_computer_name(): Promise<string> {
    return "Work MacBook";
  },
  async sync_turn_on(args: { name: string }): Promise<void> {
    await delay(900);
    on = true;
    name = args.name.trim() || "Work MacBook";
  },
  async sync_turn_off(): Promise<void> {
    await delay(600);
    if (otherComputers.length) throw invalid(`Other computers still sync this workspace. Remove them first: ${otherComputers.map((d) => d.name).join(", ")}`, "sync_others_first");
    on = false;
  },
  async sync_now(): Promise<SyncStatus> {
    await delay(500);
    return status();
  },
  async sync_pairing_code(): Promise<string> {
    await delay(150);
    return code();
  },
  async sync_join(args: { code: string; name: string }): Promise<Workspace> {
    await delay(900);
    if (!args.code.trim().startsWith("dandipost-sync-1:")) throw invalid("This isn't a pairing code. It starts with dandipost-sync-1:", "pairing_code_other");
    if (problem && on) {
      problem = null;
      return (await workspaceMock.workspaces()).find((w) => w.current)!;
    }
    return workspaceMock.create_workspace({ workspace: { name: "Kiln & Co", color: null, emoji: null } });
  },
  async sync_remove_this_computer(): Promise<void> {
    await delay(700);
    on = false;
    window.location.reload();
  },
  async sync_remove_lost(args: { deviceId: string }): Promise<LostComputer> {
    await delay(900);
    const d = otherComputers.find((x) => x.id === args.deviceId);
    otherComputers = otherComputers.filter((x) => x.id !== args.deviceId);
    lost = start(d?.name ?? "?");
    return lost;
  },
  async sync_lost_computer(): Promise<LostComputer | null> {
    return lost;
  },
  async sync_lost_computer_done(): Promise<void> {
    lost = null;
  },
  async sync_set_cloudflare_token(args: { token: string }): Promise<void> {
    await delay(600);
    if (args.token.includes("wrong")) throw invalid("Cloudflare says this token is not valid. Copy it again.", "cloudflare_token_invalid");
    if (lost) lost = { ...lost, newToken: true };
  },
  async sync_kept_versions(): Promise<KeptVersion[]> {
    if (on && !sampled) {
      sampled = true;
      const p = samplePosts().find((x) => x.status === "scheduled");
      if (p) kept = [{ seq: 3, kind: "post_content", id: p.groupId, changedAt: ago(50), keptAt: ago(35), deviceName: "Home iMac", text: "Doors open at nine this Friday. Come by for the new glazes." }, ...kept];
    }
    return kept;
  },
  async sync_restore_previous(args: { seq: number }): Promise<void> {
    await delay(200);
    kept = kept.filter((k) => k.seq !== args.seq);
  },
  async sync_discard_previous(args: { seq: number }): Promise<void> {
    await delay(200);
    kept = kept.filter((k) => k.seq !== args.seq);
  },
  async sync_sending_from(): Promise<Record<string, string>> {
    const p = on ? samplePosts().filter((x) => x.status === "scheduled")[1] : undefined;
    return p ? { [p.id]: "Home iMac" } : {};
  },
  async sync_fetch_media(_args: { id: string }): Promise<void> {},
};
