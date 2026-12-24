import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const read = (path) => readFileSync(new URL(path, import.meta.url), "utf8");
const icons = Object.fromEntries([...read("components/SettingsShortcutIcon.tsx").matchAll(/^  "([\w:-]+)": "([\w-]+)",?\r?$/gm)].map((match) => [match[1], match[2]]));
const settings = read("views/Settings.tsx");

test("every settings icon is one of Tabler's", () => {
  const catalogue = JSON.parse(read("assets/shortcuts/icon-catalog.json"));
  assert.ok(Object.keys(icons).length > 200);
  assert.deepEqual(Object.entries(icons).filter(([, name]) => !catalogue[name + "-outline"]), []);
});

test("no settings row is left with the generic icon", () => {
  // Rows that show a mark of their own.
  const own = new Set(["iidb-key", "gaming-switch", "retro-achievements", "rpcs3-trophies"]);
  const missing = [];
  for (const row of settings.matchAll(/(?:kind: "(?:toggle|button|slider)", id: |choice\(|displayChoices\(|deviceLevel\()"([\w:-]+)"(.*)/g)) {
    // An id that ends in «-» is completed by what follows it: its prefix has the icon.
    if (!icons[row[1]] && !own.has(row[1]) && !row[1].endsWith("-") && !/\b(?:icon|leading):/.test(row[2])) missing.push(row[1]);
  }
  assert.deepEqual(missing, []);
});

test("the explanation shows the row's own mark", () => {
  assert.match(settings, /\{rowMark\(item\) \?\? <SettingsShortcutIcon id=\{item\.id\} \/>\}/);
  assert.match(settings, /illustration=\{[^\n]*rowMark\(contextItem\)/);
});
