import { test } from "node:test";
import assert from "node:assert/strict";
import { activeDownload, downloadLease } from "./downloadActivity.ts";

test("RS keeps the system awake through the final install and until the last transfer ends", () => {
  for (const id of ["install:steam:123", "install:gog:123", "install:epic:game", "install:gamepass:game",
    "stremio:movie", "stremio:episode", "theme:game", "soundbite:game", "batch:texturesDownload",
    "batch:coverVertical", "batch:coverSquare", "batch:gameSoundbitesDownload", "batch:gameThemesDownload",
    "batch:missingLogos", "batch:missingBackgrounds", "batch:curtainBackgrounds",
    "textures:game", "emulator:system"]) {
    const kind = /^(textures|emulator):/.test(id) ? "batch" : id.split(":")[0];
    for (const state of ["queued", "running", "processing", "paused", "stopping"]) {
      assert.equal(activeDownload({ id, state, kind }), ["running", "processing"].includes(state), id + " " + state);
    }
  }
  for (const id of ["batch:artistSearch", "batch:refreshMusic"]) {
    const row = { id, kind: "batch", state: "running" };
    assert.equal(activeDownload({ ...row, downloading: true }), true);
    assert.equal(activeDownload({ ...row, downloading: false }), false);
  }
  const jobs = [{ id: "install:gog:1", kind: "install", state: "paused" },
    { id: "stremio:episode", kind: "stremio", state: "running" }];
  assert.equal(jobs.some(activeDownload), true);
  jobs.pop();
  assert.equal(jobs.some(activeDownload), false);
});

test("local work and streaming links in RS do not count as downloads", () => {
  for (const id of ["backup:user", "move:steam:123", "cache:library", "uninstall:steam:123",
    "batch:gameThemesStream", "batch:refreshMusic"]) {
    const kind = id.startsWith("move:") ? "batch" : id.split(":")[0];
    assert.equal(activeDownload({ id, kind, state: "running" }), false);
  }
});

test("renewals stop immediately and release stays ordered across quick toggles", async t => {
  t.mock.timers.enable({ apis: ["setInterval"] });
  const calls = [];
  const start = downloadLease(async active => { calls.push(active); });
  const stop = start();
  t.mock.timers.tick(20_000);
  stop();
  t.mock.timers.tick(80_000);
  start()();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(calls, [true, true, true, false, true, false]);
});

test("an unconfirmed film releases the request, recovery renews without restarting RS", async t => {
  t.mock.timers.enable({ apis: ["setInterval"] });
  const calls = [];
  let fresh = true;
  const start = downloadLease(async active => { calls.push(active); });
  const stop = start(() => fresh);
  fresh = false;
  t.mock.timers.tick(10_000);
  fresh = true;
  t.mock.timers.tick(10_000);
  stop();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(calls, [true, false, true, false]);
});
