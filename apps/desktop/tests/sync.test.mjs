// What Settings > Sync, the composer and the calendar work out about a
// workspace on several computers. Run: pnpm test.

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { changedMeanwhile, threadChanged, guideCheck, keptFor, needsNewCode, others, senderOf, SETTING_NAMES, setupSteps, syncState } from "../src/lib/sync.ts";

const device = (id, name, more = {}) => ({ id, name, lastSeen: "2026-12-27T09:00:00Z", thisComputer: false, ...more });
const status = (more = {}) => ({
  enabled: true,
  deviceName: "Work",
  devices: [device("a", "Work", { thisComputer: true }), device("b", "Home")],
  lastPullAt: "2026-12-27T09:00:00Z",
  waiting: 0,
  sender: "Work",
  problem: null,
  problemCoded: null,
  ...more,
});

// ---------------------------------------------------------------- Settings

test("Sync settings lists the other computers and says how many changes wait", () => {
  const s = status({ waiting: 3 });
  assert.deepEqual(others(s).map((d) => d.name), ["Home"]);
  assert.deepEqual(syncState(s), { kind: "waiting", count: 3 });
});

test("a problem is said before anything else", () => {
  const s = status({ waiting: 3, problem: "Your relay can't be reached." });
  assert.deepEqual(syncState(s), { kind: "problem" });
});

test("synced, not synced yet, and off are told apart", () => {
  assert.deepEqual(syncState(status()), { kind: "synced", at: "2026-12-27T09:00:00Z" });
  assert.deepEqual(syncState(status({ lastPullAt: null })), { kind: "starting" });
  assert.deepEqual(syncState(status({ enabled: false })), { kind: "off" });
});

test("a computer that was removed, or has the old keys, is asked for a code", () => {
  for (const code of ["sync_removed", "sync_keys_changed"]) assert.equal(needsNewCode(status({ problemCoded: { code, params: {} } })), true, code);
  assert.equal(needsNewCode(status({ problemCoded: { code: "sync_unreadable", params: {} } })), false);
  assert.equal(needsNewCode(status()), false);
});

const relay = (more = {}) => ({ setUp: true, bucket: "dandipost-media", deployedVersion: 9, bundledVersion: 9, updateAvailable: false, ...more });

test("setting up says what is there and names the one thing to do next", () => {
  const steps = (r, bucket) => setupSteps(r, bucket).map((s) => `${s.id}:${s.done ? "done" : s.next ? "next" : "later"}`);
  assert.deepEqual(steps(relay({ setUp: false, bucket: null, deployedVersion: null }), null), ["relay:next", "bucket:later", "update:later"]);
  assert.deepEqual(steps(relay({ bucket: null }), null), ["relay:done", "bucket:next", "update:later"]);
  // The bucket came after the relay: the relay has to be told.
  assert.deepEqual(steps(relay({ bucket: null }), "dandipost-media"), ["relay:done", "bucket:done", "update:next"]);
  assert.deepEqual(steps(relay({ deployedVersion: 8, updateAvailable: true }), "dandipost-media"), ["relay:done", "bucket:done", "update:next"]);
  assert.deepEqual(steps(relay(), "dandipost-media"), ["relay:done", "bucket:done", "update:done"]);
});

test("a relay from a newer Dandipost needs no update", () => {
  assert.equal(setupSteps(relay({ deployedVersion: 10 }), "dandipost-media").every((s) => s.done), true);
});

// ---------------------------------------------------------------- the guide for a lost computer

const lost = (more = {}) => ({ computer: "Laptop", finished: true, waiting: [], newToken: false, oldTokenWorks: true, tokenUrl: "https://dash.cloudflare.com/", ...more });

test("the lost computer's guide ticks off what Dandipost can see", () => {
  assert.equal(guideCheck("new_token", lost()), "todo");
  assert.equal(guideCheck("new_token", lost({ newToken: true })), "done");
  // Before there is a new token, the old one has to work.
  assert.equal(guideCheck("old_token", lost()), "later");
  assert.equal(guideCheck("old_token", lost({ newToken: true })), "todo");
  assert.equal(guideCheck("old_token", lost({ newToken: true, oldTokenWorks: false })), "done");
  assert.equal(guideCheck("old_token", lost({ newToken: true, oldTokenWorks: null })), "unknown");
  assert.equal(guideCheck("computers_back", lost({ waiting: ["Home"] })), "todo");
  assert.equal(guideCheck("computers_back", lost()), "done");
});

test("every check in the guide is one Dandipost knows", () => {
  const guide = JSON.parse(readFileSync(new URL("../../../docs/guides/steps.json", import.meta.url), "utf8"))["sync-lost-computer"];
  const checks = guide.steps.map((s) => s.check).filter(Boolean);
  assert.deepEqual(checks, ["new_token", "old_token", "computers_back"]);
});

// ---------------------------------------------------------------- posts

const post = (more = {}) => ({ id: "p1", groupId: "g1", channelId: "c1", content: "<p>Mugs</p>", media: [], publishAt: "2026-12-28T09:00:00Z", status: "scheduled", settings: {}, ...more });
const kept = (more = {}) => ({ seq: 1, kind: "post_content", id: "g1", changedAt: "2026-12-27T08:00:00Z", keptAt: "2026-12-27T08:05:00Z", deviceName: "Home", text: "Mugs, first try", ...more });

test("a post changed on another computer shows the last version that was kept", () => {
  const all = [kept({ seq: 1 }), kept({ seq: 4, text: "Mugs, second try" }), kept({ seq: 5, id: "g2" }), kept({ seq: 6, kind: "template" })];
  assert.equal(keptFor(post(), all).seq, 4);
  assert.equal(keptFor(post({ groupId: "g3" }), all), null);
});

test("a post another computer sends names that computer", () => {
  assert.equal(senderOf([post(), post({ id: "p2" })], { p2: "Home" }), "Home");
  assert.equal(senderOf([post()], { p9: "Home" }), null);
});

test("a post that changed while it was open is noticed, its progress isn't", () => {
  const opened = post();
  assert.equal(changedMeanwhile(opened, post({ status: "publishing", updatedAt: "later" })), false);
  assert.equal(changedMeanwhile(opened, post({ content: "<p>Bowls</p>" })), true);
  assert.equal(changedMeanwhile(opened, post({ publishAt: "2026-12-29T09:00:00Z" })), true);
  assert.equal(changedMeanwhile(opened, post({ media: [{ id: "m1", path: "x", mime: "image/png" }] })), true);
  // A thread: a reply written, taken away, or slower.
  assert.equal(threadChanged([opened], [post()]), false);
  assert.equal(threadChanged([opened], [post(), post({ id: "p2" })]), true);
  assert.equal(threadChanged([opened, post({ id: "p2" })], [post(), post({ id: "p2", content: "<p>Also</p>" })]), true);
  assert.equal(threadChanged([opened, post({ id: "p2", delayMinutes: 5 })], [post(), post({ id: "p2", delayMinutes: 10 })]), true);
  // Deleted elsewhere, or not read yet: nothing to load.
  assert.equal(threadChanged([opened], []), false);
  assert.equal(threadChanged([], [post()]), false);
  // The same moment, written another way.
  assert.equal(changedMeanwhile(opened, post({ publishAt: "2026-12-28T09:00:00+00:00" })), false);
});

test("every synced setting has a name a person knows", () => {
  const rust = readFileSync(new URL("../../../crates/dandipost-core/src/sync/records.rs", import.meta.url), "utf8");
  const list = rust.split("SYNCED_SETTINGS: &[&str] = &[")[1].split("];")[0];
  const count = list.split(",").filter((l) => l.trim()).length;
  assert.equal(Object.keys(SETTING_NAMES).length, count);
  const en = JSON.parse(readFileSync(new URL("../src/i18n/locales/en.json", import.meta.url), "utf8"));
  for (const key of Object.values(SETTING_NAMES)) assert.ok(en[key], key);
});
