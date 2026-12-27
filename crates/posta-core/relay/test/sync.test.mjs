// Sync at the relay (docs/CONTRACT.md, "Sync"): the change store and the
// computers. The relay never sees what a record says; the blobs here are
// plain words so the tests can be read.
import assert from "node:assert/strict";
import test, { beforeEach } from "node:test";

import { PostaRelay, VERSION, hooks } from "../worker.js";
import { FakeStorage, randomKey, replyOk, signedHeaders } from "./fakes.mjs";

const T0 = Date.parse("2026-03-01T12:00:00Z");
const DAY = 24 * 3600_000;
const S = "0123456789ab";
let now = T0;
let nonceN = 0;

beforeEach(() => {
  now = T0;
  hooks.now = () => now;
  hooks.sleep = async () => {};
});

function setup() {
  const storage = new FakeStorage();
  const env = { POSTA_RELAY_AUTH_KEY: randomKey(), POSTA_RELAY_DATA_KEY: randomKey() };
  const relay = new PostaRelay({ storage }, env);
  const call = async (path, payload, opts = {}) => {
    const body = JSON.stringify(payload ?? {});
    const nonce = `nonce-${String(++nonceN).padStart(12, "0")}`;
    const headers = await signedHeaders(opts.key ?? env.POSTA_RELAY_AUTH_KEY, "POST", path, body, Math.floor(now / 1000), nonce);
    const resp = await relay.fetch(new Request(`https://relay.test${path}`, { method: "POST", headers, body }));
    const text = await resp.text();
    if (resp.status === 200) assert.ok(await replyOk(env.POSTA_RELAY_AUTH_KEY, nonce, text, resp.headers.get("x-posta-reply")));
    return opts.raw ? resp : JSON.parse(text);
  };
  /** A computer: its calls, for sync id `sid`. */
  const computer = async (deviceId, sid = S) => {
    const c = {
      deviceId,
      call,
      register: (name = `name of ${deviceId}`) => call("/v1/devices/register", { syncId: sid, deviceId, name }),
      push: (records) => call("/v1/sync/push", { syncId: sid, deviceId, records }),
      pull: (after = 0, more = {}) => call("/v1/sync/pull", { syncId: sid, deviceId, after, ...more }),
      claim: (posts, token) => call("/v1/claims/take", { syncId: sid, deviceId, token, posts }),
      auto: (key, more = {}) => call("/v1/claims/auto", { syncId: sid, deviceId, key, ...more }),
      results: () => call("/v1/results", { syncId: sid, deviceId }),
      ack: (more) => call("/v1/ack", { syncId: sid, deviceId, ...more }),
      clear: (more = {}) => call("/v1/sync/clear", { syncId: sid, deviceId, ...more }),
      forget: (other) => call("/v1/devices/forget", { syncId: sid, deviceId: other }),
      hold: (plan, posts, lease) => call("/v1/hold", { plan, syncId: sid, deviceId, posts, ...(lease ? { lease } : {}) }),
      lease: (more = {}) => call("/v1/lease/take", { syncId: sid, deviceId, channelId: "ch1", ...more }),
      done: (n, ok) => call("/v1/lease/done", { syncId: sid, deviceId, channelId: "ch1", n, ok }),
    };
    await c.register();
    return c;
  };
  return { storage, env, relay, call, computer };
}

/** A stamp as the core writes it. */
const stamp = (ms, device = "a", n = 0) => `${String(ms).padStart(13, "0")}-${String(n).padStart(6, "0")}-${device}`;
const rec = (id, ms = T0, more = {}) => ({ kind: "tag", id, stamp: stamp(ms), deleted: false, blob: `blob ${id} ${ms}`, ...more });
const ids = (r) => r.records.map((x) => x.id);

// ---------------------------------------------------------------- the store

test("push then pull returns the records in seq order", async () => {
  const { computer } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  const p = await a.push([rec("z"), rec("y"), rec("x")]);
  assert.deepEqual(p.accepted.map((x) => [x.kind, x.id, x.seq]), [["tag", "z", 1], ["tag", "y", 2], ["tag", "x", 3]]);
  assert.deepEqual(p.stale, []);
  const got = await b.pull();
  assert.deepEqual(got.records[0], { kind: "tag", id: "z", stamp: stamp(T0), deleted: false, blob: `blob z ${T0}`, from: "a", seq: 1 });
  assert.deepEqual([ids(got), got.next, got.more, got.resync], [["z", "y", "x"], 3, false, false]);
  // Nothing new: the position stays.
  const again = await b.pull(got.next);
  assert.deepEqual([again.records, again.next], [[], 3]);
});

test("a changed record comes once, at its new place", async () => {
  const { computer } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  await a.push([rec("x"), rec("y")]);
  await a.push([rec("x", T0 + 1)]);
  const all = await b.pull();
  assert.deepEqual(all.records.map((r) => [r.id, r.blob, r.seq]), [["y", `blob y ${T0}`, 2], ["x", `blob x ${T0 + 1}`, 3]]);
  assert.deepEqual(ids(await b.pull(2)), ["x"]);
});

test("the same kind of id in two kinds is two records", async () => {
  const { computer } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  await a.push([rec("x"), rec("x", T0, { kind: "set" })]);
  assert.equal((await b.pull()).records.length, 2);
});

test("an older stamp is refused as stale", async () => {
  const { computer } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  await a.push([rec("x", T0 + 5)]);
  const p = await b.push([rec("x", T0), rec("new", T0)]);
  assert.deepEqual(p.stale, [{ kind: "tag", id: "x", stamp: stamp(T0 + 5) }]);
  assert.deepEqual(p.accepted.map((x) => x.id), ["new"]);
  assert.equal((await b.pull()).records[0].blob, `blob x ${T0 + 5}`);
});

test("a push whose answer was lost is accepted again and changes nothing", async () => {
  const { computer, storage } = setup();
  const a = await computer("a");
  const kept = () => [...storage.map].filter(([k]) => !k.startsWith("nonce:"));
  const first = await a.push([rec("x")]);
  const before = kept();
  assert.deepEqual(await a.push([rec("x")]), first);
  assert.deepEqual(kept(), before);
});

test("a computer isn't sent its own changes, except for a full download", async () => {
  const { computer } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  await a.push([rec("mine")]);
  await b.push([rec("theirs")]);
  const got = await a.pull();
  assert.deepEqual([ids(got), got.next], [["theirs"], 2]);
  assert.deepEqual(ids(await a.pull(0, { full: true })), ["mine", "theirs"]);
  // Only its own: the position still moves past them.
  await a.push([rec("more")]);
  assert.equal((await a.pull(2)).next, 3);
});

test("pull pages at 200", async () => {
  const { computer } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  const all = Array.from({ length: 450 }, (_, i) => `r${String(i).padStart(3, "0")}`);
  for (let i = 0; i < 450; i += 200) await a.push(all.slice(i, i + 200).map((x) => rec(x)));
  const seen = [];
  let after = 0;
  const sizes = [];
  for (let more = true; more; ) {
    const got = await b.pull(after);
    sizes.push(got.records.length);
    seen.push(...ids(got));
    ({ next: after, more } = got);
  }
  assert.deepEqual(sizes, [200, 200, 50]);
  assert.deepEqual(seen, all);
});

test("a page of large records stops near 1 MB, with at least one record", async () => {
  const { computer } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  for (let i = 0; i < 4; i++) await a.push([rec(`big${i}`, T0, { blob: "x".repeat(700_000) })]);
  const first = await b.pull();
  assert.ok(first.records.length >= 1 && first.records.length <= 2, `${first.records.length} records`);
  assert.equal(first.more, true);
  const seen = ids(first);
  for (let got = first; got.more; ) {
    got = await b.pull(got.next);
    seen.push(...ids(got));
  }
  assert.deepEqual(seen, ["big0", "big1", "big2", "big3"]);
});

test("two pushes at once lose nothing", async () => {
  const { computer } = setup();
  const [a, b, c] = [await computer("a"), await computer("b"), await computer("c")];
  const many = (who, n) => Array.from({ length: n }, (_, i) => rec(`${who}${i}`));
  await Promise.all([a.push([...many("a", 90), rec("same", T0 + 1)]), b.push([...many("b", 90), rec("same", T0 + 2)]), a.push(many("d", 30))]);
  const first = await c.pull();
  const all = [...first.records, ...(await c.pull(first.next)).records];
  assert.equal(all.length, 211);
  assert.equal(new Set(all.map((r) => r.seq)).size, 211);
  assert.equal(new Set(all.map((r) => r.id)).size, 211);
  assert.equal(all.find((r) => r.id === "same").blob, `blob same ${T0 + 2}`);
});

test("two sync ids never see each other's records", async () => {
  const { computer } = setup();
  const [a, b] = [await computer("a"), await computer("b", "ffffffffffff")];
  await a.push([rec("x")]);
  await b.push([rec("y")]);
  assert.deepEqual(ids(await a.pull(0, { full: true })), ["x"]);
  assert.deepEqual(ids(await b.pull(0, { full: true })), ["y"]);
});

test("what isn't a record, or is too much, is refused whole", async () => {
  const { computer, call, storage } = setup();
  const a = await computer("a");
  const bad = [
    [rec("ok"), rec("x", T0, { stamp: "yesterday" })],
    [rec("ok"), rec("", T0)],
    [rec("ok"), rec("x", T0, { kind: "Not a kind" })],
    [rec("ok"), rec("x", T0, { blob: null })],
    [rec("ok"), { ...rec("x"), id: "x".repeat(300) }],
    Array.from({ length: 201 }, (_, i) => rec(`r${i}`)),
    [rec("x", T0, { blob: "x".repeat(1_100_000) })],
    "no list",
  ];
  for (const records of bad) assert.ok((await a.push(records)).refused, JSON.stringify(records).slice(0, 80));
  for (const syncId of ["", "../plan", "0123456789AB", 7]) {
    assert.ok((await call("/v1/devices/register", { syncId, deviceId: "a", name: "n" })).refused, String(syncId));
  }
  assert.equal([...storage.map.keys()].filter((k) => k.includes(":log:")).length, 0);
});

// ---------------------------------------------------------------- deletions

test("a tombstone older than 90 days asks for a resync", async () => {
  const { computer, call } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  await a.push([rec("x"), rec("y")]);
  await a.push([rec("x", T0 + 1, { deleted: true, blob: "" })]);
  await a.push([rec("z")]);
  now = T0 + 89 * DAY;
  await call("/v1/run");
  assert.deepEqual((await b.pull(2)).records.map((r) => [r.id, r.deleted]), [["x", true], ["z", false]]);
  now = T0 + 91 * DAY;
  await call("/v1/run");
  // Last here before the deletion: it can't be told any more.
  const got = await b.pull(2);
  assert.deepEqual([got.resync, got.records], [true, []]);
  // The full download has what is left, page after page without asking again.
  const full = await b.pull(0, { full: true });
  assert.deepEqual([full.resync, ids(full)], [false, ["y", "z"]]);
  assert.equal((await b.pull(2, { full: true })).resync, false);
  // Here since the deletion: nothing missed.
  assert.equal((await b.pull(3)).resync, false);
});

test("a deleted record that came back is not dropped with its tombstone", async () => {
  const { computer, call } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  await a.push([rec("x")]);
  await a.push([rec("x", T0 + 1, { deleted: true, blob: "" })]);
  await a.push([rec("x", T0 + 2)]);
  now = T0 + 200 * DAY;
  await call("/v1/run");
  assert.deepEqual(ids(await b.pull()), ["x"]);
});

test("many old tombstones go in one day's cleaning", async () => {
  const { computer, call, storage } = setup();
  const a = await computer("a");
  for (let i = 0; i < 2; i++) await a.push(Array.from({ length: 150 }, (_, n) => rec(`r${i}-${n}`, T0, { deleted: true, blob: "" })));
  now = T0 + 91 * DAY;
  await call("/v1/run");
  assert.deepEqual([...storage.map.keys()].filter((k) => /:(log|rec|dead):/.test(k)), []);
});

test("workspaces that start at the same moment are all cleaned", async () => {
  const { computer, call, storage } = setup();
  const sids = ["aaaaaaaaaaaa", "bbbbbbbbbbbb", "cccccccccccc"];
  const all = await Promise.all(sids.map((sid) => computer("a", sid)));
  for (const c of all) await c.push([rec("x", T0, { deleted: true, blob: "" })]);
  now = T0 + 91 * DAY;
  await call("/v1/run");
  assert.deepEqual([...storage.map.keys()].filter((k) => /:(log|rec|dead):/.test(k)), []);
});

test("cleaning that fails never stops the relay's runs", async () => {
  const { computer, call, storage } = setup();
  await computer("a");
  await storage.put("syncs", [S, "eeeeeeeeeeee"]);
  await storage.put("sync:eeeeeeeeeeee:dead:0000000000001:0000000000000001", { rec: "x" });
  await call("/v1/run");
  assert.equal((await call("/v1/ping")).lastRun, new Date(T0).toISOString());
});

// ---------------------------------------------------------------- computers

test("register lists devices with lastSeen", async () => {
  const { computer } = setup();
  const a = await computer("a");
  now = T0 + 60_000;
  const b = await computer("b");
  now = T0 + 120_000;
  await a.pull();
  const { devices } = await b.register("Home iMac");
  assert.deepEqual(devices, [
    { deviceId: "a", name: "name of a", lastSeen: new Date(T0 + 120_000).toISOString() },
    { deviceId: "b", name: "Home iMac", lastSeen: new Date(T0 + 120_000).toISOString() },
  ]);
});

test("a pull names the computers", async () => {
  const { computer } = setup();
  const [a] = [await computer("a"), await computer("b")];
  assert.deepEqual((await a.pull()).devices.map((d) => d.name), ["name of a", "name of b"]);
});

test("a forgotten computer is told so and can't push or pull", async () => {
  const { computer, call } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  await a.push([rec("x")]);
  const { devices } = await call("/v1/devices/forget", { syncId: S, deviceId: "b" });
  assert.deepEqual(devices.map((d) => d.deviceId), ["a"]);
  assert.equal((await b.pull()).refused, "unknown_device");
  assert.equal((await b.push([rec("y")])).refused, "unknown_device");
  // Forgetting twice is no error.
  assert.equal((await call("/v1/devices/forget", { syncId: S, deviceId: "b" })).devices.length, 1);
});

test("a relay set up again is another store", async () => {
  const one = setup();
  const a = await one.computer("a");
  const { store } = await a.pull();
  assert.equal((await a.register()).store, store);
  const two = setup();
  const later = await two.call("/v1/sync/pull", { syncId: S, deviceId: "a", after: 40 });
  assert.equal(later.refused, "unknown_device");
  assert.equal(later.store, null);
  assert.notEqual((await (await two.computer("a")).pull()).store, store);
});

test("an unsigned request is refused 401", async () => {
  const { call, computer, storage } = setup();
  await computer("a");
  const rows = storage.map.size;
  for (const path of ["/v1/devices/register", "/v1/devices/forget", "/v1/sync/push", "/v1/sync/pull", "/v1/claims/take", "/v1/claims/auto"]) {
    const r = await call(path, { syncId: S, deviceId: "a", name: "n", records: [rec("x")], after: 0 }, { key: randomKey(), raw: true });
    assert.equal(r.status, 401, path);
  }
  assert.equal(storage.map.size, rows);
});

// ------------------------------------------------------------------ claims

const MIN = 60_000;
/** A post to claim: the number of its last claim known to be over. */
const post = (id, settled = 0) => ({ id, settled, blob: `sealed ${id}` });
const plan = (planId, more = {}) => ({
  v: VERSION,
  planId,
  channelId: "ch1",
  publishAt: new Date(T0 + 60 * MIN).toISOString(),
  lateUntil: new Date(T0 + 70 * MIN).toISOString(),
  auth: { kind: "static" },
  secrets: { accessToken: "tok" },
  segments: [{
    postId: "one",
    delayMinutes: 0,
    steps: [{ name: "post", effect: "publish", request: { method: "POST", url: "https://p.test/post", headers: [], body: { kind: "json", value: {} } }, extract: { id: "/id" } }],
    release: { id: "{{v.id}}", url: "https://p.test/{{v.id}}", meta: null },
  }],
  ...more,
});
const claims = (r) => r.records.filter((x) => x.kind === "claim").map((x) => x.claim);

test("a second claim for a post is held", async () => {
  const { computer } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  const first = await a.claim([post("p")], "t1");
  assert.deepEqual(first, { result: "ok", numbers: { p: T0 } });
  assert.deepEqual(await b.claim([post("p")], "t2"), { result: "held", claims: { p: { n: T0, holder: "a", plan: null, released: false } } });
  // The answer was lost: the same request again is the same claim.
  assert.deepEqual(await a.claim([post("p")], "t1"), first);
  // The same computer, another attempt: it doesn't know how the first ended.
  assert.equal((await a.claim([post("p")], "t3")).result, "held");
});

test("claims taken at the same moment go to one", async () => {
  const { computer } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  const got = await Promise.all([a.claim([post("p")], "t1"), b.claim([post("p")], "t2")]);
  assert.deepEqual(got.map((g) => g.result).sort(), ["held", "ok"]);
});

test("a claim known to be over makes room for the next", async () => {
  const { computer } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  await a.push([rec("x")]);
  const { n } = { n: (await a.claim([post("p")], "t1")).numbers.p };
  assert.equal((await b.claim([post("p", n - 1)], "t2")).result, "held");
  const second = await b.claim([post("p", n)], "t2");
  assert.ok(second.numbers.p > n);
  // The first is over, the second isn't.
  assert.equal((await a.claim([post("p", n)], "t4")).result, "held");
});

test("a relay set up again never numbers a claim lower", async () => {
  const [one, two] = [setup(), setup()];
  const first = await (await one.computer("a")).claim([post("p")], "t1");
  now += MIN;
  // What was over before says nothing about the claims after.
  await (await two.computer("a")).claim([post("p")], "t2");
  assert.equal((await (await two.computer("b")).claim([post("p", first.numbers.p)], "t3")).result, "held");
});

test("all posts of a thread are claimed, or none", async () => {
  const { computer } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  await a.claim([post("reply")], "t1");
  assert.deepEqual(Object.keys((await b.claim([post("root"), post("reply")], "t2")).claims), ["reply"]);
  assert.equal((await a.claim([post("root")], "t3")).result, "ok");
});

test("a claim comes with the next pull, once", async () => {
  const { computer } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  await a.claim([post("p")], "t1");
  const got = await b.pull();
  assert.deepEqual(got.records.map((r) => [r.kind, r.id, r.blob, r.claim]), [["claim", "p", "sealed p", { n: T0, holder: "a", plan: null, released: false }]]);
  assert.deepEqual((await b.pull(got.next)).records, []);
  // Its own too: the answer that gave it may have been lost.
  const own = await a.pull();
  assert.deepEqual(claims(own), claims(got));
  assert.deepEqual((await a.pull(own.next)).records, []);
});

test("a computer can't push a claim", async () => {
  const { computer } = setup();
  const a = await computer("a");
  assert.equal((await a.push([rec("p", T0, { kind: "claim" })])).refused, "bad kind");
});

test("a hold takes the claims of its posts", async () => {
  const { computer } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  const held = await a.hold(plan("plan-1"), [post("root"), post("reply")]);
  assert.equal(held.result, "held");
  assert.deepEqual(Object.keys(held.numbers), ["root", "reply"]);
  assert.deepEqual(claims(await b.pull()).map((c) => [c.holder, c.plan]), [["relay", "plan-1"], ["relay", "plan-1"]]);
  // Neither a computer nor another plan gets them now.
  assert.equal((await b.claim([post("reply")], "t")).result, "held");
  const other = await b.hold(plan("plan-2"), [post("root")]);
  assert.deepEqual([other.result, other.reason, Object.keys(other.claims)], ["refused", "claimed", ["root"]]);
  assert.deepEqual((await b.call("/v1/results")).states, { "plan-1": "held" });
  // The same hold again (its answer was lost).
  assert.deepEqual(await a.hold(plan("plan-1"), [post("root"), post("reply")]), held);
});

test("a post a computer is sending is not held", async () => {
  const { computer } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  await a.claim([post("root")], "t");
  assert.equal((await b.hold(plan("plan-1"), [post("root")])).reason, "claimed");
  assert.deepEqual((await b.call("/v1/results")).states, {});
});

test("a hold without claims is refused for a synced workspace", async () => {
  const { computer } = setup();
  const a = await computer("a");
  for (const posts of [undefined, []]) {
    assert.deepEqual([(await a.hold(plan("plan-1"), posts)).result, (await a.hold(plan("plan-1"), posts)).reason], ["refused", "no claims"]);
  }
});

test("a removed computer gets no claim and no hold", async () => {
  const { computer, call } = setup();
  const a = await computer("a");
  await call("/v1/devices/forget", { syncId: S, deviceId: "a" });
  assert.equal((await a.claim([post("p")], "t")).refused, "unknown_device");
  assert.equal((await a.auto("k")).refused, "unknown_device");
  assert.equal((await a.hold(plan("plan-1"), [post("p")])).reason, "unknown_device");
});

test("taking a plan back gives its claims back", async () => {
  const { computer } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  await a.hold(plan("plan-1"), [post("root")]);
  const seen = await b.pull();
  assert.equal((await b.call("/v1/take", { planIds: ["plan-1"] })).results["plan-1"], "returned");
  // Both are told, whoever took it back.
  for (const c of [a, b]) assert.deepEqual(claims(await c.pull(seen.next)).map((x) => [x.plan, x.released]), [["plan-1", true]]);
  assert.equal((await a.claim([post("root")], "t")).result, "ok");
});

test("a finished plan keeps its claims", async () => {
  const { computer } = setup();
  const a = await computer("a");
  hooks.fetch = async () => new Response(JSON.stringify({ id: "9" }), { status: 200 });
  await a.hold(plan("plan-1"), [post("root")]);
  now = T0 + 61 * MIN;
  await a.call("/v1/run");
  assert.equal((await a.call("/v1/results")).states["plan-1"], "done");
  await a.call("/v1/ack", { planIds: ["plan-1"] });
  assert.equal((await a.call("/v1/take", { planIds: ["plan-1"] })).results["plan-1"], "unknown_post");
  assert.equal((await a.claim([post("root")], "t")).result, "held");
});

test("an automatic claim is granted once, even after the sender changes", async () => {
  const { computer } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  assert.equal((await a.pull(0, { sender: true })).sender, "a");
  assert.equal((await a.auto("feed:x")).result, "ok");
  now += 10 * MIN;
  assert.equal((await b.pull(0, { sender: true })).sender, "b");
  assert.equal((await b.auto("feed:x")).result, "held");
  // Its own, when the answer was lost.
  assert.equal((await a.auto("feed:x")).result, "ok");
});

test("claims of automatic actions go after 400 days, those of posts stay", async () => {
  const { computer } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  await a.auto("feed:x");
  await a.claim([post("p")], "t");
  now += 399 * DAY;
  await a.call("/v1/run");
  assert.equal((await b.auto("feed:x")).result, "held");
  now += 2 * DAY;
  await a.call("/v1/run");
  assert.equal((await b.auto("feed:x")).result, "ok");
  assert.equal((await b.claim([post("p")], "t2")).result, "held");
});

test("the sender role moves after 3 minutes without renewal", async () => {
  const { computer } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  // Looking isn't asking.
  assert.equal((await a.pull()).sender, null);
  assert.equal((await a.pull(0, { sender: true })).sender, "a");
  now += 2 * MIN;
  assert.equal((await b.pull(0, { sender: true })).sender, "a");
  await a.pull(0, { sender: true });
  now += 3 * MIN;
  assert.equal((await b.pull(0, { sender: true })).sender, "a");
  now += 1000;
  // A pull that doesn't ask renews nothing.
  assert.equal((await a.pull()).sender, null);
  assert.equal((await b.pull(0, { sender: true })).sender, "b");
  assert.equal((await a.pull(0, { sender: true })).sender, "b");
});

test("a removed computer's role is free at once", async () => {
  const { computer, call } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  await a.pull(0, { sender: true });
  await call("/v1/devices/forget", { syncId: S, deviceId: "a" });
  assert.equal((await b.pull(0, { sender: true })).sender, "b");
});

test("a plan held before sync was turned on gets its claims when held again", async () => {
  const { computer, call } = setup();
  assert.equal((await call("/v1/hold", { plan: plan("plan-1") })).result, "held");
  const a = await computer("a");
  assert.deepEqual((await a.hold(plan("plan-1"), [post("root")])).numbers, { root: T0 });
  assert.equal((await a.claim([post("root")], "t")).result, "held");
  await call("/v1/take", { planIds: ["plan-1"] });
  assert.equal((await a.claim([post("root")], "t")).result, "ok");
});

test("a take-back that stops halfway leaves the plan to take back again", async () => {
  const { computer, storage } = setup();
  const a = await computer("a");
  await a.hold(plan("plan-1"), [post("root")]);
  const put = storage.put;
  // Thrown at once, so the deletion that goes with it is lost too, as when
  // the relay stops there.
  storage.put = function (k, v) {
    if (typeof k === "object") throw new Error("stopped");
    return put.call(this, k, v);
  };
  await a.call("/v1/take", { planIds: ["plan-1"] }).catch(() => {});
  storage.put = put;
  assert.equal((await a.call("/v1/take", { planIds: ["plan-1"] })).results["plan-1"], "returned");
  assert.equal((await a.claim([post("root")], "t")).result, "ok");
});

/** `a` holds plans due in an hour; they are sent. */
async function sent(a, ...names) {
  hooks.fetch = async () => new Response(JSON.stringify({ id: "9" }), { status: 200 });
  for (const n of names) await a.hold(plan(n, { publishAt: new Date(now + 60 * MIN).toISOString(), lateUntil: new Date(now + 70 * MIN).toISOString() }), [post(`post of ${n}`)]);
  now += 61 * MIN;
  await a.call("/v1/run");
}
const planIds = (r) => r.plans.map((x) => x.planId);
/** What a computer does each minute: reads the results and says so. */
async function reads(c) {
  const r = await c.results();
  await c.ack({ planIds: planIds(r), doneNext: r.doneNext });
  return planIds(r);
}

test("results stay until every device has read them", async () => {
  const { computer, storage } = setup();
  const [a, b, c] = [await computer("a"), await computer("b"), await computer("c")];
  await sent(a, "plan-1", "plan-2");
  assert.deepEqual(await reads(a), ["plan-1", "plan-2"]);
  assert.deepEqual(await reads(a), [], "each reads them once");
  const r = await b.results();
  assert.deepEqual(planIds(r), ["plan-1", "plan-2"]);
  assert.deepEqual(r.plans[0].segments.map((s) => [s.postId, s.state]), [["one", "published"]]);
  assert.deepEqual(planIds(await b.results()), ["plan-1", "plan-2"], "until it says so");
  await reads(b);
  assert.deepEqual(await reads(b), []);
  // A finished plan is no longer looked at every minute.
  assert.equal((await storage.list({ prefix: "plan:" })).size, 0);
  assert.deepEqual(await reads(c), ["plan-1", "plan-2"]);
  assert.equal([...storage.map.keys()].filter((k) => k.includes(":done:")).length, 0, "nobody needs them now");
});

test("results two computers read at the same moment are applied by both and kept for the third", async () => {
  const { computer } = setup();
  const [a, b, c] = [await computer("a"), await computer("b"), await computer("c")];
  await sent(a, "plan-1");
  const [x, y] = [await a.results(), await b.results()];
  await a.ack({ planIds: planIds(x), doneNext: x.doneNext });
  await b.ack({ planIds: planIds(y), doneNext: y.doneNext });
  assert.deepEqual(await reads(c), ["plan-1"]);
});

test("a computer that is removed, or away for 90 days, keeps no results", async () => {
  const { computer, storage } = setup();
  const [a, b, c] = [await computer("a"), await computer("b"), await computer("c")];
  const kept = () => [...storage.map.keys()].filter((k) => k.includes(":done:")).length;
  await sent(a, "plan-1");
  await reads(a);
  await reads(b);
  assert.equal(kept(), 1);
  await a.forget("c");
  await a.call("/v1/run");
  now += DAY;
  await a.call("/v1/run");
  assert.equal(kept(), 0);
  await sent(a, "plan-2");
  await reads(a);
  now += 91 * DAY;
  await a.call("/v1/run");
  assert.equal(kept(), 0);
});

test("a new computer isn't given the results from before it came", async () => {
  const { computer } = setup();
  const [a] = [await computer("a"), await computer("b")];
  await sent(a, "plan-1");
  await reads(a);
  const c = await computer("c");
  assert.deepEqual(await reads(c), []);
  // Registering again (a new name) loses nothing.
  await sent(a, "plan-2");
  await reads(a);
  await c.register("Laptop");
  assert.deepEqual(await reads(c), ["plan-2"]);
});

test("with one computer results go when it has read them", async () => {
  const { computer, storage } = setup();
  const a = await computer("a");
  await sent(a, "plan-1");
  assert.deepEqual(await reads(a), ["plan-1"]);
  assert.equal([...storage.map.keys()].filter((k) => k.includes(":done:") || k.startsWith("plan:")).length, 0);
});

test("a comment on a channel the relay answers isn't given to a computer", async () => {
  const { computer, storage } = setup();
  const a = await computer("a");
  assert.equal((await a.auto("reply 1", { channelId: "ch1" })).result, "ok");
  await storage.put("watch:ch1", { gen: 1, taken: false });
  assert.equal((await a.auto("reply 2", { channelId: "ch1" })).result, "held");
  assert.equal((await a.auto("reply 2", { channelId: "ch2" })).result, "ok");
  await storage.put("watch:ch1", { gen: 1, taken: true });
  assert.equal((await a.auto("reply 3", { channelId: "ch1" })).result, "ok");
});

// ------------------------------------------------- who renews a sign-in

const tokens = (n) => ({ accessToken: `at-${n}`, refreshToken: `rt-${n}`, expiresAt: Math.floor(T0 / 1000) + n });

test("one computer renews a sign-in at a time", async () => {
  const { computer } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  const got = await a.lease();
  assert.deepEqual([got.result, got.lost, got.tokens], ["granted", false, undefined]);
  assert.equal((await b.lease()).result, "busy");
  // Another channel is another matter.
  assert.equal((await b.lease({ channelId: "ch2" })).result, "granted");
  // The answer was lost: asked again.
  const again = await a.lease();
  assert.deepEqual([again.result, again.n > got.n], ["granted", true]);
  // Only the last answer counts.
  await a.done(got.n, true);
  assert.equal((await b.lease()).result, "busy");
  await a.done(again.n, true);
  now += 10;
  const next = await b.lease();
  assert.deepEqual([next.result, next.lost, next.n > again.n], ["granted", false, true]);
});

test("a renewal nobody heard the end of is told to the next computer", async () => {
  const { computer } = setup();
  const [a, b, c] = [await computer("a"), await computer("b"), await computer("c")];
  const old = await a.lease();
  now += 3 * MIN + 1;
  const got = await b.lease();
  assert.deepEqual([got.result, got.lost], ["granted", true]);
  // It couldn't renew: still so for the next one.
  await b.done(got.n, false);
  const third = await c.lease();
  assert.deepEqual([third.result, third.lost], ["granted", true]);
  await c.done(third.n, false);
  // The first one is back, and has shared what it got.
  await a.done(old.n, true);
  assert.equal((await c.lease()).lost, false);
});

test("a renewal by a computer that was removed isn't waited for", async () => {
  const { computer } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  await a.lease();
  await b.forget("a");
  now += 3 * MIN + 1;
  assert.equal((await b.lease()).lost, false);
});

const leasePlan = (id) => ({ ...plan(id), channelId: "ch1" });

test("a sign-in goes to the relay with a plan, and to whichever computer needs it", async () => {
  const { computer, storage } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  const mine = await a.lease({ keep: true });
  assert.equal(mine.result, "granted");
  const lease = { channelId: "ch1", gen: mine.n, tokens: tokens(1) };
  const posts = (id) => [{ id, settled: 0, blob: "x" }];
  assert.equal((await a.hold(leasePlan("p1"), posts("x"), lease)).result, "held");
  // A computer that only wants to hand over a post leaves it there.
  assert.deepEqual(await b.lease({ keep: true }), { result: "relay", gen: mine.n });
  assert.equal((await b.hold(leasePlan("p2"), posts("y"), { ...lease, tokens: tokens(0) })).result, "held");
  // Nor one that thinks that nothing there needs it.
  assert.equal((await b.lease({ idle: true })).result, "relay");
  // One that has to renew takes it, with the tokens; a lost answer changes
  // nothing.
  const got = await b.lease();
  assert.deepEqual([got.result, got.tokens], ["granted", tokens(1)]);
  assert.equal((await a.lease()).result, "busy");
  const again = await b.lease();
  assert.deepEqual(again.tokens, tokens(1));
  await b.done(again.n, true);
  assert.ok(![...storage.map.keys()].some((k) => k.includes("lease:")), "nothing is kept");
  assert.equal((await a.lease()).tokens, undefined);
});

test("the relay takes a sign-in only from the computer that may renew it", async () => {
  const { computer } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  const mine = await a.lease();
  const posts = [{ id: "x", settled: 0, blob: "x" }];
  const refused = async (c, gen) => {
    const r = await c.hold(leasePlan("p1"), posts, { channelId: "ch1", gen, tokens: tokens(1) });
    assert.deepEqual([r.result, r.reason], ["refused", "stale lease"]);
  };
  await refused(b, mine.n);
  await refused(a, mine.n - 1);
  // The post is still free.
  assert.ok((await b.claim(posts, "t")).numbers);
});

// ---------------------------------------------------------------- new keys

test("clearing drops what was sealed and the computers, and starts a new store", async () => {
  const { computer, storage } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  await a.push([rec("x"), rec("y"), rec("gone", T0, { deleted: true })]);
  const before = (await a.pull()).store;
  const out = await a.clear();
  assert.notEqual(out.store, before);
  for (const c of [a, b]) assert.deepEqual(await c.pull(), { refused: "unknown_device", store: out.store });
  const left = [...storage.map.keys()].filter((k) => k.startsWith(`sync:${S}:`));
  assert.deepEqual(left, [`sync:${S}:meta`]);
  // Filled again, a computer gets it all from the start, without a full
  // download (which would delete what isn't back yet).
  await a.register();
  await a.push([rec("x", T0, { blob: "sealed anew" })]);
  await b.register();
  const got = await b.pull();
  assert.deepEqual([got.resync, got.records.map((r) => r.blob)], [false, ["sealed anew"]]);
});

test("clearing keeps who sends what, and what was done", async () => {
  const { computer } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  const post = { id: "p1", settled: 0, blob: "claim blob" };
  await b.claim([post], "t1");
  await b.auto("repost-1");
  await a.push([rec("x")]);
  await a.clear();
  await a.register();
  const got = await a.pull();
  assert.deepEqual(got.records.map((r) => [r.kind, r.id, r.blob]), [["claim", "p1", "claim blob"]]);
  assert.equal((await a.claim([post], "t2")).result, "held");
  assert.equal((await a.auto("repost-1")).result, "held");
});

test("clearing that stopped halfway goes on when a computer comes", async () => {
  const { computer, storage } = setup();
  const a = await computer("a");
  await a.push(Array.from({ length: 150 }, (_, i) => rec(`r${i}`)));
  const del = storage.delete.bind(storage);
  let n = 0;
  storage.delete = async (k) => {
    if (++n > 2) throw new Error("the relay stopped");
    return del(k);
  };
  await a.clear().catch(() => {});
  storage.delete = del;
  await a.register();
  assert.deepEqual((await a.pull(0, { full: true })).records, []);
});

test("clearing all of it leaves nothing, and other workspaces alone", async () => {
  const { computer, storage } = setup();
  const [a, other] = [await computer("a"), await computer("a", "eeeeeeeeeeee")];
  await a.push([rec("x")]);
  await a.claim([{ id: "p1", settled: 0, blob: "b" }], "t1");
  await a.auto("k");
  await other.push([rec("theirs")]);
  assert.deepEqual(await a.clear({ all: true }), { store: null });
  assert.deepEqual([...storage.map.keys()].filter((k) => k.startsWith(`sync:${S}:`)), []);
  assert.deepEqual(await storage.get("syncs"), ["eeeeeeeeeeee"]);
  assert.equal((await other.pull(0, { full: true })).records.length, 1);
});

test("only a computer of the workspace can clear it", async () => {
  const { computer } = setup();
  const [a, b] = [await computer("a"), await computer("b")];
  await a.push([rec("x")]);
  await a.forget("b");
  assert.equal((await b.clear()).refused, "unknown_device");
  assert.equal((await a.pull(0, { full: true })).records.length, 1);
});
