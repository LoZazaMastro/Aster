import assert from "node:assert/strict";
import test from "node:test";
import { padPermissionAfterAnswer, padPermissionShown, padPermissionWantsTurn } from "./setupPadPermission.ts";

test("until Windows answers, the question holds the queue but shows nothing", () => {
  const state = { checked: false, needed: false, blocked: false };
  assert.equal(padPermissionWantsTurn(state), true);
  assert.equal(padPermissionShown(state, true), false);
});

test("a copy that already has the permission never shows it and lets the next sheets go", () => {
  const state = { checked: true, needed: false, blocked: false };
  assert.equal(padPermissionWantsTurn(state), false);
  assert.equal(padPermissionShown(state, true), false);
});

test("a copy without it shows it once it has its turn and nothing else owns the screen", () => {
  const state = { checked: true, needed: true, blocked: false };
  assert.equal(padPermissionShown(state, true), true);
  assert.equal(padPermissionShown(state, false), false);
});

test("behind an update, a setup or a launch it waits, still holding its place in the queue", () => {
  const state = { checked: true, needed: true, blocked: true };
  assert.equal(padPermissionWantsTurn(state), true);
  assert.equal(padPermissionShown(state, true), false);
});

test("after Not now, Accept, a refused or a closed Windows prompt it is gone for this run", () => {
  const after = { checked: true, blocked: false, ...padPermissionAfterAnswer() };
  assert.equal(padPermissionShown(after, true), false);
  assert.equal(padPermissionWantsTurn(after), false);
});
