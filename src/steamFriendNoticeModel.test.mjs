// Steam friends notifications: what counts as new between two reads, and what each switch lets through.
// node --experimental-strip-types --test src/steamFriendNoticeModel.test.mjs
import assert from "node:assert/strict";
import test from "node:test";
import { STEAM_FRIEND_NOTIFY_DEFAULTS, steamFriendChanges, steamFriendNotifySettings } from "./steamFriendNoticeModel.ts";

const giulia = { key: "g", name: "Giulia", avatar: "https://avatars.steamstatic.com/a_medium.jpg", online: true };
const marco = { key: "m", name: "Marco", avatar: null, online: false };
const read = (patch = {}) => ({ people: [giulia, marco], messages: [], games: [], rooms: [], calls: [], ...patch });
const all = STEAM_FRIEND_NOTIFY_DEFAULTS;
const kinds = notices => notices.map(notice => `${notice.kind}:${notice.key}`);

test("the first read only learns what is already there", () => {
  assert.deepEqual(steamFriendChanges(null, read({ messages: [{ key: "g", count: 3, at: 5, text: "old" }], calls: ["g"] }), all), []);
});

test("each event type raises its notice once", () => {
  const before = read();
  const after = read({
    people: [giulia, { ...marco, online: true }],
    messages: [{ key: "g", count: 1, at: 10, text: "Ciao" }],
    games: [{ key: "g", appid: 730, at: 11 }],
    rooms: [{ key: "m", at: 12, group: "Venerdì" }],
    calls: ["g"],
  });
  const notices = steamFriendChanges(before, after, all);
  assert.deepEqual(kinds(notices), ["call:g", "game:g", "room:m", "message:g", "online:m"]);
  assert.equal(notices.find(notice => notice.kind === "message").text, "Ciao");
  assert.equal(notices.find(notice => notice.kind === "game").appid, 730);
  assert.equal(notices.find(notice => notice.kind === "room").group, "Venerdì");
  assert.equal(notices[0].avatar, giulia.avatar);
  // The same read again is nothing new.
  assert.deepEqual(steamFriendChanges(after, after, all), []);
});

test("a switch turned off lets none of its notices through", () => {
  const after = read({
    people: [giulia, { ...marco, online: true }],
    messages: [{ key: "g", count: 1, at: 10 }], games: [{ key: "g", appid: 730, at: 11 }],
    rooms: [{ key: "m", at: 12 }], calls: ["g"],
  });
  assert.deepEqual(kinds(steamFriendChanges(read(), after, { ...all, online: false })), ["call:g", "game:g", "room:m", "message:g"]);
  assert.deepEqual(kinds(steamFriendChanges(read(), after, { ...all, messages: false })), ["call:g", "game:g", "room:m", "online:m"]);
  assert.deepEqual(kinds(steamFriendChanges(read(), after, { ...all, games: false })), ["call:g", "room:m", "message:g", "online:m"]);
  assert.deepEqual(kinds(steamFriendChanges(read(), after, { ...all, chats: false })), ["game:g", "message:g", "online:m"]);
  assert.deepEqual(steamFriendChanges(read(), after, { online: false, messages: false, games: false, chats: false }), []);
});

test("another message, even after reading the earlier ones, is new", () => {
  const before = read({ messages: [{ key: "g", count: 2, at: 10 }] });
  assert.deepEqual(kinds(steamFriendChanges(before, read({ messages: [{ key: "g", count: 3, at: 10 }] }), all)), ["message:g"]);
  assert.deepEqual(kinds(steamFriendChanges(before, read({ messages: [{ key: "g", count: 1, at: 20 }] }), all)), ["message:g"]);
  assert.deepEqual(steamFriendChanges(before, read({ messages: [] }), all), []);
  // A message without text keeps none.
  assert.equal(steamFriendChanges(read(), read({ messages: [{ key: "g", count: 1, at: 1 }] }), all)[0].text, null);
});

test("many friends online at once is Steam reconnecting", () => {
  const offline = Array.from({ length: 8 }, (_, n) => ({ key: "f" + n, name: "F" + n, online: false }));
  const before = read({ people: offline });
  const after = read({ people: offline.map(person => ({ ...person, online: true })) });
  assert.deepEqual(steamFriendChanges(before, after, all), []);
  const two = read({ people: offline.map((person, n) => ({ ...person, online: n < 2 })) });
  assert.deepEqual(kinds(steamFriendChanges(before, two, all)), ["online:f0", "online:f1"]);
});

test("a friend Steam no longer names raises nothing, and one read raises at most six", () => {
  assert.deepEqual(steamFriendChanges(read(), read({ calls: ["unknown"] }), all), []);
  const people = Array.from({ length: 10 }, (_, n) => ({ key: "p" + n, name: "P" + n, online: true }));
  const after = read({ people, messages: people.map((person, n) => ({ key: person.key, count: 1, at: n + 1 })) });
  assert.equal(steamFriendChanges(read({ people }), after, all).length, 6);
});

test("saved settings fall back to on for anything missing or wrong", () => {
  assert.deepEqual(steamFriendNotifySettings(undefined), all);
  assert.deepEqual(steamFriendNotifySettings({ online: false, games: "no" }), { ...all, online: false });
});
