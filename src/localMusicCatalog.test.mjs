import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(new URL("./components/controlCenterMusicCatalog.ts", import.meta.url), "utf8");
const local = source.slice(source.indexOf("export const kinds"), source.indexOf("async function spotifySaved"));
const code = stripTypeScriptTypes(local.replace(/^export /gm, "")) + "\n({ loadMusicFolders, fromTracks })";
const track = (n, extras) => ({
  path: "C:\\Songs\\A\\" + n + ".flac", title: "Song " + n,
  artist: "Alice", album: "Record", trackNumber: n, ...extras,
});
function catalog() {
  let language = "it-IT";
  const { loadMusicFolders, fromTracks } = runInNewContext(code, {
    musicLibrary: async rows => rows,
    restoreLastPlayedTrack() {},
    locale: () => language,
  });
  return {
    scan: rows => loadMusicFolders([rows]),
    page: (scan, kind) => fromTracks(scan, "library", "", kind).items,
    language: next => { language = next; },
  };
}

test("tracks need no groups and albums and artists share one scan in disc order", async () => {
  const library = catalog();
  const data = await library.scan([track(3, { discNumber: 2 }), track(2), track(1, { artist: "Alice; Bob" })]);
  assert.equal(library.page(data, "tracks"), data.items);
  assert.equal(data.groups, undefined);
  const albums = library.page(data, "albums");
  assert.deepEqual(Array.from(albums[0].children, row => row.title), ["Song 1", "Song 2", "Song 3"]);
  const groups = data.groups;
  const artists = library.page(data, "artists");
  assert.deepEqual(Array.from(artists, row => row.title), ["Alice", "Bob"]);
  assert.equal(data.groups, groups);
  assert.equal(library.page(data, "albums")[0], albums[0]);
  assert.deepEqual(Array.from(library.page(data, "tracks"), row => row.title), ["Song 3", "Song 2", "Song 1"]);
  library.language("de-DE");
  library.page(data, "artists");
  assert.notEqual(data.groups, groups);
  assert.equal(data.groups.language, "de-DE");
});

test("a new scan of the same paths cannot share another visit's metadata or membership", async () => {
  const library = catalog();
  const first = await library.scan([track(1), track(2)]);
  const prior = library.page(first, "albums")[0];
  const second = await library.scan([track(1, { album: "New", artist: "Bob", artistPortrait: "new-art" })]);
  const album = library.page(second, "albums")[0];
  assert.equal(album.title, "New");
  assert.equal(album.children.length, 1);
  assert.equal(library.page(second, "artists")[0].art, "new-art");
  assert.notEqual(first.groups, second.groups);
  assert.equal(prior.children.length, 2);
  assert.equal(prior.title, "Record");
  const empty = await library.scan([]);
  assert.equal(library.page(empty, "artists").length, 0);
});
