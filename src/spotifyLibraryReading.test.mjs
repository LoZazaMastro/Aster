import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import test from "node:test";
import { runInNewContext } from "node:vm";

const source = (path) => readFileSync(new URL(path, import.meta.url), "utf8");
const between = (file, from, to) => stripTypeScriptTypes(file.slice(file.indexOf(from), file.indexOf(to)).replace(/^export /gm, ""));

// The real web-catalog reading, with Tauri's invoke and events replaced by a fake hidden page.
function webCatalog() {
  const body = between(source("./spotifyConnect.ts"), "type WebReading", "export type SpotifyDetail");
  const handlers = [];
  const calls = [];
  const pending = new Map();
  const context = {
    isTauri: true,
    listen: async (_event, handler) => { handlers.push(handler); return () => handlers.splice(handlers.indexOf(handler), 1); },
    invoke: (command, args) => new Promise((resolve) => calls.push({ command, args, resolve })),
    // As providerCatalogCache.ts: one request per key while it runs.
    catalogRequest: (_provider, key, load) => {
      if (pending.has(key)) return pending.get(key);
      const request = load().finally(() => pending.delete(key));
      pending.set(key, request);
      return request;
    },
    onProviderCatalogCleared: () => {},
  };
  const { spotifyWebCatalog } = runInNewContext(`${body}\n({ spotifyWebCatalog })`, context);
  const progress = (catalog) => handlers.forEach((handler) => handler({ payload: { kind: "library", id: "tracks", catalog } }));
  return { spotifyWebCatalog, calls, progress };
}
const rows = (...ids) => ({ tracks: ids.map((id) => ({ uri: "spotify:track:" + id })), albums: [], artists: [], playlists: [] });
const flush = () => new Promise((resolve) => setTimeout(resolve, 0));

test("a screen that asks for a list already being read shares the reading and its rows so far", async () => {
  const { spotifyWebCatalog, calls, progress } = webCatalog();
  const page = [];
  const widget = [];
  const first = spotifyWebCatalog("library", "tracks", (catalog) => page.push(catalog.tracks.length), ["spotify:track:a"]);
  await flush();
  progress(rows("n", "a"));
  const second = spotifyWebCatalog("library", "tracks", (catalog) => widget.push(catalog.tracks.length));
  await flush();
  progress(rows("n", "a", "b"));
  assert.equal(calls.length, 1, "one hidden page reads the list");
  assert.deepEqual(Array.from(calls[0].args.known), ["spotify:track:a"]);
  calls[0].resolve(rows("n", "a", "b", "c"));
  const [a, b] = await Promise.all([first, second]);
  assert.equal(a, b);
  assert.deepEqual(page, [2, 3]);
  assert.deepEqual(widget, [2, 3], "the second screen starts from the rows already read");
});

test("a reading that reached the kept tracks continues with them, a track saved again listed once", () => {
  const body = between(source("./spotifyCatalog.ts"), "/** The saved tracks read from the top", "// ---- The previous session's pages ----");
  const { withKnownRest } = runInNewContext(`${body}\n({ withKnownRest })`, {});
  const kept = ["a", "b", "c", "d"].map((id) => ({ uri: id }));
  const value = withKnownRest({ tracks: [{ uri: "new" }, { uri: "c" }, { uri: "a" }, { uri: "b" }], albums: [], artists: [], playlists: [] }, kept);
  assert.deepEqual(Array.from(value.tracks, (track) => track.uri), ["new", "c", "a", "b", "d"]);
});

test("a list only partly read is kept for the next session, never shorter than before", () => {
  const file = source("./spotifyCatalog.ts");
  assert.match(file, /else if \(libraryList && !partial && value\[filter\]\.length\) rememberSpotifyPage\(key, withRememberedRest\(page, rememberedSpotifyPage\(key\), filter\)\)/);
  assert.match(file, /spotifyWebCatalog\([^;]+, progress, known\)/);
});

test("an album's tracks show the album cover in the Music widget", () => {
  const file = source("./components/controlCenterMusicCatalog.ts");
  assert.match(file, /const albumCover = item\.kind === "album" \? page\.value\.detail\?\.cover \?\? item\.art : undefined;/);
});

test("the Music widget reads ahead one collection at a time and tells loading, empty and failed apart", () => {
  const file = source("./components/ControlCenterMusicLibrary.tsx");
  assert.match(file, /if \(readingAhead\.current\) return;/);
  assert.match(file, /\.finally\(\(\) => \{ readingAhead\.current = false; \}\)/);
  assert.match(file, /if \(!page\.message\) pages\.current\.set\(levelKey, page\);/);
  assert.match(file, /\{!page \|\| arriving \? <AsterLoader/);
  assert.match(file, /failed \? \[\["a", "Try again"\]/);
});

test("the Library filters keep one size in every state", () => {
  const css = source("./views/music-provider.css");
  const rule = css.slice(css.indexOf(".filter-rail.spotify-library-filters button.filter {"));
  for (const property of ["padding:", "font-size: var(--music-library-pill-font)", "font-weight: var(--ui-w-label)", "letter-spacing: var(--ui-track-label)"]) {
    assert.ok(rule.slice(0, rule.indexOf("}")).includes(property), property);
  }
  assert.match(css, /\.filter-rail\.spotify-library-filters button\.filter\.is-active \{ box-shadow: inset var\(--ui-focus-ring\), var\(--ui-focus-halo\); \}/);
});
