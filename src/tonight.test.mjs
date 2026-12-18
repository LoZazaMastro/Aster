// Tests of the picks for the Tonight tab (tonight.ts). Run with Node's own runner (22.6 or later):
//   node --experimental-strip-types --test src/tonight.test.mjs
import test from "node:test";
import assert from "node:assert/strict";
import { mostPlayedGenre, tonightPicks } from "./tonight.ts";

const NOW = 1_800_000_000;
const DAY = 86_400;
const game = (id, fields = {}) => ({ id, name: id, playtimeMinutes: 0, favorite: false, hidden: false, installed: true, ...fields });

test("recent games determine a genre with each title contributing only once", () => {
  const library = [
    game("old", { genres: ["Action"], playtimeMinutes: 9000, lastPlayed: NOW - 90 * DAY }),
    game("sampling", { genres: ["Action"], playtimeMinutes: 20, lastPlayed: NOW - DAY }),
    game("arcade", { genres: ["Action", " Racing ", "Racing"], playtimeMinutes: 90, lastPlayed: NOW - DAY }),
    game("rally", { genres: ["RACING"], playtimeMinutes: 150, lastPlayed: NOW - 3 * DAY }),
  ];
  assert.deepEqual(mostPlayedGenre(library, NOW), { key: "racing", label: "Racing" });
  assert.equal(mostPlayedGenre(library.slice(0, 2), NOW), undefined);
});

test("a candidate pool can use the genre inferred from the whole library on later turns", () => {
  const history = game("recent", { genres: ["Racing"], playtimeMinutes: 90, lastPlayed: NOW - DAY });
  const next = game("try-me", { genres: ["racing"] });
  const other = game("other", { genres: ["Action"] });
  const preference = mostPlayedGenre([history, next, other], NOW);
  assert.equal(tonightPicks([next, other], NOW, 1, 2, new Set(), preference).find(({ reason }) => reason === "genre")?.game.id, "try-me");
  assert.equal(tonightPicks([history, next, other], NOW).find(({ reason }) => reason === "genre")?.genre, "Racing");
  assert.equal(tonightPicks([next, other], NOW).some(({ reason }) => reason === "genre"), false);
});

test("each pick has its own reason while reasons last", () => {
  const picks = tonightPicks([
    game("going", { playtimeMinutes: 300, lastPlayed: NOW - 2 * DAY }),
    game("nearly", { playtimeMinutes: 900, lastPlayed: NOW - 60 * DAY, achievements: { unlocked: 40, total: 50, percent: 80 } }),
    game("left", { playtimeMinutes: 240, lastPlayed: NOW - 50 * DAY }),
    game("new", { installedAt: NOW - 3 * DAY }),
    game("loved", { favorite: true, playtimeMinutes: 20, lastPlayed: NOW - 90 * DAY }),
    game("shelf", { installedAt: NOW - 200 * DAY, sizeBytes: 5e10 }),
    game("old", { playtimeMinutes: 4000, lastPlayed: NOW - 400 * DAY }),
  ], NOW, 0, 7);
  assert.deepEqual(picks.map(({ game, reason }) => [game.id, reason]), [
    ["going", "resume"], ["nearly", "almost"], ["left", "unfinished"], ["new", "fresh"],
    ["loved", "favorite"], ["shelf", "backlog"], ["old", "classic"],
  ]);
});

test("a game is proposed once, and a short library gives fewer picks instead of repeats", () => {
  const picks = tonightPicks([
    game("both", { favorite: true, playtimeMinutes: 5000, lastPlayed: NOW - 300 * DAY }),
    game("other", { installedAt: NOW - 90 * DAY }),
  ], NOW);
  assert.deepEqual(picks.map(({ game }) => game.id).sort(), ["both", "other"]);
});

test("another turn brings other games for the same reasons", () => {
  const library = Array.from({ length: 8 }, (_, n) => game(`g${n}`, { installedAt: NOW - (40 + n) * DAY, sizeBytes: (9 - n) * 1e9 }));
  const first = tonightPicks(library, NOW, 0, 3).map(({ game }) => game.id);
  const second = tonightPicks(library, NOW, 3, 3).map(({ game }) => game.id);
  assert.equal(first.length, 3);
  assert.equal(second.length, 3);
  assert.ok(second.every((id) => !first.includes(id)));
});

test("games never started and without dates are still proposed, as never started", () => {
  assert.deepEqual(tonightPicks([game("a"), game("b")], NOW).map(({ reason }) => reason), ["backlog", "backlog"]);
  assert.deepEqual(tonightPicks([], NOW), []);
});

test("a game whose story is behind is offered to complete, not as being played", () => {
  const picks = tonightPicks([
    game("lego", { playtimeMinutes: 1500, lastPlayed: NOW - 3 * DAY, achievements: { unlocked: 30, total: 50, percent: 60 } }),
    game("going", { playtimeMinutes: 300, lastPlayed: NOW - 2 * DAY, achievements: { unlocked: 5, total: 50, percent: 10 } }),
    game("all", { playtimeMinutes: 900, lastPlayed: NOW - 5 * DAY, achievements: { unlocked: 50, total: 50, percent: 100 } }),
  ], NOW);
  assert.deepEqual(picks.map(({ game, reason }) => [game.id, reason]), [["going", "resume"], ["lego", "complete"]]);
});

test("what the stores list at the top is proposed as trending, where it is not the game in hand", () => {
  const library = [
    game("hit", { installed: false, playtimeMinutes: 0, lastPlayed: null, addedAt: NOW - 5 * DAY }),
    game("pass", { installed: false, tags: ["popular"], addedAt: NOW - 5 * DAY }),
    game("mine", { playtimeMinutes: 300, lastPlayed: NOW - DAY }),
  ];
  const picks = tonightPicks(library, NOW, 0, 9, new Set(["hit", "mine"]));
  assert.deepEqual(picks.map(({ game, reason }) => [game.id, reason]), [["mine", "resume"], ["hit", "trending"], ["pass", "trending"]]);
});

test("a game out these three months is just released; one about to leave Game Pass comes before the rest", () => {
  const out = new Date((NOW - 20 * DAY) * 1000).toISOString().slice(0, 10);
  const picks = tonightPicks([
    game("new", { releaseDate: out, addedAt: NOW - 60 * DAY }),
    game("year", { installed: false, releaseDate: "2026", addedAt: NOW - 2 * DAY }),
    game("going", { tags: ["leaving"], playtimeMinutes: 200, lastPlayed: NOW - 40 * DAY }),
  ], NOW);
  assert.deepEqual(picks.map(({ game, reason }) => [game.id, reason]), [["going", "leaving"], ["new", "released"]]);
});

test("a game still to install is proposed only when it is trending", () => {
  const out = new Date((NOW - 20 * DAY) * 1000).toISOString().slice(0, 10);
  const library = [
    game("waiting", { installed: false, addedAt: NOW - 90 * DAY }),
    game("just-out", { installed: false, releaseDate: out, addedAt: NOW - 2 * DAY }),
    game("going", { installed: false, tags: ["leaving"], playtimeMinutes: 200, lastPlayed: NOW - 40 * DAY }),
    game("viral", { installed: false, addedAt: NOW - 90 * DAY }),
  ];
  const picks = tonightPicks(library, NOW, 0, 9, new Set(["viral"]));
  assert.deepEqual(picks.map(({ game, reason }) => [game.id, reason]), [["viral", "trending"]]);
});

test("the game in hand keeps the first place when the other reasons take turns", () => {
  const library = [
    game("going", { playtimeMinutes: 300, lastPlayed: NOW - 2 * DAY }),
    game("nearly", { playtimeMinutes: 900, lastPlayed: NOW - 60 * DAY, achievements: { unlocked: 40, total: 50, percent: 80 } }),
    game("left", { playtimeMinutes: 240, lastPlayed: NOW - 50 * DAY }),
    game("shelf", { installedAt: NOW - 200 * DAY }),
    game("old", { playtimeMinutes: 4000, lastPlayed: NOW - 400 * DAY }),
  ];
  for (const turn of [0, 1, 2, 3]) {
    const picks = tonightPicks(library, NOW, turn, 3);
    assert.equal(picks[0].game.id, "going");
    assert.equal(picks.length, 3);
  }
  const second = new Set([0, 1, 2, 3].map((turn) => tonightPicks(library, NOW, turn, 3)[1].reason));
  assert.equal(second.size, 4);
});
