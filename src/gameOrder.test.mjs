import assert from "node:assert/strict";
import test from "node:test";
import { compareGames, compareSortNames, gameNameOrder, gameSortName, placeBySortName } from "./gameOrder.ts";

const names = (games) => games.map((game) => game.name);

test("symbols don't count and a trailing number comes after the bare title", () => {
  assert.ok(compareSortNames("LEGO® The Lord of the Rings™", "LEGO® The Lord of the Rings™ 2", "en") < 0);
  assert.ok(compareSortNames("LEGO® The Lord of the Rings™ 2", "LEGO® The Hobbit™", "en") > 0);
  assert.ok(compareSortNames("LEGO The Lord of the Rings 2", "LEGO® The Lord of the Rings™ 3", "en") < 0);
  assert.ok(compareSortNames("LEGO® The Lord of the Rings™ 2", "LEGO The Lord of the Rings 3", "en") < 0);
  assert.ok(compareSortNames("Game 9", "Game 10", "en") < 0);
  assert.ok(compareSortNames("Game 2", "Game 10", "it") < 0);
});

test("«Sort as» stands in for the title", () => {
  const lotr = { name: "LEGO® The Lord of the Rings™" };
  const hobbit = { name: "LEGO® The Hobbit™", sortAs: "LEGO® The Lord of the Rings™ 2" };
  const batman = { name: "LEGO® Batman™: The Videogame" };
  assert.equal(gameSortName(hobbit), "LEGO® The Lord of the Rings™ 2");
  assert.equal(gameSortName({ name: "X", sortAs: "  " }), "X");
  assert.ok(compareGames(lotr, hobbit, "en") < 0);
  assert.deepEqual(names([hobbit, lotr, batman].sort(gameNameOrder("en"))), [batman.name, lotr.name, hobbit.name]);
});

test("a game with «Sort as» goes right after the one it follows, even inside a saga ordered by release", () => {
  // A saga in release order, so its titles are not alphabetical.
  const saga = [
    { name: "LEGO® Star Wars™: The Complete Saga" },
    { name: "LEGO® Batman™: The Videogame" },
    { name: "LEGO® The Lord of the Rings™" },
    { name: "LEGO® Star Wars™: The Skywalker Saga" },
  ];
  const hobbit = { name: "LEGO® The Hobbit™", sortAs: "LEGO® The Lord of the Rings™ 2" };
  assert.deepEqual(names(placeBySortName(saga, [hobbit], "en")), [
    "LEGO® Star Wars™: The Complete Saga", "LEGO® Batman™: The Videogame", "LEGO® The Lord of the Rings™",
    "LEGO® The Hobbit™", "LEGO® Star Wars™: The Skywalker Saga",
  ]);
});

test("in a plain alphabetical list the place is the alphabetical one", () => {
  const list = [{ name: "Alan Wake" }, { name: "Celeste" }, { name: "Hades" }];
  const first = { name: "Zeta", sortAs: "Aaa" };
  const middle = { name: "Omega", sortAs: "Dead Cells" };
  const last = { name: "Alpha", sortAs: "Zzz" };
  assert.deepEqual(names(placeBySortName(list, [last, middle, first], "en")), ["Zeta", "Alan Wake", "Celeste", "Omega", "Hades", "Alpha"]);
  assert.deepEqual(names(placeBySortName(list, [], "en")), names(list));
});
