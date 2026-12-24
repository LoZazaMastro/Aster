import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import test from "node:test";
import { runInNewContext } from "node:vm";

const source = (path) => readFileSync(new URL(path, import.meta.url), "utf8");
const between = (file, from, to) => stripTypeScriptTypes(file.slice(file.indexOf(from), file.indexOf(to)).replace(/^export /gm, ""));

// The real web-catalog reading, with Tauri's invoke and events replaced by a fake hidden page.
function webCatalog({ cache = true } = {}) {
  const body = between(source("./spotifyConnect.ts"), "type WebReading", "export type SpotifyDetail");
  let onClear;
  const handlers = [];
  const calls = [];
  const pending = new Map();
  const context = {
    isTauri: true,
    crypto,
    listen: async (_event, handler) => { handlers.push(handler); return () => handlers.splice(handlers.indexOf(handler), 1); },
    invoke: (command, args) => new Promise((resolve, reject) => calls.push({ command, args, resolve, reject })),
    // As providerCatalogCache.ts: one request per key while it runs.
    catalogRequest: (_provider, key, load) => {
      if (!cache) return load();
      if (pending.has(key)) return pending.get(key);
      const request = load().finally(() => { if (pending.get(key) === request) pending.delete(key); });
      pending.set(key, request);
      return request;
    },
    onProviderCatalogCleared: (callback) => { onClear = callback; },
  };
  const { spotifyWebCatalog, webReadings } = runInNewContext(`${body}\n({ spotifyWebCatalog, webReadings })`, context);
  const progress = (catalog, call = 0) => handlers.forEach((handler) => handler({ payload: { readingId: calls[call].args.readingId, kind: "library", id: "tracks", catalog } }));
  return { spotifyWebCatalog, calls, handlers, webReadings, progress, clear() { pending.clear(); onClear("spotify"); } };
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

// The real reading of a Spotify page (spotifyCatalog.ts), with the hidden page and the pages kept
// between sessions replaced: `read` answers in place of the web player, `kept` is what is remembered.
function libraryReading(read) {
  const body = between(source("./spotifyCatalog.ts"), "const catalogKinds", "// ---- The previous session's pages ----");
  const connect = source("./spotifyConnect.ts");
  const hasRows = between(connect, "export function webCatalogHasRows", "export function spotifyWebCatalog");
  const kept = new Map();
  const asked = [];
  const { loadSpotifyPage, spotifyPageKey } = runInNewContext(`${hasRows}\n${body}\n({ loadSpotifyPage, spotifyPageKey })`, {
    window: { setTimeout: (resolve) => resolve() },
    rememberedSpotifyPage: (key) => kept.get(key),
    rememberSpotifyPage: (key, page) => kept.set(key, page),
    spotifyWebCatalog: async (kind, id, progress, known) => { asked.push({ kind, id, progress, known }); return read(progress); },
  });
  const request = { tab: "library", query: "", filter: "tracks", extraPage: 0, webCatalog: true, webLinked: true };
  const uris = (page) => Array.from(page?.value.tracks ?? [], (track) => track.uri);
  return { load: (onProgress) => loadSpotifyPage(request, () => true, onProgress), kept: () => uris(kept.get(spotifyPageKey(request))), asked, uris };
}

test("a list only partly read is kept for the next session, never shorter than before", async () => {
  let answer = { ...rows("a", "b", "c", "d") };
  const reading = libraryReading((progress) => { progress?.(rows("n")); return answer; });
  // A whole reading is kept as it is.
  await reading.load();
  assert.deepEqual(reading.kept(), ["a", "b", "c", "d"].map((id) => "spotify:track:" + id));
  // The next one stops after two rows: the page shows what was read, and the rows of the previous
  // reading stay after them for the next session.
  answer = { ...rows("n", "a"), incomplete: true };
  const steps = [];
  const page = await reading.load((part) => steps.push({ loading: part.loading, tracks: reading.uris(part) }));
  assert.equal(page.incomplete, true);
  assert.deepEqual(reading.uris(page), ["spotify:track:n", "spotify:track:a"]);
  assert.deepEqual(reading.kept(), ["n", "a", "b", "c", "d"].map((id) => "spotify:track:" + id));
  // The hidden page was told which tracks are already kept, and its steps reached the screen.
  assert.deepEqual(Array.from(reading.asked[1].known), ["a", "b", "c", "d"].map((id) => "spotify:track:" + id));
  assert.deepEqual(steps, [{ loading: true, tracks: ["spotify:track:n"] }]);
  // A reading that found nothing is asked once more, and never replaces the kept list.
  answer = { ...rows(), incomplete: true };
  const before = reading.asked.length;
  const empty = await reading.load();
  assert.equal(reading.asked.length, before + 2);
  assert.equal(empty.incomplete, true);
  assert.equal(reading.kept().length, 5);
  // A whole reading replaces it, even when it is shorter (tracks were removed).
  answer = { ...rows("x", "y") };
  await reading.load();
  assert.deepEqual(reading.kept(), ["spotify:track:x", "spotify:track:y"]);
});

test("an album's tracks show the album cover in the Music widget", () => {
  const file = source("./components/controlCenterMusicCatalog.ts");
  const code = between(file, "function trackItem(", "function localItem(") + between(file, "function groupPage(", "/** The collection as it was last read");
  const groupPage = runInNewContext(code + "\ngroupPage");
  const track = (id, cover) => ({ uri: "spotify:track:" + id, title: id, artist: "Artist", cover });
  const page = (detail, extra = {}) => ({ value: { tracks: [track("a"), track("b", "own")], albums: [{ kind: "album", id: "z", title: "Z" }], artists: [], playlists: [], detail }, more: false, partial: false, ...extra });
  const art = (result) => Array.from(result.items, (item) => item.art);
  // An album lists its tracks without pictures: each shows the album's cover, a track's own picture stays.
  assert.deepEqual(art(groupPage({ kind: "album", art: "card" }, page({ cover: "album" }))), ["album", "own"]);
  // Without a cover on the page, the one of the card that was opened.
  assert.deepEqual(art(groupPage({ kind: "album", art: "card" }, page(undefined))), ["card", "own"]);
  // A playlist's tracks keep their own pictures: the playlist's cover is not theirs.
  assert.deepEqual(art(groupPage({ kind: "playlist", art: "card" }, page({ cover: "playlist" }))), [undefined, "own"]);
  // Only an artist lists albums after the tracks, and a reading cut short is said to be so.
  assert.deepEqual(Array.from(groupPage({ kind: "artist" }, page(undefined)).items, (item) => item.kind), ["track", "track", "album"]);
  assert.equal(groupPage({ kind: "album" }, page(undefined, { incomplete: true })).incomplete, true);
  assert.ok(!groupPage({ kind: "album" }, page(undefined)).incomplete);
});

// What the Music widget decides to show for a list, run from the component's own lines.
function widgetState({ page, rows = [], zone = "list", current, source: from = "spotify", folderKey = "[]" }) {
  const file = source("./components/ControlCenterMusicLibrary.tsx");
  const line = (start) => { const at = file.indexOf(start); assert.notEqual(at, -1, start); return file.slice(at, file.indexOf("\n", at)); };
  const code = [line("const LOAD_FAILED ="), between(file, "const failed =", "useHints(hints"), line("const status =")].join("\n");
  return runInNewContext(stripTypeScriptTypes(code) + "\n({ failed, arriving, status, hints, message: LOAD_FAILED })",
    { page, rows, zone, current, source: from, folderKey, setAttempt() {} });
}

test("the Music widget tells loading, empty and failed apart", () => {
  const action = (state) => Array.from(state.hints, ([key, label]) => key + ":" + label);
  // Not read yet: nothing is said about the list.
  const unread = widgetState({ page: undefined });
  assert.deepEqual([unread.failed, unread.arriving, unread.status], [false, false, null]);
  // Rows still arriving: waited for, not called empty.
  const loading = widgetState({ page: { items: [], loading: true } });
  assert.deepEqual([loading.failed, loading.arriving], [false, true]);
  // Read and empty: said so, with nothing to try again.
  const empty = widgetState({ page: { items: [] } });
  assert.deepEqual([empty.failed, empty.arriving, empty.status], [false, false, "No music in this category"]);
  assert.deepEqual(action(empty), ["b:Back", "home:Close"]);
  // Failed: its own message, and A tries again.
  const failed = widgetState({ page: { items: [], message: unread.message } });
  assert.deepEqual([failed.failed, failed.arriving, failed.status], [true, false, unread.message]);
  assert.deepEqual(action(failed), ["a:Try again", "b:Back", "home:Close"]);
  // Another message (signed out, not connected) is shown, but is not a failure to retry.
  const signedOut = widgetState({ page: { items: [], message: "Not connected" } });
  assert.deepEqual([signedOut.failed, signedOut.status], [false, "Not connected"]);
  // With rows there is no status, and A acts on the row.
  const full = widgetState({ page: { items: [{}] }, rows: [{ kind: "track" }], current: { kind: "track" } });
  assert.deepEqual([full.failed, full.arriving, full.status], [false, false, null]);
  assert.deepEqual(action(full), ["a:Play music", "b:Back", "home:Close"]);
});

// A small cascade over the style sheets: which declarations win for one element, by the
// selectors that match it, their weight and their order. Enough for class, attribute, state,
// :is() and :not() selectors; a child combinator is taken as a descendant one.
function styleOf(sheets, chain) {
  const compact = (selector) => selector.trim().replace(/\(([^()]*)\)/g, (list) => list.replace(/\s+/g, ""));
  const matchesCompound = (compound, node) => {
    let rest = compound, ok = true;
    const take = (pattern, test) => { rest = rest.replace(pattern, (...found) => { ok &&= test(...found); return ""; }); };
    take(/:(is|not)\(([^()]*)\)/g, (_, name, list) => list.split(",").some((part) => matchesCompound(part, node)) === (name === "is"));
    take(/\[([\w-]+)(?:="([^"]*)")?\]/g, (_, name, value) => name in node.attrs && (value === undefined || node.attrs[name] === value));
    take(/\.([\w-]+)/g, (_, name) => node.classes.includes(name));
    take(/:([\w-]+)/g, (_, name) => node.states.includes(name));
    return ok && (rest === "" || rest === "*" || rest === node.tag);
  };
  const matches = (selector) => {
    if (/::|[+~]/.test(selector)) return false;
    const parts = compact(selector).replace(/\s*>\s*/g, " ").split(/\s+/);
    if (!matchesCompound(parts.pop(), chain.at(-1))) return false;
    let at = chain.length - 2;
    for (const part of parts.reverse()) {
      while (at >= 0 && !matchesCompound(part, chain[at])) at--;
      if (at-- < 0) return false;
    }
    return true;
  };
  const weight = (selector) => {
    let classes = 0, tags = 0;
    const rest = compact(selector).replace(/:(?:is|not)\(([^()]*)\)/g, (_, list) => {
      const [c, t] = list.split(",").map(weight).sort((a, b) => a[0] - b[0] || a[1] - b[1]).pop();
      classes += c; tags += t;
      return "";
    }).replace(/\[[^\]]*\]|\.[\w-]+|:[\w-]+/g, () => { classes++; return ""; });
    tags += rest.split(/[\s>]+/).filter((name) => name && name !== "*").length;
    return [classes, tags];
  };
  const won = new Map();
  let order = 0;
  for (const css of sheets) {
    for (const [, selectors, body] of css.replace(/\/\*[\s\S]*?\*\//g, "").matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
      for (const selector of selectors.split(/,(?![^()]*\))/).filter(matches)) {
        const [classes, tags] = weight(selector);
        const rank = [classes, tags, ++order];
        for (const declaration of body.split(";")) {
          const [name, ...value] = declaration.split(":");
          if (!value.length) continue;
          const held = won.get(name.trim());
          const differs = held ? rank.findIndex((part, index) => part !== held.rank[index]) : 0;
          if (!held || rank[differs] > held.rank[differs]) {
            won.set(name.trim(), { rank, value: value.join(":").trim() });
          }
        }
      }
    }
  }
  return Object.fromEntries([...won].map(([name, { value }]) => [name, value]));
}

test("the Library filters keep one size in every state", () => {
  const sheets = [source("./components/filter-ribbon.css"), source("./views/music-provider.css")];
  const sizing = ["padding", "border", "border-width", "margin", "font-size", "font-weight", "letter-spacing", "line-height", "width", "height", "min-width", "min-height"];
  const size = (classes, states, pointer) => {
    const style = styleOf(sheets, [
      { tag: "html", classes: [], states: [], attrs: pointer ? { "data-pointer-navigation": "" } : {} },
      { tag: "div", classes: ["music-provider-browse"], states: [], attrs: {} },
      { tag: "div", classes: ["filter-rail", "spotify-library-filters"], states: [], attrs: {} },
      { tag: "button", classes: ["filter", ...classes], states, attrs: {} },
    ]);
    return Object.fromEntries(sizing.map((name) => [name, style[name]]));
  };
  const resting = size([], [], false);
  // The filters' own rule decides their size, not the ribbon's small pills.
  assert.equal(resting.padding, ".5em 1em");
  assert.equal(resting["font-size"], "var(--music-library-pill-font)");
  for (const pointer of [false, true]) {
    for (const classes of [[], ["is-active"], ["is-focused"], ["is-active", "is-focused"]]) {
      for (const states of [[], ["hover"], ["focus-visible"]]) {
        assert.deepEqual(size(classes, states, pointer), resting, JSON.stringify({ classes, states, pointer }));
      }
    }
  }
  // The chosen filter is told apart by an outline drawn inside its own box.
  const chosen = styleOf(sheets, [
    { tag: "div", classes: ["filter-rail", "spotify-library-filters"], states: [], attrs: {} },
    { tag: "button", classes: ["filter", "is-active"], states: [], attrs: {} },
  ]);
  assert.match(chosen["box-shadow"], /^inset /);
});

// The counting of the hidden page's track list (spotify_web_catalog.js), run on lines drawn the
// way the web player draws them.
function pageCounting() {
  const script = source("../src-tauri/src/spotify_web_catalog.js");
  return runInNewContext(script.slice(script.indexOf("const hq ="), script.indexOf("if (library)")) + "\n({ entryOf, tally, account })");
}
const listLine = (place, { link, text = "" } = {}) => ({
  textContent: text,
  getAttribute: (name) => name === "aria-rowindex" ? String(place) : null,
  querySelector: (query) => link && query.includes("/" + link + "/") ? {} : null,
});

test("a repeated song, an episode and a local file are entries of the list, not rows missing", () => {
  const { entryOf, tally, account } = pageCounting();
  const lines = [
    listLine(1, { text: "# Title Album" }),
    listLine(2, { link: "track", text: "A" }), listLine(3, { link: "track", text: "B" }),
    listLine(4, { link: "track", text: "A" }), listLine(5, { link: "episode", text: "A podcast" }),
    listLine(6, { text: "My own file 3:35" }), listLine(7, { link: "track", text: "C" }),
  ];
  assert.deepEqual(lines.slice(1).map(entryOf), ["track", "track", "track", "episode", "unplayable", "track"]);
  const places = new Set();
  // The line without a link may still be loading: it is waited for, the others are counted.
  assert.equal(account(lines, places, false), 1);
  assert.deepEqual({ ...tally(6, places) }, { read: 5, missing: 6 });
  // The wait is over and it has a name: it is an entry that cannot be played, not a missing row.
  assert.equal(account(lines, places, true), 0);
  assert.deepEqual({ ...tally(6, places) }, { read: 6, missing: 0 });
  // Four tracks are shown for the six entries Spotify announces, and nothing is missing.
  assert.equal(account(lines, places, false), 0, "lines already counted are not waited for again");
});

test("a line that never loaded and a part never scrolled to stay missing", () => {
  const { entryOf, tally, account } = pageCounting();
  const lines = [listLine(2, { link: "track", text: "A" }), listLine(3, { text: "" }), listLine(4, { text: "3" })];
  assert.deepEqual(lines.map(entryOf), ["track", "loading", "loading"]);
  const places = new Set();
  assert.equal(account(lines, places, true), 2);
  // Places 3 and 4 were drawn empty, 5 to 9 were never drawn: the first one missing is 3.
  assert.deepEqual({ ...tally(8, places) }, { read: 1, missing: 3 });
  // A title written only in digits is still a name, told by the track's length next to it.
  assert.equal(entryOf(listLine(5, { text: "1979 4:25" })), "unplayable");
  assert.equal(entryOf(listLine(5, { text: "夜に駆ける" })), "unplayable");
});

test("playlist activity uses the playlist thumbnail regardless of the order of album layers", () => {
  const script = source("../src-tauri/src/spotify_web_catalog.js");
  const code = script.slice(script.indexOf("const hq ="), script.indexOf("if (library)"));
  const artwork = runInNewContext(code + "\nartwork");
  const image = (src) => ({ src, dataset: {}, closest: () => null });
  const a = "https://i.scdn.co/image/ab67616d0000b273abcdef";
  const b = "https://i.scdn.co/image/ab67616d0000b273012345";
  const playlist = "https://i.scdn.co/image/ab67706c0000da84123456";
  const card = (...images) => ({ querySelectorAll: () => images.map(image), querySelector: (q) => q === "img" ? image(images[0]) : null });
  assert.equal(artwork(card(a, b, playlist), "playlist"), playlist);
  assert.equal(artwork(card(b, playlist, a), "playlist"), playlist);
  assert.equal(artwork(card(playlist, a, b), "playlist"), playlist);
  assert.equal(artwork(card(a, b), "playlist"), undefined);
  assert.equal(artwork(card(a), "album"), a);
  const cover = runInNewContext(between(source("./spotifyCatalog.ts"), "export function playlistCover", "export function subscribeCardArt") + "\nplaylistCover");
  assert.equal(cover(a, playlist), playlist);
  assert.equal(cover(playlist, b), playlist);
});

test("playlist activity checks every inline background and rejects a stack of unknown layers", () => {
  const script = source("../src-tauri/src/spotify_web_catalog.js");
  const artwork = runInNewContext(script.slice(script.indexOf("const hq ="), script.indexOf("if (library)")) + "\nartwork");
  const album = "https://i.scdn.co/image/ab67616d0000b273012345";
  const playlist = "https://i.scdn.co/image/ab67706c0000da84123456";
  const card = (...images) => {
    const layers = images.map(src => ({ style: { backgroundImage: 'url("' + src + '")' } }));
    return { querySelectorAll: q => q === "img" ? [] : layers, querySelector: q => q === "img" ? null : layers[0] };
  };
  assert.equal(artwork(card(album, playlist), "playlist"), playlist);
  assert.equal(artwork(card(playlist, album), "playlist"), playlist);
  assert.equal(artwork(card("https://cdn/a", "https://cdn/b"), "playlist"), undefined);
  assert.equal(artwork(card(album, playlist), "album"), album);
});

test("an expired playlist banner cannot uncover the last album from a previous session", () => {
  const catalog = source("./spotifyCatalog.ts");
  const media = source("./views/MediaTab.tsx");
  const widget = source("./components/ControlCenterMusicLibrary.tsx");
  const id = "a".repeat(22), key = "playlist:" + id;
  const album = "https://i.scdn.co/image/ab67616d0000b273012345";
  const playlist = "https://i.scdn.co/image/ab67706c0000da84123456", banner = "https://cdn/banner";
  const card = { kind: "playlist", id, title: "Test", cover: album };
  const entries = {
    "aster.music.session.v1.spotify": { home: { page: { value: { sections: [{items:[card]}] } } } },
    "aster.music.cardart.v2.spotify": [[key, { square: playlist, banner, at: Date.now() }]],
  };
  const code = [
    between(catalog, "export const SPOTIFY_SESSION_KEY", "/** A whole Library list"),
    between(catalog, "export type CardArt", "/** The artists a Home card"),
    between(media, "function shelfCover(", "const SpotifyShelfCover"),
    between(widget, "function artOf(", "/** The address"),
  ].join("\n");
  const ui = runInNewContext(code + "\n({ rememberedSpotifyPage, shelfCover, artOf, spotifyHeroPictures })", {
    localStorage: { getItem: key => JSON.stringify(entries[key]), removeItem() {} },
    onProviderCatalogCleared() {}, providerCatalogCacheEnabled: () => true,
    spotifyFullImage: url => url ? [url] : [], spotifyLargeImage: url => url,
  });
  const previous = ui.rememberedSpotifyPage("home").value.sections[0].items[0];
  assert.equal(ui.shelfCover({ ...previous, id: key, remote: previous }), playlist);
  assert.equal(ui.artOf({ kind: "playlist", collection: previous, art: previous.cover }), playlist);
  assert.deepEqual([...ui.spotifyHeroPictures(previous).images], [banner, playlist]);
});

test("a playlist image obtained by ID can legitimately share the album CDN prefix", () => {
  const connect = source("./spotifyConnect.ts");
  const api = between(connect, "const urlId =", "function list<");
  const url = "https://i.scdn.co/image/ab67616d00001e02ff9ca10b55ce82ae553c8228";
  const card = runInNewContext(api + "\nprofileCollection", { spotifyBestImage: images => images[0].url })(
    { name: "Test", id: "p".repeat(22), images: [{ url }] }, "playlist");
  const cover = between(source("./spotifyCatalog.ts"), "export function playlistCover", "export function subscribeCardArt");
  const shelf = between(source("./views/MediaTab.tsx"), "function shelfCover(", "const SpotifyShelfCover");
  const widget = between(source("./components/ControlCenterMusicLibrary.tsx"), "function artOf(", "/** The address");
  const ui = runInNewContext(cover + shelf + widget + "\n({ shelfCover, artOf })", { spotifyCardPictures: () => undefined });
  assert.equal(ui.shelfCover({ ...card, remote: card }), url);
  assert.equal(ui.artOf({ kind: "playlist", collection: card, art: url }), url);
  assert.equal(ui.shelfCover({ kind: "playlist", cover: url, remote: {} }), undefined);
});

test("the playlist thumbnail resolved by ID survives a new session in both Recent locations", async () => {
  const { spotifyWebCatalog, calls } = webCatalog();
  const home = spotifyWebCatalog("home");
  await flush();
  const cover = "https://i.scdn.co/image/ab67616d00001e02ff9ca10b55ce82ae553c8228";
  const item = { id: "p".repeat(22), kind: "playlist", title: "Test", cover };
  calls[0].resolve({ ...rows(), playlists: [{ ...item }], sections: [{ id: "Recent", items: [{ ...item }] }] });
  const saved = JSON.parse(JSON.stringify(await home));
  const code = between(source("./spotifyCatalog.ts"), "export function playlistCover", "export function subscribeCardArt")
    + between(source("./views/MediaTab.tsx"), "function shelfCover(", "const SpotifyShelfCover");
  const shelfCover = runInNewContext(code + "\nshelfCover", { spotifyCardPictures: () => undefined });
  for (const card of [saved.playlists[0], saved.sections[0].items[0]]) {
    assert.equal(shelfCover({ ...card, remote: card }), cover);
  }
});

test("switching Spotify accounts discards delayed rows, even during a new reading of the same list", async () => {
  const { spotifyWebCatalog, calls, progress, clear } = webCatalog();
  const oldRows = [], newRows = [];
  const first = spotifyWebCatalog("library", "tracks", data => oldRows.push(data));
  await flush();
  const previous = rows("a");
  progress(previous);
  clear();
  const second = spotifyWebCatalog("library", "tracks", data => newRows.push(data));
  await flush();
  progress(rows("a", "b"), 0);
  const current = rows("c");
  progress(current, 1);
  calls[0].resolve(previous);
  calls[1].resolve(current);
  const [old, fresh] = await Promise.allSettled([first, second]);
  assert.deepEqual(oldRows, [previous]);
  assert.deepEqual(newRows, [current]);
  assert.equal(old.status, "rejected");
  assert.equal(fresh.value, current);
});

function profileReading(browse, wait) {
  const api = between(source("./spotifyConnect.ts"), "const urlId =", "// Match the receiver's queue bound");
  const catalog = between(source("./spotifyCatalog.ts"), "const itemKey =", "/** The saved tracks read from the top");
  return runInNewContext(api + catalog + "\n({ profileLibrary, loadSpotifyPage })", {
    browse, window: { setTimeout: wait }, spotifyPageKey: () => "qa", spotifyBestImage: () => undefined,
    rememberSpotifyPage() { throw new Error("An incomplete page must not replace the previous one"); },
  });
}
const item = (n) => ({ id: String(n).padStart(22, "0"), name: "Song " + n });
const nextPage = (offset) => "https://api.spotify.com/v1/me/tracks?offset=" + offset + "&limit=50";

test("saved tracks continue through a filtered page but stop on a repeated offset", async () => {
  const offsets = [];
  const { profileLibrary } = profileReading(async (_kind, { offset }) => {
    offsets.push(offset);
    if (offset === 0) return { offset, limit: 50, next: nextPage(50), items: [null, { track: null }] };
    return { offset: 50, limit: 50, next: nextPage(100), items: [{ track: item(1) }] };
  });
  const result = await profileLibrary("tracks", () => offsets.length < 5, () => {});
  assert.deepEqual(offsets, [0, 50, 100]);
  assert.equal(result.items.length, 1);
  assert.equal(result.complete, false);
  assert.equal(result.failed, true);
});

test("a repeated artist cursor ends the reading as incomplete", async () => {
  let calls = 0;
  const { profileLibrary } = profileReading(async () => {
    const artist = item(++calls % 2);
    return { artists: { items: [artist], next: "next", cursors: { after: artist.id } } };
  });
  const result = await profileLibrary("artists", () => calls < 5, () => {});
  assert.equal(calls, 3);
  assert.equal(result.items.length, 2);
  assert.equal(result.complete, false);
  assert.equal(result.failed, true);
});

test("leaving the profile while rate limited cancels the retry", async () => {
  let calls = 0;
  let active = true;
  const { profileLibrary } = profileReading(async () => {
    calls++;
    throw new Error("spotify-profile-rate");
  }, (resolve) => { active = false; resolve(); });
  const result = await profileLibrary("tracks", () => active, () => {});
  assert.equal(calls, 1);
  assert.equal(result.complete, false);
});

test("a playlist accepts a repeated song on a new page, never a repeated page", async () => {
  const offsets = [];
  const { loadSpotifyPage } = profileReading(async (_kind, { offset = 0 }) => {
    offsets.push(offset);
    const position = Math.min(offset, 50);
    return { offset: position, limit: 50, next: nextPage(position + 50), items: [{ item: item(1) }] };
  });
  const page = await loadSpotifyPage({
    tab: "library", group: { kind: "playlist", remote: { kind: "playlist", id: item(2).id } }, extraPage: 5,
  });
  assert.deepEqual(offsets, [0, 50, 100]);
  assert.equal(page.value.tracks.length, 2);
  assert.equal(page.incomplete, true);
  assert.equal(page.more, false);
});

test("without storage only overlapping requests share progress, including a failed reading", async () => {
  const { spotifyWebCatalog, calls, handlers, webReadings, progress } = webCatalog({ cache: false });
  const page = [], widget = [];
  const read = target => spotifyWebCatalog("library", "tracks", value => target.push(value));
  const first = read(page);
  await flush();
  const partial = rows("a");
  progress(partial);
  const second = read(widget);
  await flush();
  assert.equal(calls.length, 1);
  calls[0].reject(new Error("network"));
  const outcomes = await Promise.allSettled([first, second]);
  assert.ok(outcomes.every(result => result.status === "rejected"));
  assert.equal(handlers.length, 0);
  assert.equal(webReadings.size, 0);
  const retry = read(widget);
  await flush();
  const fresh = rows("b");
  progress(partial, 0);
  progress(fresh, 1);
  calls[1].resolve(fresh);
  assert.equal(await retry, fresh);
  assert.deepEqual(page, [partial]);
  assert.deepEqual(widget, [partial, fresh]);
  assert.equal(handlers.length, 0);
  assert.equal(webReadings.size, 0);
  const next = read(page);
  await flush();
  assert.equal(calls.length, 3);
  calls[2].resolve(fresh);
  await next;
});

test("the old reading cannot remove a new account's listeners as it finishes", async () => {
  const { spotifyWebCatalog, calls, handlers, webReadings, progress, clear } = webCatalog({ cache: false });
  const old = spotifyWebCatalog("library", "tracks");
  await flush();
  clear();
  const current = spotifyWebCatalog("library", "tracks");
  await flush();
  calls[0].resolve(rows("old"));
  await assert.rejects(old, /Spotify session changed/);
  assert.equal(handlers.length, 1);
  const updates = [];
  const second = spotifyWebCatalog("library", "tracks", data => updates.push(data));
  await flush();
  assert.equal(calls.length, 2);
  const fresh = rows("new");
  progress(fresh, 1);
  calls[1].resolve(fresh);
  await Promise.all([current, second]);
  assert.deepEqual(updates, [fresh]);
  assert.equal(handlers.length, 0);
  assert.equal(webReadings.size, 0);
});
