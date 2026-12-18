// Tests of which video is taken as a game's theme (gameThemeMatch.ts). Run with Node's own runner
// (22.6 or later), from the repository root:
//   node --experimental-strip-types --test src/gameThemeMatch.test.mjs
import test from "node:test";
import assert from "node:assert/strict";
import { knownThemeMiss, rankGameThemes, rememberThemeMiss } from "./gameThemeMatch.ts";

const library = ["Assassin's Creed", "Assassin's Creed II", "Grand Theft Auto V", "Mega Man X", "Final Fantasy X", "Halo 3"];
const ranked = (name, titles) => rankGameThemes(name, library, titles.map((title, index) => ({ id: "v" + index, title, duration: 200 })))
  .map((item) => item.title);

test("a sequel written with a Roman numeral matches the same number in digits, and the other way round", () => {
  assert.deepEqual(ranked("Assassin's Creed II", ["Assassin's Creed 2 OST - Ezio's Family"]), ["Assassin's Creed 2 OST - Ezio's Family"]);
  assert.deepEqual(ranked("Grand Theft Auto V", ["Grand Theft Auto 5 Official Soundtrack"]), ["Grand Theft Auto 5 Official Soundtrack"]);
  assert.deepEqual(ranked("Halo 3", ["Halo III OST"]), ["Halo III OST"]);
});

test("the first game never takes the theme of its sequel, however the number is written", () => {
  assert.deepEqual(ranked("Assassin's Creed", [
    "Assassin's Creed 2 OST - Ezio's Family", "Assassin's Creed II Main Theme", "Assassin's Creed III soundtrack",
    "Assassin's Creed Main Theme (Official Soundtrack)",
  ]), ["Assassin's Creed Main Theme (Official Soundtrack)"]);
});

test("«1» after the name is the first game itself; arrangements made by fans are left out", () => {
  assert.deepEqual(ranked("Assassin's Creed", ["Assassin's Creed 1 OST - Main Theme", "Assassin's Creed 2 OST", "Assassin's Creed 1 hour theme"]),
    ["Assassin's Creed 1 OST - Main Theme"]);
  assert.deepEqual(ranked("Halo 3", ["Halo 3 Main Theme (EPIC VERSION)", "Halo 3 theme slowed + reverb", "Halo 3 Main Theme 10 Hours", "Halo 3 OST"]),
    ["Halo 3 OST"]);
});

test("the edition in a library name is not asked of the video title", () => {
  const titles = ["BioShock Main Theme", "BioShock 2 Main Theme", "BioShock Infinite Main Theme"];
  const shelf = ["BioShock Remastered", "BioShock 2 Remastered", "BioShock Infinite", "Metro 2033 Redux"];
  const pick = (name) => rankGameThemes(name, shelf, titles.map((title, index) => ({ id: "v" + index, title, duration: 200 }))).map((item) => item.title);
  assert.deepEqual(pick("BioShock Remastered"), ["BioShock Main Theme"]);
  assert.deepEqual(pick("BioShock 2 Remastered"), ["BioShock 2 Main Theme"]);
  assert.deepEqual(ranked("Halo 3: Definitive Edition", ["Halo 3 OST"]), ["Halo 3 OST"]);
  assert.deepEqual(ranked("Death Stranding Director's Cut", ["Death Stranding Main Theme"]), ["Death Stranding Main Theme"]);
  // A name that is only the edition is kept as it is.
  assert.deepEqual(ranked("Remastered", ["Remastered OST"]), ["Remastered OST"]);
});

test("an X in a name stays a letter", () => {
  assert.deepEqual(ranked("Mega Man X", ["Mega Man X OST - Title Theme", "Mega Man 10 Soundtrack"]), ["Mega Man X OST - Title Theme"]);
  assert.deepEqual(ranked("Final Fantasy X", ["Final Fantasy 10 theme", "Final Fantasy X-2 theme", "Final Fantasy X OST main theme"]),
    ["Final Fantasy X OST main theme"]);
});

test("covers, remixes and videos that are not music are left out; a title screen theme comes first", () => {
  assert.deepEqual(ranked("Halo 3", ["Halo 3 piano cover theme", "Halo 3 gameplay walkthrough", "Halo 3 OST", "Halo 3 Main Theme"]),
    ["Halo 3 Main Theme", "Halo 3 OST"]);
});

test("a game with no theme is remembered for a week, by kind, whatever the spelling of its number", () => {
  const stored = new Map();
  globalThis.localStorage = { getItem: (key) => stored.get(key) ?? null, setItem: (key, value) => stored.set(key, value) };
  try {
    const now = 1_800_000_000_000, day = 24 * 60 * 60 * 1000;
    assert.equal(knownThemeMiss("theme", "Obscure Game II", now), false);
    rememberThemeMiss("theme", "Obscure Game II", now);
    assert.equal(knownThemeMiss("theme", "Obscure Game 2", now + 6 * day), true);
    assert.equal(knownThemeMiss("theme", "Obscure Game II", now + 7 * day), false);
    assert.equal(knownThemeMiss("soundbite", "Obscure Game II", now), false);
    // A clock set back does not make a miss last longer than it should.
    assert.equal(knownThemeMiss("theme", "Obscure Game II", now - day), false);
    // Remembering another game drops the entries that have expired.
    rememberThemeMiss("theme", "Another Game", now + 8 * day);
    assert.deepEqual(Object.keys(JSON.parse(stored.get("aster.themeMisses.v1"))), ["theme:another game"]);
  } finally { delete globalThis.localStorage; }
});
