// The feed a release publishes (scripts/update-feed.mjs) and the settings a
// release is built with (scripts/tauri.updater.conf.json).

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { buildFeed, keyId } from "../../../scripts/update-feed.mjs";

const read = (path) => readFileSync(new URL(`../../../${path}`, import.meta.url), "utf8");
/** A key or signature as Tauri writes them, with `id` as its key's id. */
const signed = (id) => Buffer.from(`untrusted comment: x\n${Buffer.concat([Buffer.from("ED"), Buffer.alloc(8, id), Buffer.alloc(64)]).toString("base64")}\n`).toString("base64");

// The names v0.1.0 was published with.
const files = ["Dandipost_0.1.0_aarch64.app.tar.gz", "Dandipost_0.1.0_x64.app.tar.gz", "Dandipost_0.1.0_x64-setup.exe", "Dandipost_0.1.0_x64_en-US.msi", "Dandipost_0.1.0_amd64.AppImage", "Dandipost_0.1.0_amd64.deb", "Dandipost-0.1.0-1.x86_64.rpm"];
const build = (names, id = 7) => buildFeed({ tag: "v0.1.0", signatures: Object.fromEntries(names.map((n) => [n, signed(id)])), pubkey: signed(7), date: "2027-01-01T00:00:00Z" });

test("every kind of computer gets its own file, by its plain download address", () => {
  const { feed, missing } = build(files);
  assert.deepEqual(missing, []);
  assert.equal(feed.version, "0.1.0");
  const names = Object.fromEntries(Object.entries(feed.platforms).map(([k, v]) => [k, v.url.replace("https://github.com/trongawesome/dandipost/releases/download/v0.1.0/", "")]));
  assert.deepEqual(names, {
    "darwin-aarch64": files[0],
    "darwin-x86_64": files[1],
    "windows-x86_64": files[2],
    "windows-x86_64-nsis": files[2],
    "windows-x86_64-msi": files[3],
    "linux-x86_64": files[4],
  });
});

test("a build that failed leaves only its own computers without the update", () => {
  const { feed, missing } = build(files.slice(0, 1));
  assert.deepEqual(Object.keys(feed.platforms), ["darwin-aarch64"]);
  assert.equal(missing.length, 5);
});

test("a file signed with another key stops the release", () => {
  assert.throws(() => build(files, 8), /isn't the one/);
  assert.throws(() => keyId(""), /not a minisign/);
});

test("installed copies ask where the feed is published", () => {
  const { endpoints, requireSignedVersion } = JSON.parse(read("scripts/tauri.updater.conf.json")).plugins.updater;
  const [, feed] = read("crates/dandipost-core/src/updates/mod.rs").match(/FEED_URL: &str =\s*"([^"]+)"/);
  assert.deepEqual(endpoints, [feed]);
  assert.equal(requireSignedVersion, true);
});

test("other builds don't update themselves", () => {
  assert.equal(JSON.parse(read("apps/desktop/src-tauri/tauri.conf.json")).plugins?.updater, undefined);
});
