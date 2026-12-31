// What an update says and offers in each state (src/lib/updateWords.ts).

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { amount, fraction, timeLeft, updateContent } from "../src/lib/updateWords.ts";

const en = JSON.parse(readFileSync(new URL("../src/i18n/locales/en.json", import.meta.url), "utf8"));
const p = (received, total = null, secondsLeft = null) => ({ received, total, secondsLeft });
const content = (status, access = "free") => updateContent({ status, current: "0.1.0", access });
const KINDS = ["offline", "connectionLost", "server", "diskFull", "damaged", "moveApp", "other"];

test("every state's words are in the catalogue, with their placeholders", () => {
  const states = [
    { state: "checking" },
    { state: "upToDate" },
    ...["available", "preparing", "ready", "waiting", "installing"].map((state) => ({ state, version: "0.2.0" })),
    { state: "downloading", version: "0.2.0", progress: p(1, 2) },
    ...KINDS.map((kind) => ({ state: "failed", version: null, install: false, reason: { kind } })),
    { state: "failed", version: "0.2.0", install: false, reason: { kind: "damaged" } },
    { state: "failed", version: "0.2.0", install: true, reason: { kind: "diskFull" } },
  ];
  for (const s of states)
    for (const access of ["free", "asks"]) {
      const c = content(s, access);
      for (const w of [c.title, c.detail].filter(Boolean)) {
        assert.equal(typeof en[w.key], "string", w.key);
        const wanted = [...en[w.key].matchAll(/\{(\w+)\}/g)].map((m) => m[1]);
        assert.deepEqual(wanted, Object.keys(w.params ?? {}), w.key);
      }
      for (const a of [c.primary, c.secondary].filter(Boolean)) assert.ok(en[`updates.action.${a}`], a);
    }
});

test("nothing to say closes the alert", () => {
  assert.equal(content({ state: "idle" }), null);
});

test("only a ready update offers a restart", () => {
  assert.equal(content({ state: "ready", version: "0.2.0" }).primary, "restart");
  for (const state of ["waiting", "preparing", "installing", "available"]) assert.notEqual(content({ state, version: "0.2.0" }).primary, "restart", state);
});

test("a download's bar follows its bytes, and moves when the size isn't known", () => {
  assert.equal(content({ state: "downloading", version: "1", progress: p(5, 10) }).bar, 0.5);
  assert.equal(content({ state: "downloading", version: "1", progress: p(5) }).bar, "moving");
  assert.equal(fraction(p(20, 10)), 1);
});

test("megabytes: rounded down on the way, equal at the end", () => {
  assert.deepEqual(amount(p(34_999_999, 86_400_000)), { received: 34, total: 86, decimals: 0 });
  assert.deepEqual(amount(p(86_600_000, 86_600_000)), { received: 87, total: 87, decimals: 0 });
  assert.deepEqual(amount(p(800_000, 9_000_000)), { received: 0.8, total: 9, decimals: 1 });
  assert.deepEqual(amount(p(12_000_000)), { received: 12, total: null, decimals: 0 });
  assert.equal(amount(p(0, 86_000_000)), null);
});

test("time left goes in steps", () => {
  assert.equal(timeLeft(p(1, 2)), null);
  assert.equal(timeLeft(p(1, 2, 3)).key, "updates.fewSecondsLeft");
  assert.deepEqual(timeLeft(p(1, 2, 12)).params, { count: 10 });
  assert.deepEqual(timeLeft(p(1, 2, 58)).params, { count: 1 });
  assert.deepEqual(timeLeft(p(1, 2, 150)).params, { count: 3 });
  assert.equal(timeLeft(p(1, 2, 3599)), null);
});
