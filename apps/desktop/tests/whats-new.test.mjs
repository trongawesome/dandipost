// The What's New screen: how its clips play, and that a page in src/whats-new is
// whole. src/whats-new/README.md says how to make one.

import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { newPlaylist, play } from "../src/lib/whatsNewPlaylist.ts";

const src = new URL("../src/", import.meta.url);
const read = (path) => readFileSync(new URL(path, src), "utf8");
const run = (p, ...events) => events.reduce(play, p);
const ended = { type: "ended" };

test("each clip leads to the next, and the last to the first", () => {
  const p = run(newPlaylist(3, true), ended);
  assert.deepEqual([p.selection, p.isStarted], [1, true]);
  assert.equal(run(p, ended, ended).selection, 0);
});

test("picking a row plays it from the start, the same row too", () => {
  const p = run(newPlaylist(3, true), { type: "select", index: 0 });
  assert.deepEqual([p.selection, p.rewinds, p.isStarted], [0, 1, true]);
  assert.equal(run(p, { type: "select", index: 3 }), p);
});

test("the arrow keys stop at the ends", () => {
  const p = newPlaylist(3, true);
  assert.equal(run(p, { type: "move", by: -1 }), p);
  assert.equal(run(p, ...Array(5).fill({ type: "move", by: 1 })).selection, 2);
});

test("with Reduce Motion a clip plays once, when asked", () => {
  const p = newPlaylist(3, false);
  assert.equal(p.isStarted, false);
  assert.equal(run(p, { type: "move", by: 1 }).isStarted, false);
  const played = run(p, { type: "select", index: 1 });
  assert.equal(played.isStarted, true);
  const after = run(played, ended);
  assert.deepEqual([after.selection, after.isStarted], [1, false]);
});

/** Size, length and sound of an MP4, from its own index. */
function inspect(file) {
  const found = { tracks: [], seconds: 0 };
  const walk = (start, end, track) => {
    for (let at = start; at + 8 <= end; ) {
      const size = file.readUInt32BE(at) || end - at;
      const type = file.toString("latin1", at + 4, at + 8);
      const body = at + 8;
      if (type === "trak") found.tracks.push((track = {}));
      if (["moov", "trak", "mdia"].includes(type)) walk(body, at + size, track);
      const wide = file[body] === 1;
      if (type === "mvhd") found.seconds = (wide ? Number(file.readBigUInt64BE(body + 24)) : file.readUInt32BE(body + 16)) / file.readUInt32BE(body + (wide ? 20 : 12));
      if (type === "tkhd") Object.assign(track, { width: file.readUInt32BE(at + size - 8) >> 16, height: file.readUInt32BE(at + size - 4) >> 16 });
      if (type === "hdlr") track.kind = file.toString("latin1", body + 8, body + 12);
      if (size < 8) break;
      at += size;
    }
  };
  walk(0, file.length);
  return found;
}

test("a clip's size, length and sound are read from the file", () => {
  const clip = inspect(readFileSync(new URL("../public/sample/demo-clip.mp4", import.meta.url)));
  const video = clip.tracks.find((t) => t.kind === "vide");
  assert.ok(video.width > 0 && video.height > 0 && clip.seconds > 0);
});

const versions = readdirSync(new URL("whats-new/", src), { withFileTypes: true }).filter((d) => d.isDirectory()).map((d) => d.name);

test("one page ships at a time", () => {
  assert.ok(versions.length <= 1, versions.join(", "));
});

for (const version of versions)
  test(`the page for ${version} is whole`, () => {
    assert.match(version, /^\d+\.\d+\.\d+$/);
    const { features, words } = JSON.parse(read(`whats-new/${version}/page.json`));
    const icons = [...read("lib/whatsNewPages.ts").match(/WHATS_NEW_ICONS = \[([^\]]+)\]/)[1].matchAll(/"(\w+)"/g)].map((m) => m[1]);
    const languages = readdirSync(new URL("i18n/locales/", src)).map((f) => f.replace(".json", ""));
    assert.ok(features.length >= 3 && features.length <= 5, "3 to 5 features");
    assert.deepEqual(Object.keys(words).sort(), languages.sort(), "every language");
    for (const [language, w] of Object.entries(words)) {
      assert.ok(w.title?.trim() && w.summary?.trim(), `${language}: title and summary`);
      assert.equal(w.features.length, features.length, `${language}: features`);
      for (const f of w.features) assert.ok(f.name?.trim() && f.text?.trim(), `${language}: name and text`);
    }
    let bytes = 0;
    for (const { icon, clip } of features) {
      assert.ok(icons.includes(icon), `icon ${icon}`);
      const file = new URL(`whats-new/${version}/${clip}`, src);
      assert.ok(/^[\w-]+\.mp4$/.test(clip) && existsSync(file), `clip ${clip}`);
      const data = readFileSync(file);
      bytes += data.length;
      const { tracks, seconds } = inspect(data);
      const video = tracks.find((t) => t.kind === "vide");
      assert.deepEqual([video?.width, video?.height], [1080, 1080], `${clip}: size`);
      assert.ok(seconds >= 3 && seconds <= 8, `${clip}: ${seconds} s`);
      assert.ok(!tracks.some((t) => t.kind === "soun"), `${clip}: has sound`);
    }
    assert.ok(bytes <= 6_000_000, `clips: ${bytes} bytes`);
  });
