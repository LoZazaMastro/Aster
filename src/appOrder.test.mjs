import assert from "node:assert/strict";
import test from "node:test";
import { appStarting, compareAppsByUse, stampAppUse } from "./appOrder.ts";

const byName = (a, b) => a.name.localeCompare(b.name, "en");
const shelf = (apps) => [...apps].sort((a, b) => compareAppsByUse(a, b, byName)).map((app) => app.name);

test("the app used last leads the Apps shelf, whatever its name", () => {
  const apps = [
    { id: "a", name: "Amazon Music", lastPlayed: 100 },
    { id: "s", name: "Spotify", lastPlayed: 300 },
    { id: "y", name: "YouTube", lastPlayed: 200 },
    { id: "b", name: "Brave" },
    { id: "c", name: "Chrome" },
  ];
  // Never opened apps follow the used ones, by name.
  assert.deepEqual(shelf(apps), ["Spotify", "YouTube", "Amazon Music", "Brave", "Chrome"]);
  // Opening YouTube puts it first at once, without waiting for the library to be read again.
  assert.deepEqual(shelf(stampAppUse(apps, "y", 400)), ["YouTube", "Spotify", "Amazon Music", "Brave", "Chrome"]);
  // An app never used before goes first too.
  assert.deepEqual(shelf(stampAppUse(apps, "c", 400))[0], "Chrome");
});

test("a stamp never moves an app's last use back in time", () => {
  const apps = [{ id: "s", name: "Spotify", lastPlayed: 500 }];
  assert.equal(stampAppUse(apps, "s", 400)[0].lastPlayed, 500);
  assert.equal(stampAppUse(apps, "s", 600)[0].lastPlayed, 600);
  assert.equal(stampAppUse(apps, "other", 600)[0], apps[0]);
});

test("the cover spins only while the app's program hasn't appeared", () => {
  assert.equal(appStarting([{ id: "s", detected: false }], "s"), true);
  assert.equal(appStarting([{ id: "s", detected: true }], "s"), false);
  assert.equal(appStarting([{ id: "y", detected: false }], "s"), false);
  assert.equal(appStarting([], "s"), false);
});
