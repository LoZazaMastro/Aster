import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

// The page script runs inside Discord's client; here it runs over stand-in stores holding sample data.
const source = readFileSync(new URL("../src-tauri/src/discord_calls.js", import.meta.url), "utf8");
const self = "100000000000000001", friend = "100000000000000002", stranger = "100000000000000003";
const pin = "200000000000000009", group = "200000000000000010";
const app = "300000000000000004", hash = "0123456789abcdef0123456789abcdef";

function client({ activities = [], status = "online", outbox } = {}) {
  const store = (name, methods) => ({ getName: () => name, ...methods });
  const users = { [self]: { id: self }, [friend]: { id: friend }, [stranger]: { id: stranger } };
  const modules = [
    store("UserStore", { getCurrentUser: () => users[self], getUser: id => users[id] }),
    store("RelationshipStore", { isFriend: id => id === friend, isBlocked: () => false, isIgnored: () => false }),
    store("PresenceStore", { getStatus: id => id === friend ? status : "offline", getActivities: id => id === friend ? activities : [] }),
    store("ApplicationStore", { getApplication: id => id === app ? { id: app, icon: hash } : undefined }),
    store("ChannelStore", {
      getChannel: () => undefined,
      getPrivateChannels: () => ({
        [pin]: { id: pin, type: 1, recipients: [friend] },
        [group]: { id: group, type: 3, recipients: [friend, stranger] },
        "200000000000000011": { id: "200000000000000011", type: 1, recipients: [stranger] },
      }),
    }),
    store("ContentInventoryOutboxStore", { getUserOutbox: () => outbox }),
  ];
  const window = { __asterRequire: { c: Object.fromEntries(modules.map((exports, id) => [id, { exports }])) } };
  const context = vm.createContext({ window, location: { origin: "https://discord.com" }, document: { hidden: false }, navigator: {},
    performance, queueMicrotask, setTimeout, clearTimeout, BigInt, Date, Map, Set, WeakMap, Symbol, Reflect, Object, Array, Number, String, JSON, Math });
  context.self = context.top = context;
  vm.runInContext(source, context);
  return window.__asterDiscordCalls;
}

test("a friend's live game carries its start, console and Discord icon", () => {
  const start = Date.now() - 25 * 60000;
  const calls = client({ activities: [{ type: 4, state: "brb" },
    { type: 0, name: "Forza Horizon 5", platform: "xbox", application_id: app, timestamps: { start: String(start) } }] });
  const read = calls.friendPresence(self)(friend);
  assert.equal(read.gameName, "Forza Horizon 5");
  assert.equal(read.gameSince, start);
  assert.equal(read.gamePlatform, "xbox");
  assert.equal(read.gameIcon, "https://cdn.discordapp.com/app-icons/" + app + "/" + hash + ".png?size=64");
  assert.equal(calls.friendPresence(self)(stranger), undefined);
});

test("no start, no icon and no console are invented", () => {
  const calls = client({ activities: [{ type: 0, name: "Celeste", timestamps: { start: Date.now() + 86400000 } }] });
  const read = calls.friendPresence(self)(friend);
  assert.equal(read.gameName, "Celeste");
  assert.equal(read.gameSince, undefined);
  assert.equal(read.gamePlatform, undefined);
  assert.equal(read.gameIcon, undefined);
  assert.equal(client({ status: "offline", activities: [{ type: 0, name: "Celeste" }] }).friendPresence(self)(friend).gameName, undefined);
});

test("the client's one-to-one conversations name their friend; groups and strangers do not", () => {
  const owners = client().dmOwners(self);
  assert.deepEqual({ ...owners }, { [pin]: friend });
  assert.equal(client().dmOwners(stranger), undefined);
});

test("a recent game from the profile activity keeps Discord's icon", () => {
  const ended = new Date(Date.now() - 3600000).toISOString();
  const outbox = { entries: [{ id: "400000000000000001", author_id: friend, author_type: 1, content_type: 1, ended_at: ended,
    extra: { game_name: "Hades", application_id: app } }] };
  const read = client({ status: "online", outbox: { ...outbox, lastFetched: Date.now() } }).friendPresence(self)(friend);
  assert.equal(read.recentGame?.name, "Hades");
  assert.equal(read.recentGame?.icon, "https://cdn.discordapp.com/app-icons/" + app + "/" + hash + ".png?size=64");
});
