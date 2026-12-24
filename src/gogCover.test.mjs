import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { test } from "node:test";

const read = file => readFileSync(new URL(file, import.meta.url), "utf8");
const hooks = read("./gogCover.ts").replace(/^import .*$/gm, "").replace(/^export /gm, "");
const cover = read("./components/Cover.tsx");
const candidates = cover.slice(cover.indexOf("function pcCoverSources("), cover.indexOf("/** The first picture of a game's tile"));
const code = stripTypeScriptTypes(hooks + "\n" + candidates);
const id = "1207658924";
const original = "https://images-2.gog-statics.com/" + "a".repeat(64) + ".jpg";
const vertical = original.replace(".jpg", "_glx_vertical_cover.jpg");
const banner = original.replace("a".repeat(64), "b".repeat(64)).replace(".jpg", "_392.jpg");
const game = { source: "gog", sourceId: id, installed: true, art: { cover: [banner], squareCover: ["square"] } };

function fixture(known = original) {
  const calls = [];
  const localStorage = { getItem(key) {
    assert.equal(key, "aster.gog.box-art.v1");
    return JSON.stringify([[id, { url: known, until: Date.now() + 3600000 }]]);
  } };
  const lookup = Function("isTauri", "localStorage", "invoke", code +
    "\nreturn { gogPortraitSources, knownGogPortrait, pcCoverSources, prefetchGogCovers };"
  )(true, localStorage, (...args) => { calls.push(args); return new Promise(() => {}); });
  return { ...lookup, calls };
}

test("a cached GOG box gains a sharper candidate offline and keeps the original before the banner", () => {
  const f = fixture();
  for (const installed of [true, false]) {
    const title = { ...game, installed };
    f.prefetchGogCovers([title]);
    const portrait = f.knownGogPortrait(title);
    assert.equal(portrait, original);
    assert.deepEqual(f.pcCoverSources(title, false, portrait), [vertical, original, banner, "square"]);
    assert.deepEqual(f.pcCoverSources(title, true, portrait), ["square", banner]);
  }
  assert.deepEqual(f.calls, []);
});

test("manual, local, SteamGridDB, other stores and known Galaxy covers do not trigger GOG lookups", () => {
  const f = fixture();
  for (const entry of [
    { ...game, customCover: true }, { ...game, source: "steam" },
    ...[vertical, "C:/art/cover.jpg", "https://cdn.steamgriddb.com/grid/1.png"].map(src => ({ ...game, art: { cover: [src] } })),
  ]) {
    assert.equal(f.knownGogPortrait(entry), false);
    f.prefetchGogCovers([entry]);
  }
  assert.deepEqual(f.calls, []);
});

test("only bare JPG product art on approved GOG image hosts receives a new suffix", () => {
  const f = fixture();
  for (const source of [original, original.replace("images-2", "images")]) {
    assert.deepEqual(f.gogPortraitSources(source), [source.replace(".jpg", "_glx_vertical_cover.jpg"), source]);
  }
  for (const source of [banner, vertical, original+"?query", original.replace(".jpg",".png"),
    original.replace("images-2","images-5"), original.replace(".com/",".com.invalid/"),
    original.replace("https:", "http:"), original.replace("images-2", "other.test/path/images-2")]) {
    assert.deepEqual(f.gogPortraitSources(source), [source]);
  }
  assert.equal(fixture(original+"?query").knownGogPortrait(game), undefined);
});

test("a missing Galaxy variant falls back to the original, ignoring stale tile responses", async () => {
  for (const [loaded, stale] of [[true, false], [false, false], [true, true]]) {
    const calls = [];
    const ready = [];
    const effects = [];
    const values = [{ id, url: original }, true, undefined];
    const useGogCover = Function("isTauri", "useState", "useEffect", "thumbSrc", "isDecoded", "loadImage",
      code + "\nreturn useGogCover;")(
        true, () => [values.shift(), value => ready.push(value)], effect => effects.push(effect),
        (url, size, portrait) => { assert.equal(portrait, true); return url; }, () => false,
        async url => { calls.push(url); return url === original && loaded ? {} : null; });
    assert.equal(useGogCover(game, { enabled: true, edge: 400 }), undefined);
    const stop = effects.at(-1)();
    if (stale) stop();
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(calls, stale ? [vertical] : [vertical, original]);
    assert.deepEqual(ready, loaded && !stale ? [vertical] : []);
  }
});
