import assert from "node:assert/strict";
import test from "node:test";
import { chapter, cleanTitle, sagaCompare, sagaPlaces } from "./sagaOrder.ts";

// Andrea's library (11 Dec) with what IGDB answered for these games.
const IGDB = {
  "BioShock": { collections: ["Bioshock"], released: "2007-08-21" },
  "BioShock Remastered": { collections: ["Bioshock"], released: "2007-08-21" },
  "BioShock 2": { collections: ["Bioshock"], released: "2010-02-09" },
  "BioShock 2 Remastered": { collections: ["Bioshock"], released: "2010-02-09" },
  "BioShock Infinite": { collections: ["Bioshock"], released: "2013-03-26" },
  "Watch Dogs": { collections: ["Watch Dogs"], released: "2014-05-26" },
  "Watch Dogs 2": { collections: ["Watch Dogs"], released: "2016-11-15" },
  "Watch Dogs: Legion": { collections: ["Watch Dogs"], released: "2020-10-29" },
  "Vampire Survivors": { collections: ["Vampire Survivors"], released: "2022-10-20" },
  "Vampire Crawlers": { collections: ["Vampire Survivors"], released: "2026-04-21" },
  "FINAL FANTASY XIII": { collections: ["Final Fantasy", "Final Fantasy XIII"], released: "2009-12-17" },
  "FINAL FANTASY XIII-2": { collections: ["Final Fantasy", "Final Fantasy XIII"], released: "2011-12-15" },
  "LIGHTNING RETURNS: FINAL FANTASY XIII": { collections: ["Final Fantasy", "Final Fantasy XIII"], released: "2013-11-21" },
  "Final Fantasy X / X-2: HD Remaster": { collections: ["Final Fantasy"], released: "2013-12-26" },
  "Final Fantasy VII": { collections: ["Final Fantasy"], released: "1997-01-31" },
  "FINAL FANTASY XV WINDOWS EDITION": { collections: ["Final Fantasy"], released: "2016-11-29" },
  "Sonic Adventure DX": { collections: ["Sonic the Hedgehog", "Sonic Adventure"], released: "1998-12-23" },
  "Sonic Adventure 2": { collections: ["Sonic the Hedgehog", "Sonic Adventure"], released: "2001-06-19" },
  "Sonic Heroes": { collections: ["Sonic the Hedgehog"], released: "2003-12-30" },
  "Sonic Frontiers": { collections: ["Sonic the Hedgehog"], released: "2022-11-08" },
  "SONIC X SHADOW GENERATIONS": { collections: ["Sonic the Hedgehog"], released: "2024-10-25" },
  "LEGO Batman: The Videogame": { collections: ["Lego Batman"], released: "2008-09-23" },
  "LEGO Batman 3: Beyond Gotham": { collections: ["Lego Batman"], released: "2014-11-11" },
  "The LEGO Movie - Videogame": { collections: ["The LEGO Movie"], released: "2014-02-07" },
};
const names = [
  "BioShock 2", "BioShock Infinite", "BioShock", "BioShock Remastered", "BioShock 2 Remastered",
  "Watch Dogs: Legion", "Watch_Dogs", "Watch_Dogs 2", "Vampire Crawlers", "Vampire Survivors",
  "LIGHTNING RETURNS: FINAL FANTASY XIII", "Final Fantasy X / X-2: HD Remaster", "FINAL FANTASY XIII-2", "FINAL FANTASY XIII",
  "Final Fantasy VII", "FINAL FANTASY XV WINDOWS EDITION", "Final Fantasy IX",
  "SONIC X SHADOW GENERATIONS", "Sonic Heroes", "Sonic Adventure™ 2", "Sonic Frontiers", "Sonic Adventure DX",
  "LEGO® Batman™ 3: Beyond Gotham", "The LEGO® Movie - Videogame", "LEGO® Batman™: The Videogame", "LEGOⓇ Indiana Jones™: The Original Adventures",
  "Stardew Valley", "Hollow Knight",
];
const games = names.map((name, n) => ({ id: `g${n}`, name, release: null }));
const seriesOf = (game) => IGDB[cleanTitle(game.name)] ?? IGDB[cleanTitle(game.name).replace(/\s+/g, " ")];
const places = sagaPlaces(games, seriesOf);
const order = (saga) => games.filter((game) => places.get(game.id)?.saga === saga)
  .sort(sagaCompare(places, (a, b) => a.name.localeCompare(b.name))).map((game) => game.name);

test("BioShock and Watch Dogs go in the order they came out, remasters beside their original", () => {
  assert.deepEqual(order("bioshock"), ["BioShock", "BioShock Remastered", "BioShock 2", "BioShock 2 Remastered", "BioShock Infinite"]);
  assert.deepEqual(order("watch dogs"), ["Watch_Dogs", "Watch_Dogs 2", "Watch Dogs: Legion"]);
});

test("Vampire Survivors comes before its spin-off", () => {
  assert.deepEqual(order("vampire survivors"), ["Vampire Survivors", "Vampire Crawlers"]);
});

test("the Final Fantasy XIII trilogy stays together inside Final Fantasy", () => {
  assert.deepEqual(order("final fantasy"), [
    "Final Fantasy VII", "FINAL FANTASY XIII", "FINAL FANTASY XIII-2", "LIGHTNING RETURNS: FINAL FANTASY XIII",
    "Final Fantasy X / X-2: HD Remaster", "FINAL FANTASY XV WINDOWS EDITION", "Final Fantasy IX",
  ]);
});

test("Sonic goes by date, with the Adventure games side by side", () => {
  assert.deepEqual(order("sonic the hedgehog"), ["Sonic Adventure DX", "Sonic Adventure™ 2", "Sonic Heroes", "Sonic Frontiers", "SONIC X SHADOW GENERATIONS"]);
});

test("every LEGO game is one collection, «The LEGO…» and «LEGOⓇ» included", () => {
  assert.deepEqual(order("lego"), ["LEGO® Batman™: The Videogame", "LEGO® Batman™ 3: Beyond Gotham", "The LEGO® Movie - Videogame", "LEGOⓇ Indiana Jones™: The Original Adventures"]);
  assert.equal(places.has(games.find((game) => game.name === "Stardew Valley").id), false);
});

test("chapters read from the title", () => {
  assert.equal(chapter("BioShock", "bioshock"), 1);
  assert.equal(chapter("BioShock 2", "bioshock"), 2);
  assert.equal(chapter("Final Fantasy XIII-2", "final fantasy"), 13.2);
  assert.equal(chapter("BioShock Infinite", "bioshock"), null);
  assert.equal(cleanTitle("Watch_Dogs™ 2"), "Watch Dogs 2");
});

test("a game IGDB doesn't know joins the saga of a game it names", () => {
  const list = [
    { id: "a", name: "Sonic Adventure 2", release: null },
    { id: "b", name: "Sonic Heroes", release: null },
    { id: "c", name: "Sonic Adventure DX: Director's Cut", release: null },
    { id: "d", name: "Final Doom", release: null },
    { id: "e", name: "Final Fantasy VII", release: null },
    { id: "f", name: "FINAL FANTASY XIII", release: null },
  ];
  const where = sagaPlaces(list, (game) => IGDB[game.name]);
  assert.equal(where.get("c")?.saga, "sonic the hedgehog");
  assert.equal(where.get("c")?.group, where.get("a")?.group);
  assert.equal(where.has("d"), false);
});
