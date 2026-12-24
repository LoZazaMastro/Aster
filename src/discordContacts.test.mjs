import assert from "node:assert/strict";
import test from "node:test";
import { discordContacts, discordElapsed, discordSpotlight, discordWidgetPeople, mergeDiscordFaces } from "./discordContacts.ts";

const personId = "100000000000000002";
const accountId = "100000000000000001";
const dm = { id: "200000000000000003", avatar: "https://cdn.discordapp.com/avatars/" + personId + "/a.webp" };
const recentGame = { name: "Celeste", at: Date.now() - 15000 };

test("a profile can go online before the next Discord directory refresh", () => {
  const snapshot = { status: "offline", gameName: "Stale", recentGame };
  assert.equal(discordSpotlight(snapshot).title, "Celeste");
  assert.equal(discordSpotlight(snapshot, { accountId, personId, status: "online" }).playing, undefined);
  const updated = discordSpotlight(snapshot, { accountId, personId, status: "online", gameName: "Portal" });
  assert.equal(updated.playing, "Portal");
  assert.equal(updated.recent, undefined);
  assert.equal(discordSpotlight(snapshot, { accountId, personId, recentGameCleared: true }).title, undefined);
});

test("a pinned one-to-one contact retains its identity when absent from the visible list", () => {
  assert.equal(discordContacts([dm], []).enrich(dm).recipientId, personId);
  for (const other of [{ ...dm, bot: true }, { ...dm, avatar: "https://cdn.discordapp.com/embed/avatars/2.png" }]) {
    assert.equal(discordContacts([other], []).enrich(other).recipientId, undefined);
  }
  assert.equal(discordContacts([dm, { ...dm, id: "200000000000000004" }], []).enrich(dm).recipientId, undefined);
  const explicit = { ...dm, recipientId: "100000000000000003" };
  assert.equal(discordContacts([explicit], []).enrich(explicit).recipientId, explicit.recipientId);
});

test("offline activity respects privacy, ownership and freshness", () => {
  const entry = { id: personId, status: "offline", recentGame };
  const people = person => discordWidgetPeople({ accountId, people: [], friendsAll: [person] });
  assert.deepEqual(people(entry), [entry]);
  for (const props of [{ blocked: true }, { bot: true }, { request: true }, { id: accountId },
    { recentGame: { ...recentGame, at: 1 } }, { recentGame: undefined }]) {
    assert.deepEqual(people({ ...entry, ...props }), []);
  }
});

test("a pinned conversation Discord did not draw merges with the same friend's presence", () => {
  const pin = { id: "200000000000000009", name: "Alessandro", url: "https://discord.com/channels/@me/200000000000000009",
    avatar: "https://cdn.discordapp.com/embed/avatars/1.png" };
  const person = { id: personId, name: "Alessandro", status: "online", avatar: "https://cdn.discordapp.com/avatars/" + personId + "/b.png", gameName: "Hades" };
  // Without the client's conversation owners the two cannot be proven the same.
  assert.equal(discordContacts([pin], [person]).match(person), undefined);
  const contacts = discordContacts([pin], [person], { [pin.id]: personId });
  assert.equal(contacts.match(person)?.id, pin.id);
  const merged = contacts.enrich(pin);
  assert.equal(merged.recipientId, personId);
  assert.equal(merged.avatar, person.avatar);
  assert.equal(merged.status, "online");
  assert.equal(merged.gameName, "Hades");
  // A friend listed under their conversation is matched by that conversation too.
  assert.equal(discordContacts([pin], [{ ...person, dm: pin.id }]).match(person)?.id, pin.id);
});

test("faces with the same user ID become one; names and generic avatars prove nothing", () => {
  const star = { key: "dm:2", name: "Alessandro", pinned: true, dm: "200000000000000009", person: personId,
    avatar: "https://cdn.discordapp.com/embed/avatars/1.png" };
  const live = { key: "person:" + personId, name: "Alessandro", person: personId, status: "online",
    avatar: "https://cdn.discordapp.com/avatars/" + personId + "/b.png", gameName: "Hades", gameSince: Date.now() - 60000 };
  const faces = mergeDiscordFaces([star, live]);
  assert.equal(faces.length, 1);
  assert.equal(faces[0].key, star.key);
  assert.equal(faces[0].pinned, true);
  assert.equal(faces[0].avatar, live.avatar);
  assert.equal(faces[0].status, "online");
  assert.equal(faces[0].gameName, "Hades");
  assert.equal(mergeDiscordFaces([{ ...star, person: undefined }, live]).length, 2);
  assert.equal(mergeDiscordFaces([{ ...star, person: undefined }, { ...star, key: "dm:3", person: undefined }]).length, 2);
});

test("a live game keeps its start, console and Discord icon; nothing invented", () => {
  const icon = "https://cdn.discordapp.com/app-icons/" + personId + "/0123456789abcdef0123456789abcdef.png?size=64";
  const since = Date.now() - 25 * 60000;
  const spot = discordSpotlight({ status: "online", gameName: "Forza Horizon 5", gameSince: since, gamePlatform: "xbox", gameIcon: icon });
  assert.equal(spot.playing, "Forza Horizon 5");
  assert.equal(spot.since, since);
  assert.equal(spot.platform, "xbox");
  assert.equal(spot.icon, icon);
  assert.deepEqual(discordElapsed(since), { hours: 0, minutes: 25 });
  assert.deepEqual(discordElapsed(Date.now() - 100 * 60000), { hours: 1, minutes: 40 });
  const odd = discordSpotlight({ status: "online", gameName: "X", gameSince: Date.now() + 3600000, gameIcon: "https://evil.example/x.png" });
  assert.equal(odd.since, undefined);
  assert.equal(odd.icon, undefined);
  assert.equal(discordSpotlight({ status: "offline", gameName: "X" }).playing, undefined);
  const recent = discordSpotlight({ status: "offline", recentGame: { ...recentGame, icon } });
  assert.equal(recent.recent?.name, "Celeste");
  assert.equal(recent.icon, icon);
});
