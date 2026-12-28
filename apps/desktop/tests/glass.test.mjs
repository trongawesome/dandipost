// What the Mac app's window is told to put behind the page (src/lib/glassLayout.ts).

import { test } from "node:test";
import assert from "node:assert/strict";
import { hasPane, openingsPath, paneOf, parseColor } from "../src/lib/glassLayout.ts";

const page = { width: 1200, height: 800, inFront: true };
const button = (over = {}) => ({ box: { x: 84, y: 10, width: 28, height: 28 }, radius: 999, accent: false, filled: false, ...over });

test("reads the two forms a computed colour comes in", () => {
  assert.deepEqual(parseColor("rgb(255, 0, 51)"), [1, 0, 0.2, 1]);
  assert.deepEqual(parseColor("rgba(0, 0, 0, 0.5)"), [0, 0, 0, 0.5]);
  assert.deepEqual(parseColor("color(srgb 0.9 0.8 0.7 / 0.75)"), [0.9, 0.8, 0.7, 0.75]);
  assert.equal(parseColor("transparent"), null);
  assert.equal(parseColor("color(srgb none 0 0)"), null);
});

test("the accent button has a pane only while the window is in front", () => {
  const behind = { ...page, inFront: false };
  assert.equal(hasPane(button({ accent: true }), page), true);
  assert.equal(hasPane(button({ accent: true }), behind), false);
  assert.equal(hasPane(button(), behind), true);
});

test("no pane for a button with its own fill, no size, or off the window", () => {
  assert.equal(hasPane(button({ filled: true }), page), false);
  assert.equal(hasPane(button({ box: { x: 0, y: 0, width: 0, height: 0 } }), page), false);
  assert.equal(hasPane(button({ box: { x: -40, y: 10, width: 28, height: 28 } }), page), false);
  assert.equal(hasPane(button({ box: { x: 10, y: 800, width: 28, height: 28 } }), page), false);
});

test("a pane follows the text size, and a pill becomes a capsule", () => {
  assert.deepEqual(paneOf(button(), 1.5, null), { x: 126, y: 15, width: 42, height: 42, radius: 21, tint: null });
  assert.equal(paneOf(button({ radius: 12, box: { x: 0, y: 0, width: 36, height: 36 } }), 1, null).radius, 12);
});

test("only the accent button's glass is tinted", () => {
  const tint = [0.2, 0.2, 1, 1];
  assert.deepEqual(paneOf(button({ accent: true }), 1, tint).tint, tint);
  assert.equal(paneOf(button(), 1, tint).tint, null);
});

test("the sheet opens at a button on it, in the sheet's own pixels", () => {
  const sheet = { x: 60, y: 48, width: 400, height: 300 };
  const pill = { box: { x: 360, y: 56, width: 80, height: 32 }, radius: 9999 };
  assert.equal(
    openingsPath(sheet, [pill]),
    'path(evenodd, "M0 0H400V300H0ZM316 8h48a16 16 0 0 1 16 16v0a16 16 0 0 1 -16 16h-48a16 16 0 0 1 -16 -16v0a16 16 0 0 1 16 -16Z")',
  );
});
