import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import test from "node:test";
import { runInNewContext } from "node:vm";

// The real identity code of the cast row, run on its own: every call starts with a fresh session.
const file = readFileSync(new URL("./views/CinemaExtras.tsx", import.meta.url), "utf8");
const body = file.slice(file.indexOf("const ENTITIES"), file.indexOf("function Face("));
const script = stripTypeScriptTypes(body.replace(/^export /gm, ""));
const session = () => runInNewContext(`${script}\n({ creditPeople, personName, nameKey })`, {});

const film = (director, cast) => ({ id: "tt1", type: "movie", name: "Film", director, cast });
const keys = (people) => people.map((person) => person.key);
const unique = (people) => assert.equal(new Set(keys(people)).size, people.length, "one cell, one focus, per person");

test("names are decoded before they are compared or shown", () => {
  const { personName, nameKey } = session();
  assert.equal(personName("Beverly D&apos;Angelo"), "Beverly D'Angelo");
  assert.equal(personName("Beverly D&amp;apos;Angelo"), "Beverly D'Angelo");
  assert.equal(personName("Beverly D&#39;Angelo"), "Beverly D'Angelo");
  assert.equal(personName("Tom &unknown; & Jerry"), "Tom &unknown; & Jerry");
  assert.equal(nameKey("Beverly D&apos;Angelo"), nameKey("Beverly D’Angelo"));
  assert.equal(nameKey("Penélope Cruz"), "penelope cruz");
});

test("Beverly D'Angelo appears once, with the add-on's entity-encoded name merged", () => {
  const { creditPeople } = session();
  const people = creditPeople(film(["Jeremiah S. Chechik"], ["Chevy Chase", "Beverly D&apos;Angelo"]),
    [{ id: "Q234551", name: "Beverly D'Angelo", role: "cast", photo: "face" }]);
  unique(people);
  const beverly = people.filter((person) => person.name.includes("Angelo"));
  assert.equal(beverly.length, 1);
  assert.deepEqual([beverly[0].name, beverly[0].id, beverly[0].photo], ["Beverly D'Angelo", "Q234551", "face"]);
});

test("Destin Daniel Cretton and Destin Cretton are one director whose cell and focus never change", () => {
  const { creditPeople } = session();
  const meta = film(["Destin Daniel Cretton"], ["Tom Holland", "Zendaya"]);
  const before = creditPeople(meta);
  const linked = creditPeople(meta, [{ id: "Q15972939", name: "Destin Cretton", role: "director", photo: "face" },
    { id: "Q2023710", name: "Tom Holland", role: "cast", character: "Spider-Man" }]);
  const named = creditPeople(meta, [{ id: "Q15972939", name: "Destin Cretton", role: "director", photo: "face" },
    { id: "Q15972939", name: "Destin Daniel Cretton", role: "director", photo: "face" }]);
  for (const people of [before, linked, named]) {
    unique(people);
    assert.equal(people.filter((person) => person.role === "director").length, 1);
    assert.equal(people[0].key, "director:destin daniel cretton");
  }
  assert.deepEqual(keys(linked).slice(0, 3), keys(before));
  assert.equal(linked[0].id, "Q15972939");
});

test("a later confirmation folds a cell that turned out to be the same person", () => {
  const { creditPeople } = session();
  // The title's own page lists a spelling that no rule links; the name lookup then confirms it.
  const people = creditPeople(film(["Jon Watts"], []), [{ id: "Q5", name: "Jonathan Watts Jr", role: "director" },
    { id: "Q5", name: "Jon Watts", role: "director", photo: "face" }]);
  unique(people);
  assert.equal(people.filter((person) => person.id === "Q5").length, 1);
  assert.equal(people[0].photo, "face");
});

test("homonyms stay two people, and a variant is trusted only when one credit fits", () => {
  const { creditPeople } = session();
  const twins = creditPeople(film([], ["John Smith"]), [{ id: "Q1", name: "John Smith", role: "cast" },
    { id: "Q2", name: "John Smith", role: "cast", character: "Other" }]);
  unique(twins);
  assert.deepEqual(Array.from(twins, (person) => person.id), ["Q1", "Q2"]);
  const two = creditPeople(film([], ["Anna Maria Rossi", "Anna Lucia Rossi"]), [{ id: "Q3", name: "Anna Rossi", role: "cast" }]);
  unique(two);
  assert.equal(two.length, 3, "an ambiguous variant becomes its own cell rather than a guess");
});

test("a director who also plays keeps both roles in one cell", () => {
  const { creditPeople } = session();
  const people = creditPeople(film(["Clint Eastwood"], ["Clint Eastwood", "Gene Hackman"]),
    [{ id: "Q43203", name: "Clint Eastwood", role: "cast", character: "William Munny" }]);
  unique(people);
  assert.equal(people.length, 2);
  assert.deepEqual([people[0].role, people[0].character, people[0].id], ["director", "William Munny", "Q43203"]);
});

test("everyone has a cell at once, even with no face, role or entity", () => {
  const { creditPeople } = session();
  const people = creditPeople(film([], ["Nobody Known", "  ", "Someone &amp; Co"]));
  unique(people);
  assert.deepEqual(Array.from(people, (person) => [person.name, person.id, person.key]),
    [["Nobody Known", undefined, "cast:nobody known"], ["Someone & Co", undefined, "cast:someone co"]]);
});

test("the same person keeps the same face on another title, homonyms excepted", () => {
  const { creditPeople } = session();
  creditPeople(film(["Destin Daniel Cretton"], ["Tom Holland"]),
    [{ id: "Q2023710", name: "Tom Holland", role: "cast", photo: "tom.jpg" },
      { id: "Q10", name: "Chris Evans", role: "cast" }, { id: "Q11", name: "Chris Evans", role: "cast" }]);
  const odyssey = creditPeople(film(["Christopher Nolan"], ["Matt Damon", "Tom Holland", "Chris Evans"]),
    [{ id: "Q175535", name: "Matt Damon", role: "cast", photo: "matt.jpg" }]);
  const tom = odyssey.find((person) => person.name === "Tom Holland");
  assert.deepEqual([tom.id, tom.photo], ["Q2023710", "tom.jpg"]);
  assert.equal(odyssey.find((person) => person.name === "Chris Evans").id, undefined);
});

test("the row opens every cell and the sheet closes back on that cell", () => {
  assert.match(file, /const id = attrs && onOpen \? `person:\$\{person\.key\}` : undefined;/);
  assert.match(file, /<li key=\{person\.key\}>/);
  const tab = readFileSync(new URL("./views/StreamingTab.tsx", import.meta.url), "utf8");
  assert.match(tab, /usePersonTitles\(personPopup, current\?\.meta\.id\)/);
  assert.equal((tab.match(/closeCollection\(`person:\$\{personPopup\.key\}`/g) ?? []).length, 2);
});
