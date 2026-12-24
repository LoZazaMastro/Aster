import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import test from "node:test";
import { runInNewContext } from "node:vm";

// Drive the real guide listener, controlling the order in which the child window,
// the native host and the browser's layout callbacks report success or failure.
const source = readFileSync(new URL("./App.tsx", import.meta.url), "utf8");
const first = source.indexOf("let guideTicket:");
const listener = source.indexOf("async ({ payload: event }) =>", first);
const end = source.indexOf("})).then((remove)", listener);
assert.ok(first >= 0 && listener > first && end > listener);
const script = stripTypeScriptTypes(source.slice(first, source.indexOf("if (isTauri)", first))
  + "const receive = " + source.slice(listener, end + 1)
  + "; ({ receive, visible: () => visibleTicket })");

function setup({ denied = false, inline = true, layout = () => {} } = {}) {
  const state = { loaded: true, settings: {}, setupStep: null, overlay: null };
  const restores = [], main = [], children = new Map();
  let current, target;
  const clearControlCenterWindow = ticket => {
    if (ticket !== current) return;
    current = undefined;
    children.get(ticket)();
  };
  const { receive, visible } = runInNewContext(script, {
    cancelled: false, document: { hasFocus: () => false }, dashboardOpen: { current: false },
    useStore: { getState: () => state, setState: update => Object.assign(state, update) },
    closePanelOverlay: () => { state.overlay = null; },
    setControlCenterTarget: update => { target = typeof update === "function" ? update(target) : update; },
    makeControlCenterWindow: async (ticket, detach) => {
      if (denied) throw new Error("Cannot access the child document");
      current = ticket;
      children.set(ticket, detach);
      return { ticket };
    },
    clearControlCenterWindow, ownsControlCenterWindow: ticket => current === ticket,
    controlCenterPresented: child => layout(child, clearControlCenterWindow),
    invoke: async () => true,
    presentGuide: async ticket => { main.push(ticket); return inline; },
    restoreGuide: async (foreground, ticket) => restores.push({ foreground, ticket }),
    homeIntroPlaying: () => false, textEntryBlocksHome: () => false, shellGuideActive: { current: false },
    waitForNavigation() {}, markNativeGuidePresentation() {}, markControlCenterRequest() {},
    markControlCenterStep() {}, flushSync: run => run(), closeMusicStage() {}, api: { log() {} },
  });
  return { send: payload => receive({ payload }), visible, state, restores, main,
    pagehide: clearControlCenterWindow, target: () => target?.ticket };
}

test("pagehide before lostTicket releases only that popup, preserving the next Home", async () => {
  const app = setup();
  await app.send(11);
  app.pagehide(11);
  assert.equal(app.state.overlay, null);
  assert.deepEqual(app.restores, [{ foreground: false, ticket: 11 }]);
  await app.send(12);
  await app.send({ lostTicket: 11 });
  assert.equal(app.state.overlay, "menu");
  assert.equal(app.target(), 12);
  await app.send({ lostTicket: 12 });
  assert.equal(app.state.overlay, null);
  assert.equal(app.target(), undefined);
  assert.equal(app.restores.length, 1);
});

test("popup creation failure uses the main window and releases a failed fallback by ID", async () => {
  for (const inline of [true, false]) {
    const app = setup({ denied: true, inline });
    await app.send(21);
    assert.deepEqual(app.main, [21]);
    assert.equal(app.state.overlay, inline ? "menu" : null);
    assert.deepEqual(app.restores, inline ? [] : [{ foreground: false, ticket: 21 }]);
  }
});

test("a popup dismissed while measuring it is never marked visible", async () => {
  const app = setup({ layout: (child, close) => { close(child.ticket); app.state.overlay = null; } });
  await app.send(31);
  assert.equal(app.visible(), null);
  assert.equal(app.target(), undefined);
});
