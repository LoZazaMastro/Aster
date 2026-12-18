// Tests of the servers' order (discordGuildOrder.ts). The repo has no test runner for the UI, so this runs
// with Node's own (22.6 or later), from the repository root:
//   node --experimental-strip-types --test src/discordGuildOrder.test.mjs
import test from "node:test";
import assert from "node:assert/strict";
import { emptyGuildOrder, fillGuilds, learnGuildOrder, orderGuilds, parseGuildOrder } from "./discordGuildOrder.ts";

const g = (id, folder) => ({ id, name: "Server " + id, folder });
const ids = (list) => list.map((entry) => entry.id).join(" ");
// Discord's own order: C, A, then the folder «Games» with E and F, then B, D.
const client = [g("C"), g("A"), g("E", "Games"), g("F", "Games"), g("B"), g("D")];
const rest = ["A", "B", "C", "D", "E", "F"].map((id) => g(id));
const learnt = (source, memory = emptyGuildOrder()) => learnGuildOrder(memory, source);

test("the client's order is taken as it is, with its folders", () => {
  const memory = learnt({ entries: client, authority: "client" });
  assert.equal(memory.rank, 2);
  assert.deepEqual(memory.ids, ["C", "A", "E", "F", "B", "D"]);
  assert.deepEqual(memory.folders, { E: "Games", F: "Games" });
  assert.equal(ids(orderGuilds(client, memory)), "C A E F B D");
});

test("the REST list is shown in the remembered order and with the remembered folders, and changes neither", () => {
  const memory = learnt({ entries: client, authority: "client" });
  const after = learnt({ entries: rest, authority: "none" }, memory);
  assert.equal(after, memory);
  const shown = orderGuilds(rest, after);
  assert.equal(ids(shown), "C A E F B D");
  assert.deepEqual(shown.map((entry) => entry.folder), [undefined, undefined, "Games", "Games", undefined, undefined]);
});

test("the store answering before the player's settings (not sorted) does not replace the order", () => {
  const memory = learnt({ entries: client, authority: "client" });
  const early = { entries: rest, order: rest.map((entry) => entry.id), authority: "none" };
  assert.equal(learnt(early, memory), memory);
  assert.equal(ids(orderGuilds(rest, memory)), "C A E F B D");
});

test("a partial page snapshot neither removes nor moves servers", () => {
  const memory = learnt({ entries: client, authority: "client" });
  // The page drew only the servers outside folders, and in its own order.
  const partial = [g("B"), g("A"), g("D")];
  const after = learnt({ entries: partial, authority: "none" }, memory);
  assert.equal(after, memory);
  assert.equal(ids(orderGuilds(partial, after)), "A B D");
  assert.deepEqual(after.ids, ["C", "A", "E", "F", "B", "D"]);
});

test("a whole pass of the page gives the order only until the client gives its own", () => {
  const page = [g("A"), g("C"), g("E", "Games, folder"), g("F", "Games, folder"), g("B"), g("D")];
  const first = learnt({ entries: page, authority: "page" });
  assert.equal(first.rank, 1);
  assert.equal(ids(orderGuilds(rest, first)), "A C E F B D");
  const second = learnt({ entries: client, authority: "client" }, first);
  assert.deepEqual(second.ids, ["C", "A", "E", "F", "B", "D"]);
  // Afterwards the page's pass no longer changes the order, and its lists show the client's folder names.
  const third = learnt({ entries: page, authority: "page" }, second);
  assert.equal(third, second);
  const shown = orderGuilds(page, third);
  assert.equal(ids(shown), "C A E F B D");
  assert.equal(shown[2].folder, "Games");
});

test("with nothing remembered, the first list seen is kept until an order of rank comes", () => {
  const first = learnt({ entries: rest, authority: "none" });
  assert.equal(first.rank, 0);
  assert.deepEqual(first.ids, ["A", "B", "C", "D", "E", "F"]);
  // Another source without rank, in another order: nothing moves.
  const shuffled = [g("F"), g("A"), g("D"), g("B"), g("C"), g("E")];
  assert.equal(learnt({ entries: shuffled, authority: "none" }, first), first);
  assert.equal(ids(orderGuilds(shuffled, first)), "A B C D E F");
});

test("a new server goes last, in the same place for every source, until the client's order places it", () => {
  let memory = learnt({ entries: client, authority: "client" });
  const withNew = [g("A"), g("B"), g("C"), g("D"), g("E"), g("F"), g("N"), g("M")];
  memory = learnt({ entries: withNew, authority: "none" }, memory);
  assert.deepEqual(memory.ids, ["C", "A", "E", "F", "B", "D", "N", "M"]);
  assert.equal(memory.rank, 2);
  assert.equal(ids(orderGuilds(withNew, memory)), "C A E F B D N M");
  // The page lists the two new ones the other way round: they stay as first seen.
  assert.equal(ids(orderGuilds([g("M"), g("N"), g("C")], memory)), "C N M");
  // A server nobody remembered goes after everything, in the list's own order.
  assert.equal(ids(orderGuilds([g("Z"), g("D"), g("Y"), g("C")], memory)), "C D Z Y");
  const placed = [g("N"), ...client, g("M")];
  memory = learnt({ entries: placed, authority: "client" }, memory);
  assert.equal(ids(orderGuilds(withNew, memory)), "N C A E F B D M");
});

test("a server that left goes away with the next order of the client, and is never shown meanwhile", () => {
  let memory = learnt({ entries: client, authority: "client" });
  const withoutB = rest.filter((entry) => entry.id !== "B");
  assert.equal(ids(orderGuilds(withoutB, memory)), "C A E F D");
  memory = learnt({ entries: client.filter((entry) => entry.id !== "B"), authority: "client" }, memory);
  assert.deepEqual(memory.ids, ["C", "A", "E", "F", "D"]);
});

test("folders: moved, renamed and removed by the client; kept when the client gives the order without them", () => {
  let memory = learnt({ entries: client, authority: "client" });
  const changed = [g("C"), g("A", "Friends"), g("B", "Friends"), g("E"), g("F"), g("D")];
  memory = learnt({ entries: changed, authority: "client" }, memory);
  assert.deepEqual(memory.folders, { A: "Friends", B: "Friends" });
  const shown = orderGuilds(rest, memory);
  assert.equal(ids(shown), "C A B E F D");
  assert.deepEqual(shown.map((entry) => entry.folder), [undefined, "Friends", "Friends", undefined, undefined, undefined]);
  // The flattened order (no folders in the answer): the order is taken, the folders stay.
  const flat = learnt({ entries: [g("A"), g("B"), g("C"), g("E"), g("F"), g("D")], authority: "client", folders: false }, memory);
  assert.deepEqual(flat.ids, ["A", "B", "C", "E", "F", "D"]);
  assert.deepEqual(flat.folders, { A: "Friends", B: "Friends" });
});

test("a client list that lacks servers not loaded yet keeps their place and their folder", () => {
  let memory = learnt({ entries: client, authority: "client" });
  const order = client.map((entry) => entry.id);
  const loaded = client.filter((entry) => !entry.folder);
  memory = learnt({ entries: loaded, order, authority: "client" }, memory);
  assert.deepEqual(memory.ids, order);
  assert.deepEqual(memory.folders, { E: "Games", F: "Games" });
  // Shown with what was known of the missing ones, each in its place; without anything known, only what is loaded.
  const known = [g("F"), g("E"), g("X")];
  assert.equal(ids(orderGuilds(fillGuilds(loaded, order, known), memory)), "C A E F B D");
  assert.equal(ids(orderGuilds(fillGuilds(loaded, order, undefined), memory)), "C A B D");
  assert.equal(ids(fillGuilds(loaded, undefined, known)), "C A B D");
});

test("another account starts from nothing", () => {
  const memory = learnt({ entries: client, authority: "client", account: "1" });
  assert.equal(memory.account, "1");
  const other = learnt({ entries: [g("Q"), g("A")], authority: "none", account: "2" }, memory);
  assert.equal(other.account, "2");
  assert.deepEqual(other.ids, ["Q", "A"]);
  assert.equal(other.rank, 0);
  // A source that does not say whose it is changes nothing of that.
  assert.equal(learnt({ entries: client, authority: "client" }, memory), memory);
});

test("empty and repeated lists change nothing; duplicates are shown once", () => {
  const memory = learnt({ entries: client, authority: "client" });
  assert.equal(learnt({ entries: [], authority: "client" }, memory), memory);
  assert.equal(learnt({ entries: client, authority: "client" }, memory), memory);
  assert.equal(ids(orderGuilds([g("A"), g("A"), g("C")], memory)), "C A");
  assert.equal(ids(orderGuilds(rest, emptyGuildOrder())), "A B C D E F");
});

test("what was saved is read back checked; the list of ids of earlier versions still counts", () => {
  const memory = learnt({ entries: client, authority: "client", account: "1" });
  assert.deepEqual(parseGuildOrder(JSON.parse(JSON.stringify(memory))), memory);
  const legacy = parseGuildOrder(["C", "A", 3, "A", "B"]);
  assert.deepEqual(legacy.ids, ["C", "A", "B"]);
  assert.equal(legacy.rank, 1);
  assert.deepEqual(parseGuildOrder(null), emptyGuildOrder());
  assert.deepEqual(parseGuildOrder({ v: 9, ids: ["A"] }), emptyGuildOrder());
  assert.deepEqual(parseGuildOrder("nonsense"), emptyGuildOrder());
});
