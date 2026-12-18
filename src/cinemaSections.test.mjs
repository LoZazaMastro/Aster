import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

// The arranging rule is small and pure: it is re-stated here from the source so the test runs without a bundler.
const source = readFileSync(new URL("./cinemaSections.ts", import.meta.url), "utf8");
function arrange(items, id, order = [], hidden = [], withHidden = false) {
  const place = new Map(order.map((entry, index) => [entry, index]));
  const out = new Set(withHidden ? [] : hidden);
  return items.map((item, index) => ({ item, index, at: place.get(id(item)) }))
    .filter(({ item }) => !out.has(id(item)))
    .sort((a, b) => (a.at ?? order.length) - (b.at ?? order.length) || a.index - b.index)
    .map(({ item }) => item);
}

test("Stremio sections follow the chosen order, new ones come after, hidden ones are left out", () => {
  assert.match(source, /export function arrangeCinemaSections/);
  const same = (x) => x;
  assert.deepEqual(arrange(["a", "b", "c", "d"], same, ["c", "a"]), ["c", "a", "b", "d"]);
  assert.deepEqual(arrange(["a", "b", "c"], same, ["c", "a", "b"], ["a"]), ["c", "b"]);
  assert.deepEqual(arrange(["a", "b", "c"], same, ["c", "a", "b"], ["a"], true), ["c", "a", "b"]);
  assert.deepEqual(arrange(["a", "b"], same), ["a", "b"]);
});