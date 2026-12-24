import assert from "node:assert/strict";
import test from "node:test";
import { justInstalled } from "./autoGameThemes.ts";

const game = (id, installed = true, extra = {}) => ({ id, name: id, installed, installedAt: null, hidden: false, kind: "game", ...extra });
const now = 1_000_000;

test("a game that becomes installed is new, one that already was is not", () => {
  const before = [game("steam:1"), game("steam:2", false), game("epic:3", false)];
  assert.deepEqual(justInstalled(before, [game("steam:1"), game("steam:2"), game("epic:3", false)], now), ["steam:2"]);
  assert.deepEqual(justInstalled(before, before, now), []);
});

test("the first reading of the library installs nothing", () => {
  assert.deepEqual(justInstalled([], [game("steam:1"), game("steam:2")], now), []);
});

test("an account just linked is not a row of installations", () => {
  const before = [game("steam:1")];
  const linked = ["a", "b", "c", "d"].map((id) => game(`gog:${id}`));
  assert.deepEqual(justInstalled(before, [...before, ...linked], now), []);
  assert.deepEqual(justInstalled(before, [...before, ...linked, game("xbox:9", true, { installedAt: now - 60 })], now), ["xbox:9"]);
  assert.deepEqual(justInstalled(before, [...before, game("battlenet:x")], now), ["battlenet:x"]);
});

test("a recorded installation counts once, and apps, hidden and emulated games never do", () => {
  const listed = [game("xbox:9", true)];
  const recorded = [game("xbox:9", true, { installedAt: now })];
  assert.deepEqual(justInstalled(listed, recorded, now), ["xbox:9"]);
  assert.deepEqual(justInstalled(recorded, [...recorded], now), []);
  assert.deepEqual(justInstalled(listed, [...listed, game("a", true, { kind: "app" }), game("b", true, { hidden: true }),
    game("c", true, { emulationPlatform: "ps2" })], now), []);
});
