// What the settings panel finds for the words a person types. Run: pnpm test.

import { test } from "node:test";
import assert from "node:assert/strict";
import { findSettings } from "../src/lib/settingSearch.ts";

const S = [
  { id: "late", name: "Late posts", near: "General", help: "When your computer was off or asleep at post time" },
  { id: "theme", name: "Theme", near: "Appearance Light Dark", help: "Follows your computer" },
  { id: "email", name: "Email", near: "Notifications", help: "Your own mail account" },
  { id: "ai", name: "AI writing", near: "AI", help: "Improve or shorten a post" },
  { id: "templates", name: "Templates", near: "Library", help: "Text to start a post from" },
];

test("finds by name, by value and by the explanation, the name first", () => {
  assert.deepEqual(findSettings(S, "dark"), ["theme"]);
  assert.deepEqual(findSettings(S, "asleep"), ["late"]);
  assert.equal(findSettings(S, "post")[0], "late");
  assert.deepEqual(findSettings(S, "library"), ["templates"]);
});

test("a word is matched from its start: “ai” is not in “Email”", () => {
  assert.deepEqual(findSettings(S, "AI"), ["ai"]);
});

test("every word counts; when no setting has them all, the closest are kept", () => {
  assert.deepEqual(findSettings(S, "late general"), ["late"]);
  assert.deepEqual(findSettings(S, "dark banana"), ["theme"]);
  assert.deepEqual(findSettings(S, "banana"), []);
  assert.deepEqual(findSettings(S, "  "), []);
});

test("accents don’t matter, and scripts without spaces match anywhere", () => {
  const more = [{ id: "vi", name: "Ngôn ngữ", near: "", help: "" }, { id: "ja", name: "ウィンドウの色", near: "", help: "" }];
  assert.deepEqual(findSettings(more, "ngon"), ["vi"]);
  assert.deepEqual(findSettings(more, "色"), ["ja"]);
});
