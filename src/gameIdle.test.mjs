import test from "node:test";
import assert from "node:assert/strict";
import { gameBusy, scheduleWhenGameIdle, setGameBusy, waitForGameIdle } from "./gameIdle.ts";

test("a second launch retains idle work and the last exit resumes it exactly once", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  await waitForGameIdle();
  assert.equal(gameBusy(), false);
  setGameBusy(true);
  const completed = [];
  const first = waitForGameIdle().then(() => completed.push("covers"));
  setGameBusy(true);
  t.mock.timers.tick(10000);
  assert.equal(gameBusy(), true);
  setGameBusy(false);
  const second = waitForGameIdle().then(() => completed.push("roms"));
  t.mock.timers.tick(2499);
  setGameBusy(true);
  t.mock.timers.tick(10000);
  await Promise.resolve();
  assert.deepEqual(completed, []);
  setGameBusy(false);
  t.mock.timers.tick(2000);
  setGameBusy(false);
  t.mock.timers.tick(500);
  await Promise.all([first, second]);
  assert.equal(gameBusy(), false);
  assert.deepEqual(completed, ["covers", "roms"]);
});

test("a launch in the same tick as release prevents stale work", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  setGameBusy(true);
  let ran = false;
  const job = waitForGameIdle().then(() => { ran = true; });
  setGameBusy(false);
  t.mock.timers.tick(2500);
  setGameBusy(true);
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(ran, false);
  setGameBusy(false);
  t.mock.timers.tick(2500);
  await job;
  assert.equal(ran, true);
});

test("an obsolete view never rebuilds its cover list after the game", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const scans = [];
  const cancel = scheduleWhenGameIdle(600, () => scans.push("old"));
  setGameBusy(true);
  t.mock.timers.tick(1000);
  cancel();
  scheduleWhenGameIdle(600, () => scans.push("current"));
  t.mock.timers.tick(1000);
  assert.deepEqual(scans, []);
  setGameBusy(false);
  t.mock.timers.tick(2500);
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(scans, ["current"]);
});
