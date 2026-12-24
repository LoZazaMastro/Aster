import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { runInNewContext } from "node:vm";
import test from "node:test";

const connect = readFileSync(new URL("./spotifyConnect.ts", import.meta.url), "utf8");
const playing = readFileSync(new URL("./spotifyNowPlaying.ts", import.meta.url), "utf8");
const bridge = readFileSync(new URL("./asterApi.ts", import.meta.url), "utf8");
const transport = bridge.slice(bridge.indexOf("export async function mediaSession("), bridge.indexOf("export const reviewArtworkChoices"));
const replyDeadline = connect.slice(connect.indexOf("function playbackReply<"), connect.indexOf("function receiverStatus("));
const selection = replyDeadline + connect.slice(connect.indexOf("function spotifySelection("), connect.indexOf("/** Per card"));
const source = stripTypeScriptTypes([playing.slice(playing.indexOf("type Announced")), selection, transport].join("\n").replace(/^export /gm, ""));
const track = n => ({ title: "Test " + n, artist: "A", uri: "spotify:track:" + String(n).padStart(22, "0") });

function receiver(reply = () => Promise.resolve(), read, prepare = () => ({ state: "connected" })) {
  const diagnostics = [];
  const calls = [];
  const timers = new Map();
  let preparations = 0;
  let time = 0;
  const api = runInNewContext(source + `
    ;({ playSpotifySelection, spotifySelection, reconcileSpotifySession, lastSpotifySession, mediaSession })
  `, {
    isTauri: true,
    api: { log: (level, message) => diagnostics.push([level, message]) },
    Date: { now: () => time },
    window: {
      setTimeout(fn, ms) { timers.set(fn, time + ms); return fn; },
      clearTimeout(fn) { timers.delete(fn); },
    },
    spotifyLargeImage: url => url,
    prepareSpotifyPlayback: async () => prepare(++preparations),
    invoke: (command, args) => {
      if (read && command !== "spotify_connect_play_catalog") return read(command, args);
      assert.equal(command, "spotify_connect_play_catalog");
      calls.push(args);
      return reply(calls.length);
    },
  });
  function advance(ms) {
    time += ms;
    for (const [fn, at] of timers) if (at <= time) { timers.delete(fn); fn(); }
  }
  return { ...api, calls, diagnostics, preparations: () => preparations, advance, timers };
}

test("a missing Play reply expires after the native deadline without retrying or canceling a later choice", async () => {
  const first = track(1), next = track(2);
  const replies = [];
  const app = receiver(() => new Promise(resolve => replies.push(resolve)));
  const expired = assert.rejects(app.playSpotifySelection([first], first), error => error === "playback-timeout");
  await new Promise(resolve => setImmediate(resolve));
  app.advance(20_000);
  assert.equal(app.reconcileSpotifySession(null).uri, first.uri);
  app.advance(100_000);
  await expired;
  assert.equal(app.lastSpotifySession(), null);
  assert.equal(app.calls.length, 1);
  const playing = app.playSpotifySelection([next], next);
  await new Promise(resolve => setImmediate(resolve));
  replies[0]();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(app.reconcileSpotifySession({ ...first, playing: true }).uri, next.uri);
  replies[1]();
  await playing;
  assert.equal(app.timers.size, 0);
  assert.equal(app.calls.length, 2);
  assert.deepEqual(app.diagnostics, [["warn", "Spotify Connect: Play reply timeout after 28000 ms"]]);
});

test("receiver status only propagates known reasons, including after a reconnect", async () => {
  const selected = track(8);
  for (const reason of ["premium-required", "authentication", "audio-output", "network-permission",
      "credential-storage", "connection-timeout", "disconnected", "discovery", "pairing-timeout"]) {
    const app = receiver(undefined, undefined, () => ({ state: "error", error: reason }));
    await assert.rejects(app.playSpotifySelection([selected], selected), { message: reason });
    assert.equal(app.calls.length, 0);
    assert.deepEqual(app.diagnostics, [["info", "Spotify Connect: selection blocked by " + reason]]);
  }
  for (const error of [selected.uri, "__proto__", "authentication\nprivate", ["authentication"]]) {
    const app = receiver(undefined, undefined, () => ({ state: "error", error }));
    await assert.rejects(app.playSpotifySelection([selected], selected), /spotify-receiver-unavailable/);
    assert.deepEqual(app.diagnostics, []);
  }
  const retry = receiver(() => Promise.reject("disconnected"), undefined,
    n => n === 1 ? { state: "connected" } : { state: "error", error: "authentication" });
  await assert.rejects(retry.playSpotifySelection([selected], selected), /authentication/);
  assert.equal(retry.calls.length, 1);
});

test("a native timeout is not a lost Play reply and a replaced request stays quiet", async () => {
  const app = receiver(n => n === 1 ? Promise.reject("playback-timeout") : n === 2 ? new Promise(() => {}) : Promise.resolve());
  await assert.rejects(app.playSpotifySelection([track(1)], track(1)), error => error === "playback-timeout");
  const old = app.playSpotifySelection([track(2)], track(2));
  await new Promise(resolve => setImmediate(resolve));
  await app.playSpotifySelection([track(3)], track(3));
  app.advance(30_000);
  await old;
  assert.deepEqual(app.diagnostics, []);
  const missing = receiver(undefined, undefined, () => null);
  await assert.rejects(missing.playSpotifySelection([track(4)], track(4)), /spotify-receiver-unavailable/);
  assert.deepEqual(missing.diagnostics, [["warn", "Spotify Connect: receiver status unavailable"]]);
});

test("large libraries preserve the selected duplicate and skip malformed neighbors", () => {
  const { spotifySelection } = receiver();
  const chosen = track(7);
  const items = Array.from({ length: 12_500 }, (_, i) => track(i));
  items.splice(12_000, 0, { uri: "spotify:local:unknown" }, chosen, { uri: "spotify:episode:test" });
  const result = spotifySelection(items, chosen);
  assert.equal(result.uris.length, 10_000);
  assert.equal(result.uris[result.startIndex], chosen.uri);
  assert.equal(result.uris[result.startIndex - 1], track(11_999).uri);
  assert.equal(result.uris[result.startIndex + 1], track(12_000).uri);
  assert.throws(() => spotifySelection(items, items[12_000]), /spotify-selection/);
});

test("Play during a Connect load cannot toggle the selection into LoadingPause", async () => {
  const chosen = track(9);
  const calls = [];
  let start, current = null, startPlaying = true;
  const app = receiver(() => new Promise(resolve => { start = resolve; }), async (name, { action }) => {
    assert.equal(name, "spotify_connect_media");
    calls.push(action);
    // Spirc handles PlayPause on LoadingPlay by pausing the pending load.
    if (action === "toggle") startPlaying = !startPlaying;
    return current;
  });
  const pending = app.playSpotifySelection([chosen], chosen);
  await new Promise(resolve => setImmediate(resolve));
  for (const action of ["toggle", "play", "toggle"]) {
    const loading = await app.mediaSession(action, false, "spotifyConnect");
    assert.equal(loading.playing, false);
    assert.equal(loading.elapsed, 0);
    assert.equal(startPlaying, true);
  }
  start();
  await pending;
  current = { ...chosen, playing: true, elapsed: 1 };
  // The button still shows Play until the first matching report reaches it.
  const playing = await app.mediaSession("toggle", false, "spotifyConnect");
  assert.equal(playing.playing, true);
  assert.deepEqual(calls, [null, null, null, null]);
  const paused = await app.mediaSession("toggle", false, "spotifyConnect");
  assert.equal(paused.playing, false);
  assert.equal(calls.at(-1), "toggle");
});

test("a pending Connect selection leaves explicit pause, skip and other players alone", async () => {
  const chosen = track(4);
  const calls = [];
  let reject;
  const app = receiver(() => new Promise((_, no) => { reject = no; }), async (name, args) => {
    calls.push([name, args.action ?? args.change?.action]);
    return null;
  });
  const pending = app.playSpotifySelection([chosen], chosen);
  await new Promise(resolve => setImmediate(resolve));
  await app.mediaSession("pause", false, "spotifyConnect");
  await app.mediaSession("next", false, "spotifyConnect");
  await app.mediaSession("toggle", false, "spotifyDesktop");
  await app.mediaSession("toggle", false, "youtubeMusic");
  reject("superseded");
  await pending;
  await app.mediaSession("toggle", false, "spotifyConnect");
  assert.deepEqual(calls, [
    ["spotify_connect_media", "pause"], ["spotify_connect_media", "next"],
    ["aster_media_session", "toggle"], ["youtube_music_player", "toggle"],
    ["spotify_connect_media", "toggle"],
  ]);
});

test("a disconnected receiver gets one fresh preparation and exactly one retry", async () => {
  for (const recovered of [true, false]) {
    const app = receiver(count => recovered && count === 2 ? Promise.resolve() : Promise.reject("disconnected"));
    const chosen = track(3);
    const playback = app.playSpotifySelection([chosen], chosen);
    if (recovered) await playback;
    else await assert.rejects(playback, error => error === "disconnected");
    assert.equal(app.preparations(), 2);
    assert.equal(app.calls.length, 2);
    assert.deepEqual(app.calls[0], app.calls[1]);
  }
});

test("a load displays its artwork without simulating progress or retrying a rejected track", async () => {
  let fail;
  const app = receiver(() => new Promise((_, reject) => { fail = reject; }));
  const chosen = { ...track(3), cover: "art" };
  const pending = app.playSpotifySelection([chosen], chosen);
  await new Promise(resolve => setImmediate(resolve));
  app.advance(5000);
  const current = app.reconcileSpotifySession(null);
  assert.equal(current.cover, "art");
  assert.equal(current.playing, false);
  assert.equal(current.elapsed, 0);
  fail("track-unavailable");
  await assert.rejects(pending, error => error === "track-unavailable");
  assert.equal(app.calls.length, 1);
  assert.equal(app.lastSpotifySession(), null);
});

test("a previous failure cannot withdraw a new selection or make it reconnect", async () => {
  let fail;
  const app = receiver(count => count === 1 ? new Promise((_, reject) => { fail = reject; }) : Promise.resolve());
  const first = track(1), second = track(2);
  const pending = app.playSpotifySelection([first], first);
  await new Promise(resolve => setImmediate(resolve));
  await app.playSpotifySelection([second], second);
  fail("disconnected");
  await pending;
  assert.equal(app.calls.length, 2);
  assert.equal(app.lastSpotifySession().title, second.title);
  assert.equal(app.reconcileSpotifySession({ ...second, playing: true, elapsed: 2 }).elapsed, 2);
});

test("a slow native start keeps the chosen album until the matching request succeeds", async () => {
  let start;
  const app = receiver(() => new Promise(resolve => { start = resolve; }));
  const selected = { ...track(4), album: "Selected", cover: "art" };
  const pending = app.playSpotifySelection([track(3), selected], selected);
  await new Promise(resolve => setImmediate(resolve));
  const old = { ...track(3), playing: true, elapsed: 73 };
  app.advance(18_000);
  assert.equal(app.reconcileSpotifySession(old).uri, selected.uri);
  assert.equal(app.reconcileSpotifySession({ ...selected, playing: true, elapsed: 73 }).elapsed, 0);
  start();
  await pending;
  app.advance(250);
  assert.equal(app.reconcileSpotifySession(old).elapsed, 0);
  const current = app.reconcileSpotifySession({ ...selected, cover: null, playing: true, elapsed: 1 });
  assert.equal(current.elapsed, 1);
  assert.equal(current.cover, "art");
});

test("different recordings cannot confirm a failed selection or inherit its artwork", async () => {
  let reject;
  const app = receiver(() => new Promise((_, no) => { reject = no; }));
  const selected = { ...track(4), album: "New", cover: "new-art" };
  const pending = app.playSpotifySelection([selected], selected);
  await new Promise(resolve => setImmediate(resolve));
  const old = { ...selected, uri: track(8).uri, album: "Old", playing: true, elapsed: 73, cover: null };
  assert.equal(app.reconcileSpotifySession(old).elapsed, 0);
  reject("track-unavailable");
  await assert.rejects(pending, error => error === "track-unavailable");
  assert.equal(app.lastSpotifySession(), null);
  assert.equal(app.reconcileSpotifySession(old).cover, null);
});

test("a matching URI allows localized metadata, missing URIs require a compatible album", async () => {
  const selected = { ...track(4), album: "New", cover: "art" };
  const app = receiver();
  await app.playSpotifySelection([selected], selected);
  const reported = { ...selected, playing: true, elapsed: 1, cover: null };
  assert.equal(app.reconcileSpotifySession({ ...reported, uri: track(8).uri }).elapsed, 0);
  assert.equal(app.reconcileSpotifySession({ ...reported, title: "Localized" }).cover, "art");
  assert.equal(app.reconcileSpotifySession({ ...reported, uri: track(8).uri }).cover, null);
  await app.playSpotifySelection([selected], selected);
  const legacy = { ...reported, uri: undefined };
  assert.equal(app.reconcileSpotifySession({ ...legacy, album: "Old" }).elapsed, 0);
  assert.equal(app.reconcileSpotifySession({ ...legacy, album: undefined }).elapsed, 1);
  assert.equal(app.reconcileSpotifySession(legacy).cover, "art");
  assert.equal(app.reconcileSpotifySession({ ...legacy, album: "Old" }).cover, null);
});

test("late success for the previous request cannot confirm the new choice", async () => {
  const responses = [];
  const app = receiver(() => new Promise(resolve => responses.push(resolve)));
  const selected = track(6);
  const first = app.playSpotifySelection([selected], selected);
  await new Promise(resolve => setImmediate(resolve));
  const second = app.playSpotifySelection([selected], selected);
  await new Promise(resolve => setImmediate(resolve));
  responses[0]();
  await first;
  const report = { ...selected, playing: true, elapsed: 42 };
  assert.equal(app.reconcileSpotifySession(report).elapsed, 0);
  responses[1]();
  await second;
  assert.equal(app.reconcileSpotifySession({ ...report, elapsed: 1 }).elapsed, 1);
});

test("artwork and playback clocks distinguish album versions and stable Spotify URIs", () => {
  const file = readFileSync(new URL("./nowPlaying.ts", import.meta.url), "utf8");
  const key = file.slice(file.indexOf("function mediaTrackKey("), file.indexOf("/** Covers and tints"));
  const identify = runInNewContext(stripTypeScriptTypes(key) + "\nmediaTrackKey");
  const selected = { ...track(4), app: "Spotify Connect", album: "Selected" };
  assert.notEqual(identify(selected), identify({ ...selected, uri: track(8).uri }));
  assert.equal(identify(selected), identify({ ...selected, title: "Localized" }));
  const legacy = { ...selected, uri: undefined };
  assert.notEqual(identify(legacy), identify({ ...legacy, album: "Other release" }));
});

test("album, saved songs and playlist rows keep the selected occurrence through the widget", async () => {
  const file = readFileSync(new URL("./components/controlCenterMusicCatalog.ts", import.meta.url), "utf8");
  const picker = file.slice(file.indexOf("async function playMusicItem("), file.indexOf("/** Plays these tracks"));
  const parse = connect.slice(connect.indexOf("const urlId ="), connect.indexOf("const collections ="));
  const { trackRows } = runInNewContext(stripTypeScriptTypes(parse) + "\n({ trackRows })", { spotifyBestImage: () => undefined });
  const item = n => ({ id: track(n).uri.slice(-22), name: track(n).title, type: "track" });
  const album = { id: item(9).id, name: "Album" };
  const ordered = [item(1), item(2), item(1), item(3)];
  const pages = [
    trackRows({ items: ordered }, album),
    trackRows({ items: ordered.map(track => ({ track, added_at: "2026-01-01" })) }),
    trackRows({ items: [{ item: null }, { item: { ...item(5), is_local: true } }, ...ordered.map(item => ({ item }))] }),
  ];
  assert.equal(pages[0][2].album, album.name);
  assert.equal(pages[1][2].addedAt, "2026-01-01");
  for (const page of pages) {
    const app = receiver();
    const play = runInNewContext(stripTypeScriptTypes(picker) + "\nplayMusicItem", { playSpotifySelection: app.playSpotifySelection });
    const rows = page.map(spotify => ({ kind: "track", spotify }));
    await play(rows[2], rows);
    assert.deepEqual([...app.calls[0].uris], [1, 2, 1, 3].map(n => track(n).uri));
    assert.equal(app.calls[0].startIndex, 2);
  }
});

// The native task marks the grant complete only after Connect has registered.
function firstConsent(status, disconnect = () => ({ state: "idle" }), connected = false) {
  const part = connect.slice(connect.indexOf("export const spotifyWebStatus"), connect.indexOf("export const spotifyConnectRecent"));
  const body = stripTypeScriptTypes([playing.slice(playing.indexOf("type Announced")), part,
    connect.slice(connect.indexOf("function spotifySelection("), connect.indexOf("/** Per card"))].join("\n").replace(/^export /gm, ""));
  let now = 0, ready = connected;
  const calls = [], timers = new Map();
  const api = runInNewContext(body + "\n;({playSpotifySelection, disconnectSpotifyConnect, lastSpotifySession, reconcileSpotifySession})", {
    isTauri: true, api: { log() {} }, performance: { now: () => now },
    window: {
      setTimeout(fn, delay) { timers.set(fn, now + delay); return fn; },
      clearTimeout(fn) { timers.delete(fn); },
    },
    spotifyLargeImage: url => url, setMusicLink(_, value) { calls.push(value ? "link" : "unlink"); }, clearProviderCatalogCache() {},
    observeMusicLink: (_, reply) => reply,
    spotifyProfileStatus: async () => {
      const grant = await status();
      ready = !grant.pending && !grant.error;
      return grant;
    },
    invoke: async command => {
      calls.push(command);
      if (command === "spotify_connect_prepare") return { state: connected ? "connected" : "idle", saved: connected };
      if (command === "spotify_connect_status") return { state: ready ? "connected" : "connecting" };
      if (command === "spotify_web_status") return ready;
      if (command === "spotify_connect_disconnect") return disconnect();
      assert.ok(["spotify_profile_link", "spotify_connect_play_catalog"].includes(command));
    },
  });
  const advance = async ms => {
    now += ms;
    for (const [fn, at] of timers) if (at <= now) { timers.delete(fn); fn(); }
    await new Promise(resolve => setImmediate(resolve));
  };
  return { ...api, calls, advance };
}

test("first Play observes registration after the final grant, never an earlier connecting snapshot", async () => {
  const app = firstConsent(() => ({ pending: false }));
  const selected = { ...track(4), cover: "art" };
  await app.playSpotifySelection([selected], selected, true);
  assert.equal(app.calls.filter(name => name === "spotify_connect_play_catalog").length, 1);
  assert.equal(app.reconcileSpotifySession({ ...selected, playing: true, cover: null }).cover, "art");
});

test("first Play cannot outlive a lost authorization reply or affect the next request", async () => {
  let release, result;
  const app = firstConsent(() => release ? { pending: false } : new Promise(resolve => { release = resolve; }));
  const selected = track(1);
  const request = app.playSpotifySelection([selected], selected, true).then(() => { result = "played"; }, () => { result = "failed"; });
  await app.advance(0);
  await app.advance(300_000);
  assert.equal(result, "failed");
  await request;
  assert.ok(!app.calls.includes("spotify_connect_play_catalog"));
  await app.playSpotifySelection([track(2)], track(2), true);
  release({ pending: false });
  await app.advance(0);
  assert.equal(app.calls.filter(name => name === "spotify_connect_play_catalog").length, 1);
  assert.equal(app.lastSpotifySession().uri, track(2).uri);
});

test("a rejected first grant never sends Play", async () => {
  const app = firstConsent(() => ({ pending: false, error: "premium-required" }));
  await assert.rejects(app.playSpotifySelection([track(1)], track(1), true), /premium-required/);
  assert.ok(!app.calls.includes("spotify_connect_play_catalog"));
});

test("transfer or track change ends optimism for the previous Play", async () => {
  const old = { ...track(1), playing: false };
  for (const transfer of [false, true]) {
    const app = receiver(undefined, async () => old);
    app.reconcileSpotifySession(old);
    assert.equal((await app.mediaSession("play", false, "spotifyConnect")).playing, true);
    if (transfer) assert.equal(app.reconcileSpotifySession(null), null);
    const paused = { ...track(transfer ? 1 : 2), playing: false };
    assert.equal(app.reconcileSpotifySession(paused).playing, false, transfer ? "transfer" : "different track");
  }
});

test("a successful disconnect clears a confirmed session and its artwork", async () => {
  const app = firstConsent(() => ({ pending: false }));
  const selected = { ...track(2), cover: "old-art" };
  app.reconcileSpotifySession({ ...selected, playing: true });
  await app.disconnectSpotifyConnect();
  assert.equal(app.lastSpotifySession(), null);
  await app.playSpotifySelection([selected], selected, true);
  const report = { ...selected, playing: true, cover: null };
  assert.equal(app.reconcileSpotifySession(report).cover, "old-art");
  await app.disconnectSpotifyConnect();
  assert.equal(app.reconcileSpotifySession(report).cover, null);
});

test("a delayed disconnect cannot erase a newer session and a failed disconnect preserves playback", async () => {
  let release;
  const app = firstConsent(() => ({ pending: false }), () => new Promise(resolve => { release = resolve; }), true);
  const disconnect = app.disconnectSpotifyConnect();
  const next = { ...track(3), playing: true };
  app.reconcileSpotifySession(next);
  await app.playSpotifySelection([next], next, true);
  app.reconcileSpotifySession(next);
  release({ state: "idle" });
  await disconnect;
  assert.equal(app.lastSpotifySession().uri, next.uri);
  assert.ok(!app.calls.includes("unlink"));
  const failure = firstConsent(() => ({}), () => Promise.reject("credential-storage"));
  failure.reconcileSpotifySession(next);
  await assert.rejects(failure.disconnectSpotifyConnect(), error => error === "credential-storage");
  assert.equal(failure.lastSpotifySession().uri, next.uri);
});

test("authorization allows native callback and registration time, sharing a single consent", async () => {
  let pending = true;
  const app = firstConsent(() => ({ pending }));
  const first = app.playSpotifySelection([track(1)], track(1), true);
  await app.advance(0);
  const second = app.playSpotifySelection([track(2)], track(2), true);
  await app.advance(0);
  await app.advance(179_000);
  assert.ok(!app.calls.includes("spotify_connect_play_catalog"));
  pending = false;
  await app.advance(60_000);
  await Promise.all([first, second]);
  assert.equal(app.calls.filter(name => name === "spotify_profile_link").length, 1);
  assert.equal(app.calls.filter(name => name === "spotify_connect_play_catalog").length, 1);
  assert.equal(app.lastSpotifySession().uri, track(2).uri);
});

test("a grant stuck in pending cannot hold the next Play forever", async () => {
  const app = firstConsent(() => ({ pending: true }));
  let waiting = true;
  const request = app.playSpotifySelection([track(1)], track(1), true).catch(() => { waiting = false; });
  await app.advance(0);
  await app.advance(300_000);
  assert.equal(waiting, false);
  await request;
  assert.ok(!app.calls.includes("spotify_connect_play_catalog"));
});
