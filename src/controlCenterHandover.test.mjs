import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import test from "node:test";
import { runInNewContext } from "node:vm";

// Runs the real close path of the separate Control Center window with the native restore
// replaced by promises the test settles, to replay presses that arrive while a game is handed back.
const file = readFileSync(new URL("./controlCenterWindow.ts", import.meta.url), "utf8");
const body = file.slice(file.indexOf("type PanelWindow"));
const script = stripTypeScriptTypes(body.replace(/^export /gm, ""));

function harness() {
  const restores = [], toasts = [];
  let overlay = "menu";
  const store = { getState: () => ({ overlay }), setState(next) {
    const value = typeof next === "function" ? next({ overlay }) : next;
    if ("overlay" in value) overlay = value.overlay;
  } };
  const restoreGuide = (restore, ticket) => new Promise(resolve => restores.push({ restore, ticket, resolve }));
  const timers = { setTimeout: () => 1, clearTimeout() {} };
  const api = runInNewContext(script + `
    ;({ requestControlCenterWindowClose, completeControlCenterWindowClose, reversePanelExit,
        open(ticket) {
          const child = { closed: false, close() { this.closed = true; }, removeEventListener() {} };
          const opened = { ticket, child, target: {}, detached: 0, detach() { this.detached++; },
            dispose() { child.close(); } };
          panel = opened;
          return opened;
        },
        current: () => panel?.ticket })`, {
    flushSync: fn => fn(), restoreGuide, invoke: async () => {}, t: text => text,
    toast: text => toasts.push(text), useStore: store, markControlCenterStep() {}, bindPanelInput: () => () => {},
    window: timers, performance: { now: () => 0 }, Promise, Event: class {},
  });
  const settle = () => new Promise(resolve => setImmediate(resolve));
  return { api, restores, toasts, settle, setOverlay: value => { overlay = value; } };
}

test("a panel opened while the previous one hands the game back closes on its own", async () => {
  const { api, restores, toasts, settle, setOverlay } = harness();
  api.open(9);
  assert.equal(api.requestControlCenterWindowClose(true), true);
  api.completeControlCenterWindowClose();
  await settle();
  assert.deepEqual(restores.map(r => r.ticket), [9]);

  // Home during the hand-back: the native side ends it and a new window takes over.
  const next = api.open(10);
  setOverlay("menu");
  assert.equal(api.requestControlCenterWindowClose(true), true);
  api.completeControlCenterWindowClose();
  await settle();
  assert.deepEqual(restores.map(r => r.ticket), [9, 10], "the new panel's own close reaches the native restore");

  // The superseded restore reports no failure and leaves the new panel alone.
  restores[0].resolve(true);
  await settle();
  assert.deepEqual(toasts, []);
  assert.equal(next.child.closed, false);
  restores[1].resolve(true);
  await settle();
  assert.equal(next.child.closed, true);
  assert.equal(api.current(), undefined);
});

test("rapid open and close cycles never leave a close held by an older one", async () => {
  const { api, restores, toasts, settle, setOverlay } = harness();
  for (let ticket = 1; ticket <= 10; ticket++) {
    api.open(ticket);
    setOverlay("menu");
    assert.equal(api.requestControlCenterWindowClose(true), true);
    api.completeControlCenterWindowClose();
    await settle();
    assert.equal(restores.at(-1).ticket, ticket);
  }
  // Older hand-backs end in any order once newer panels exist.
  for (const restore of restores.slice(0, -1).reverse()) restore.resolve(true);
  restores.at(-1).resolve(true);
  await settle();
  assert.deepEqual(toasts, []);
  assert.equal(api.current(), undefined);
});

test("a second close press during the same close is absorbed, not queued", async () => {
  const { api, restores, settle } = harness();
  api.open(3);
  api.requestControlCenterWindowClose(true);
  api.completeControlCenterWindowClose();
  assert.equal(api.requestControlCenterWindowClose(true), true);
  api.completeControlCenterWindowClose();
  await settle();
  assert.equal(restores.length, 1);
  assert.equal(api.reversePanelExit(), true, "Home during the hand-back of the same panel opens nothing twice");
  restores[0].resolve(true);
  await settle();
});

test("a game that really does not come back is still reported", async () => {
  const { api, restores, toasts, settle } = harness();
  api.open(4);
  api.requestControlCenterWindowClose(true);
  api.completeControlCenterWindowClose();
  await settle();
  restores[0].resolve(false);
  await settle();
  assert.deepEqual(toasts, ["Could not return to the game"]);
  assert.deepEqual(restores.map(r => [r.ticket, r.restore]), [[4, true], [4, false]]);
  restores[1].resolve(false);
  await settle();
});

test("the restore loop treats a superseded return as handed over", () => {
  const guide = readFileSync(new URL("../src-tauri/src/guide.rs", import.meta.url), "utf8");
  assert.match(guide, /if result\.is_none\(\) \{[^}]*return Ok\(owner\.is_some_and\(native::superseded\)\);/);
  assert.match(guide, /let mut owner = request_id\.or_else\(native::current_request\);/);
  assert.match(guide, /supersedes_return\(game_panel, p\.phase == Phase::Returning, p\.detached\) && take_return\(app, p\)/);
});
