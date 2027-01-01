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
  const restores = [], toasts = [], commands = [];
  let overlay = "menu";
  const store = { getState: () => ({ overlay }), setState(next) {
    const value = typeof next === "function" ? next({ overlay }) : next;
    if ("overlay" in value) overlay = value.overlay;
  } };
  const restoreGuide = (restore, ticket, showMain = false) => new Promise(resolve => restores.push({ restore, ticket, showMain, resolve }));
  const timers = { setTimeout: () => 1, clearTimeout() {} };
  const api = runInNewContext(script + `
    ;({ ownsControlCenterWindow, clearControlCenterWindow, requestControlCenterWindowClose, completeControlCenterWindowClose, reversePanelExit,
        trackControlCenterSurface, useControlCenterPresent,
        open(ticket) {
          const child = { closed: false, close() { this.closed = true; }, removeEventListener() {} };
          const opened = { ticket, child, target: {}, detached: 0, detach() { this.detached++; },
            dispose() { child.close(); } };
          panel = opened;
          return opened;
        },
        current: () => panel?.ticket })`, {
    flushSync: fn => fn(), useSyncExternalStore: (_, read) => read(), restoreGuide,
    invoke: async (name, args) => commands.push([name, args.releasedTicket]), t: text => text,
    toast: text => toasts.push(text), useStore: store, markControlCenterStep() {}, bindPanelInput: () => () => {},
    window: timers, performance: { now: () => 0 }, Promise, Event: class {},
  });
  const settle = () => new Promise(resolve => setImmediate(resolve));
  return { api, restores, toasts, commands, settle, setOverlay: value => { overlay = value; } };
}

test("the license stays suspended through a Center fade, reopening and detached input hand-back", async () => {
  const { api, restores, settle } = harness();
  const leave = api.trackControlCenterSurface();
  const reopened = api.trackControlCenterSurface();
  leave();
  assert.equal(api.useControlCenterPresent(), true);
  reopened();
  assert.equal(api.useControlCenterPresent(), false);
  api.open(7);
  const unmount = api.trackControlCenterSurface();
  api.requestControlCenterWindowClose(true);
  unmount();
  api.completeControlCenterWindowClose();
  await settle();
  assert.equal(api.useControlCenterPresent(), true, "the native panel still owns input after its content unmounts");
  restores[0].resolve(true);
  await settle();
  assert.equal(api.useControlCenterPresent(), false);
});

test("a late focus loss cannot tear down the new panel or a promoted dashboard", () => {
  const { api } = harness();
  const panel = api.open(7);
  api.clearControlCenterWindow(6);
  assert.equal(panel.child.closed, false);
  assert.equal(api.ownsControlCenterWindow(7), true);
  api.clearControlCenterWindow(7);
  assert.equal(panel.child.closed, true);
  assert.equal(api.ownsControlCenterWindow(7), false);
});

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

test("opening a Discord contact or Settings hands focus to main atomically inside restoreGuide", async () => {
  const { api, restores, toasts, commands, settle } = harness();
  let opened = 0;
  api.open(7);
  api.requestControlCenterWindowClose(false, () => { opened++; }, true);
  api.completeControlCenterWindowClose();
  await settle();
  restores[0].resolve(false);
  await settle();
  assert.equal(opened, 1);
  assert.deepEqual(toasts, []);
  assert.deepEqual(restores.map(r => [r.ticket, r.restore, r.showMain]), [[7, false, true], [7, false, true]]);
  restores[1].resolve(true);
  await settle();
  assert.equal(opened, 1);
  assert.deepEqual(commands, []);
});

test("a late contact release does not put the main window over the reopened popup", async () => {
  for (const retry of [false, true]) {
    const { api, restores, commands, settle, setOverlay } = harness();
    api.open(7);
    api.requestControlCenterWindowClose(false, () => {}, true);
    api.completeControlCenterWindowClose();
    await settle();
    if (retry) {
      restores[0].resolve(false);
      await settle();
    }
    api.open(8);
    setOverlay("menu");
    restores.at(-1).resolve(true);
    await settle();
    assert.deepEqual(commands, []);
    assert.equal(api.current(), 8);
  }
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
  const restore = guide.slice(guide.indexOf("async fn restore_request("));
  assert.match(restore, /let owner = restore_owner\(request_id, native::current_request\(\)\);[\s\S]*?wait_for_release\(\)\.await;/);
  assert.match(restore, /let current = native::current_request\(\);[\s\S]*?if current != owner \{ return None; \}/);
  assert.match(guide, /supersedes_return\(p\.phase, p\.detached, p\.dashboard, p\.login\.is_some\(\)\) && take_return\(app, p\)/);
  assert.match(guide, /phase == Phase::Returning && detached && !dashboard && !login/);
  const appReturn = guide.match(/let target = if p\.game\.is_none\(\) \{([\s\S]*?)original\s+\} else \{/);
  assert.ok(appReturn);
  assert.match(appReturn[1], /reclaim_app_window\(p\.previous, p\.surface, p\.previous_creation,/);
  assert.doesNotMatch(appReturn[1], /main_windows\(/);
  // Leaving a detached popup for main (e.g. Settings) must focus main before destroying the popup,
  // so Windows never briefly restores foreground to the game underneath.
  const detachedStart = guide.indexOf("if request.detached {");
  const detachedRestore = guide.slice(detachedStart, guide.indexOf("let Some(window) = app.get_window(\"main\")", detachedStart));
  assert.match(detachedRestore, /if show_main && !restore_foreground \{\s*focus_main_window\(app, request\.cloaked\);[\s\S]*?if let Some\(window\) = app\.get_webview_window\(PANEL_WINDOW\) \{ let _ = window\.destroy\(\); \}/);
});

// The inline panel uses separate Home and menu handlers. Hold their IPC calls
// here so a second input or a new presentation can arrive before a reply.
function mainPanel() {
  const part = (file, first, last) => {
    const source = readFileSync(new URL(file, import.meta.url), "utf8");
    const start = source.indexOf(first);
    const end = source.indexOf(last, start);
    assert.ok(start !== -1 && end > start, file);
    return source.slice(start, end).replace(/^export /gm, "");
  };
  const handlers = stripTypeScriptTypes([
    part("./asterApi.ts", "let guide:", "export type Track"),
    part("./App.tsx", "let mainFocused = document.hasFocus()", "setHomeHandler("),
    part("./components/QuickMenu.tsx", "const leave = (action?", "// The same game"),
    part("./components/ControlCenterWidgets.tsx", "const open = (dm?: string", "const select = (f: DiscordFace"),
    "({ presentGuide, handleHome, leave, open })",
  ].join("\n"));
  const restores = [], notices = [], people = [];
  const state = { overlay: "menu", settings: {}, loaded: true, setupStep: null };
  const api = runInNewContext(handlers, {
    document: { hasFocus: () => true }, performance, isTauri: true,
    useStore: { getState: () => state }, useMusic: { getState: () => ({}) },
    homeIntroPlaying: () => false, textEntryBlocksHome: () => false, shellGuideActive: { current: false },
    returningPanel: { current: false }, dashboardOpen: { current: false }, setDashboard() {},
    reversePanelExit: () => false, requestControlCenterWindowClose: () => false,
    closePanelOverlay: () => { state.overlay = null; }, sound: { open() {} }, api: { log() {} },
    closeMusicStage() {}, openDiscordTab() {}, queueDiscordPerson: id => people.push(id), t: x => x, toast: text => notices.push(text),
    invoke(name, { restoreForeground, requestId }) {
      if (name === "guide_present") return Promise.resolve(true);
      assert.equal(name, "guide_restore");
      return new Promise(resolve => restores.push({ restoreForeground, requestId, resolve }));
    },
  });
  return { ...api, restores, notices, people, state, settle: () => new Promise(resolve => setImmediate(resolve)) };
}

test("Home, Back and a Discord contact share a single inline return", async () => {
  for (const [first, second] of [["handleHome", "leave"], ["leave", "handleHome"], ["handleHome", "open"]]) {
    const panel = mainPanel();
    await panel.presentGuide(7);
    panel[first]();
    if (second === "open") panel.open(undefined, "22222222222222222");
    else panel[second]();
    assert.equal(panel.restores.length, 1);
    assert.equal(panel.restores[0].requestId, 7);
    panel.restores[0].resolve(true);
    await panel.settle();
    assert.equal(panel.state.overlay, null);
    assert.deepEqual(panel.notices, []);
    assert.deepEqual(panel.people, []);
  }
});

test("a reopened panel accepts a contact before the previous Home reply arrives", async () => {
  const panel = mainPanel();
  await panel.presentGuide(7);
  panel.handleHome();
  await panel.presentGuide(8);
  panel.open(undefined, "22222222222222222");
  panel.restores[0].resolve(false);
  await panel.settle();
  assert.deepEqual(panel.restores.map(r => [r.requestId, r.restoreForeground]), [[7, true], [8, false]]);
  panel.restores[1].resolve(true);
  await panel.settle();
  assert.deepEqual(panel.people, ["22222222222222222"]);
  assert.deepEqual(panel.notices, []);
});

test("a real inline return failure warns once and releases only its own ticket", async () => {
  const panel = mainPanel();
  await panel.presentGuide(7);
  panel.handleHome();
  panel.leave();
  panel.restores[0].resolve(false);
  await panel.settle();
  assert.deepEqual(panel.restores.map(r => [r.requestId, r.restoreForeground]), [[7, true], [7, false]]);
  panel.restores[1].resolve(true);
  await panel.settle();
  assert.deepEqual(panel.notices, ["Could not return to the game"]);
  await panel.presentGuide(8);
  panel.state.overlay = "menu";
  panel.open(undefined, "22222222222222222");
  panel.restores[2].resolve(true);
  await panel.settle();
  assert.deepEqual(panel.people, ["22222222222222222"]);
});
