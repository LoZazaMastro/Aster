// Steam friends widget: library match, ordering of faces, and when Steam is asked.
// node --experimental-strip-types --test src/steamFriendsModel.test.mjs
import assert from "node:assert/strict";
import test from "node:test";
import { createFriendsFeed, friendViews, libraryGame, onlineFaces, readSavedFriends, savedFriendsText } from "./steamFriendsModel.ts";

const games = [
  { id: "steam:1145350", name: "Hades II", source: "steam", sourceId: "1145350" },
  { id: "steam:20", name: "Hidden", source: "steam", sourceId: "20", hidden: true },
  { id: "xbox:1145350", name: "Not Steam", source: "xbox", sourceId: "1145350" },
];

test("a friend's game opens only a visible Steam game of this library", () => {
  assert.equal(libraryGame(games, 1145350)?.id, "steam:1145350");
  assert.equal(libraryGame(games, 20), undefined);
  assert.equal(libraryGame(games, 570), undefined);
  assert.equal(libraryGame(games, null), undefined);
  const [inLibrary, elsewhere, shortcut, offline] = friendViews([
    { key: "a", name: "A", status: "online", appid: 1145350 },
    { key: "b", name: "B", status: "online", appid: 570 },
    { key: "c", name: "C", status: "idle", game: "Indie" },
    { key: "d", name: "D", status: "offline", appid: 1145350 },
  ], games);
  assert.deepEqual([inLibrary.playing, inLibrary.libraryId, inLibrary.title], [true, "steam:1145350", "Hades II"]);
  assert.deepEqual([elsewhere.playing, elsewhere.libraryId, elsewhere.title], [true, undefined, ""]);
  assert.deepEqual([shortcut.playing, shortcut.title], [true, "Indie"]);
  assert.deepEqual([offline.playing, offline.libraryId, offline.title], [false, undefined, ""]);
});

test("the public game title is a fallback and never links to a hidden game", () => {
  const friend = { key: "a", status: "online", name: "A", game: "From presence" };
  const views = friendViews([1145350, 570, 20].map(appid => ({ ...friend, appid })), games);
  assert.deepEqual(views.map(view => [view.title, view.libraryId]), [
    ["Hades II", "steam:1145350"], ["From presence", undefined], ["", undefined],
  ]);
});

test("the preview never shows offline friends and keeps the backend's order", () => {
  const views = friendViews(Array.from({ length: 20 }, (_, i) => ({ key: String(i), name: "F" + i, status: i % 3 ? "online" : "offline" })), []);
  const faces = onlineFaces(views);
  assert.equal(faces.length, 12);
  assert.ok(faces.every(face => face.status !== "offline"));
  assert.deepEqual(faces.slice(0, 3).map(face => face.key), ["1", "2", "4"]);
});

function harness(reads) {
  const clock = { now: 0 };
  const context = { account: { id: 1 }, connected: true, calls: 0 };
  const feed = createFriendsFeed({
    read: () => { context.calls++; const next = reads.shift(); return typeof next === "function" ? next() : Promise.resolve(next); },
    account: () => context.account,
    connected: () => context.connected,
    now: () => clock.now,
  });
  return { feed, clock, context };
}
const settle = () => new Promise(resolve => setImmediate(resolve));

test("Steam is asked only while a view is on screen, at most once a minute", async () => {
  const { feed, clock, context } = harness([[{ key: "a", name: "A", status: "online" }], [], []]);
  await feed.refresh();
  assert.equal(context.calls, 0, "no view, no read");
  let shown = false;
  const stop = feed.show(() => shown);
  await settle();
  assert.equal(context.calls, 0, "a hidden document reads nothing");
  shown = true;
  await feed.refresh();
  assert.equal(context.calls, 1);
  assert.equal(feed.get().friends.length, 1);
  clock.now = 59_000;
  await feed.refresh();
  assert.equal(context.calls, 1, "within a minute");
  clock.now = 61_000;
  await feed.refresh();
  assert.equal(context.calls, 2);
  context.connected = false;
  clock.now = 200_000;
  await feed.refresh();
  assert.equal(context.calls, 2, "signed out: no read");
  stop();
  assert.equal(feed.get().friends.length, 0, "the list stays for the next view");
  context.connected = true;
  feed.show(() => true);
  await settle();
  assert.equal(context.calls, 3, "a list older than a minute is read again when shown");
});

test("a view unmounted and mounted again at once still gets its list", async () => {
  let finish;
  const { feed, context } = harness([() => new Promise(resolve => { finish = resolve; })]);
  const stop = feed.show(() => true);
  stop();
  feed.show(() => true);
  await settle();
  assert.equal(context.calls, 1, "one read, not two");
  finish([{ key: "a", name: "A", status: "online" }]);
  await settle();
  assert.equal(feed.get().friends.length, 1);
});

test("a read dropped by an account change is asked again for the new account", async () => {
  let finish;
  const { feed, context } = harness([() => new Promise(resolve => { finish = resolve; }), [{ key: "n", name: "New", status: "online" }]]);
  feed.show(() => true);
  await settle();
  context.account = { id: 3 };
  feed.reset();
  await feed.refresh();
  assert.equal(context.calls, 1, "still waiting for the first read");
  finish([{ key: "o", name: "Old", status: "online" }]);
  await settle(); await settle();
  assert.equal(context.calls, 2);
  assert.deepEqual(feed.get().friends.map(friend => friend.name), ["New"]);
});

test("an account change empties the list and drops a read still on its way", async () => {
  let finish;
  const late = () => new Promise(resolve => { finish = resolve; });
  const { feed, context } = harness([late, [{ key: "b", name: "B", status: "online" }]]);
  feed.show(() => true);
  await settle();
  assert.equal(context.calls, 1);
  context.account = { id: 2 };
  feed.reset();
  assert.equal(feed.get().friends, undefined, "emptied at once");
  finish([{ key: "a", name: "Old account", status: "online" }]);
  await settle(); await settle();
  assert.deepEqual(feed.get().friends.map(friend => friend.name), ["B"], "the old account's answer never shows");
  assert.equal(feed.get().account, context.account);
});

test("a short absence keeps the last list, without an error, and asks again soon", async () => {
  const { feed, clock, context } = harness([[{ key: "a", name: "A", status: "online" }], () => Promise.reject(new Error("offline")), [{ key: "a", name: "A", status: "idle" }]]);
  feed.show(() => true);
  await settle();
  clock.now = 70_000;
  await feed.refresh();
  assert.equal(feed.get().failed, false);
  assert.equal(feed.get().friends[0].status, "online", "the last list stays");
  clock.now = 80_000;
  await feed.refresh();
  assert.equal(context.calls, 2, "not again before the retry");
  clock.now = 86_000;
  await feed.refresh();
  assert.equal(context.calls, 3);
  assert.equal(feed.get().friends[0].status, "idle");
});

test("an ended session never keeps the old contacts", async () => {
  const clock = { now: 0 };
  const reads = [[{ key: "a", name: "A", status: "online" }], () => Promise.reject("Steam session expired: sign in again")];
  const feed = createFriendsFeed({
    read: () => { const next = reads.shift(); return typeof next === "function" ? next() : Promise.resolve(next); },
    account: () => 1, connected: () => true, now: () => clock.now,
    keepAfter: error => !/expired/i.test(String(error)),
  });
  feed.show(() => true);
  await settle();
  clock.now = 70_000;
  await feed.refresh();
  assert.equal(feed.get().failed, true);
  assert.equal(feed.get().friends, undefined);
});

test("a failed read after a long absence conceals previous contacts until a successful refresh", async () => {
  const { feed, clock } = harness([[{ key: "a", name: "A", status: "online" }], () => Promise.reject(new Error("offline")), [{ key: "a", name: "A", status: "idle" }]]);
  feed.show(() => true);
  await settle();
  clock.now = 200_000;
  await feed.refresh();
  assert.equal(feed.get().failed, true);
  assert.equal(feed.get().friends, undefined);
  clock.now = 270_000;
  await feed.refresh();
  assert.equal(feed.get().failed, false);
  assert.equal(feed.get().friends[0].status, "idle");
});

test("the first read failing shows the error state, not an empty list", async () => {
  const { feed } = harness([() => Promise.reject(new Error("offline"))]);
  feed.show(() => true);
  await settle(); await settle();
  assert.equal(feed.get().friends, undefined);
  assert.equal(feed.get().failed, true);
});

test("the saved list belongs to one account and drops anything it cannot read", () => {
  const text = savedFriendsText("steam:3", [{ key: "a", name: "A", status: "online", avatar: "https://avatars.steamstatic.com/x_medium.jpg", appid: 570, game: null }]);
  assert.equal(readSavedFriends(text, "steam:3")[0].name, "A");
  assert.equal(readSavedFriends(text, "steam:4"), undefined, "another account sees nothing");
  assert.equal(readSavedFriends(text, null), undefined, "signed out sees nothing");
  assert.equal(readSavedFriends("{oops", "steam:3"), undefined);
  assert.equal(readSavedFriends(JSON.stringify({ v: 1, account: "steam:3", friends: [{ key: "a", status: "online" }] }), "steam:3"), undefined);
  const odd = readSavedFriends(JSON.stringify({ v: 1, account: "steam:3", friends: [{ key: "b", name: "B", status: "idle", avatar: "javascript:x", appid: -1 }] }), "steam:3");
  assert.deepEqual([odd[0].avatar, odd[0].appid], [null, null]);
});

function savedHarness(reads, saved) {
  const clock = { now: 0 };
  const disk = { list: saved };
  const feed = createFriendsFeed({
    read: () => { const next = reads.shift(); return typeof next === "function" ? next() : Promise.resolve(next); },
    account: () => "steam:1", connected: () => true, now: () => clock.now,
    restore: () => disk.list, remember: (_, list) => { disk.list = list; },
    keepAfter: error => !/expired/i.test(String(error)),
  });
  return { feed, clock, disk };
}

test("the saved list shows before Steam answers and is replaced in place", async () => {
  let finish;
  const { feed, disk } = savedHarness([() => new Promise(resolve => { finish = resolve; })], [{ key: "a", name: "A", status: "online" }]);
  assert.equal(feed.get().friends[0].name, "A", "filled before any view or read");
  feed.show(() => true);
  await settle();
  assert.equal(feed.get().friends[0].status, "online");
  finish([{ key: "a", name: "A", status: "idle" }, { key: "b", name: "B", status: "online" }]);
  await settle();
  assert.deepEqual(feed.get().friends.map(f => f.status), ["idle", "online"]);
  assert.equal(disk.list.length, 2, "the new list is saved");
});

test("a Steam still starting never empties the saved list", async () => {
  const { feed, clock } = savedHarness([() => Promise.reject(new Error("offline")), () => Promise.reject(new Error("offline")), [{ key: "a", name: "A", status: "idle" }]],
    [{ key: "a", name: "A", status: "online" }]);
  clock.now = 600_000;
  feed.show(() => true);
  await settle(); await settle();
  assert.equal(feed.get().failed, false);
  assert.equal(feed.get().friends.length, 1, "kept although the list is old");
  clock.now = 616_000;
  await feed.refresh();
  assert.equal(feed.get().friends.length, 1);
  clock.now = 632_000;
  await feed.refresh();
  assert.equal(feed.get().friends[0].status, "idle");
});

test("an ended session forgets the saved list; a long absence keeps it for the next start", async () => {
  const expired = savedHarness([() => Promise.reject("Steam session expired")], [{ key: "a", name: "A", status: "online" }]);
  expired.feed.show(() => true);
  await settle(); await settle();
  assert.equal(expired.feed.get().friends, undefined);
  assert.equal(expired.disk.list, undefined);
  const away = savedHarness([() => Promise.reject(new Error("offline")), () => Promise.reject(new Error("offline"))], [{ key: "a", name: "A", status: "online" }]);
  away.feed.show(() => true);
  await settle(); await settle();
  away.clock.now = 400_000;
  await away.feed.refresh();
  assert.equal(away.feed.get().failed, true);
  assert.equal(away.disk.list.length, 1);
});
