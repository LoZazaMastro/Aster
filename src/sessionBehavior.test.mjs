import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";
import { stripTypeScriptTypes } from "node:module";
import { create } from "zustand";

const read = file => readFileSync(new URL(file, import.meta.url), "utf8");
const plain = file => stripTypeScriptTypes(read(file).replace(/^import .*$/gm, "").replace(/^export /gm, ""));

test("receiver dropouts and alternating charge samples do not replay controller notices", () => {
  const timers = new Map(), notifications = [];
  let time = 0, serial = 0, sequence = 0;
  const window = {
    setTimeout(fn, ms) { timers.set(++serial, { fn, at: time + ms }); return serial; },
    clearTimeout(id) { timers.delete(id); },
  };
  function tick(ms) {
    time += ms;
    for (const [id, task] of timers) if (task.at <= time) { timers.delete(id); task.fn(); }
  }
  const api = runInNewContext(plain("controllerNotice.ts") + "\n({controllersChanged,controllerNoticesReady})",
    { window, Date: { now: () => time }, nativePadProfile: () => ({}), notify: (...a) => notifications.push(a) });
  const pad = (id, charging = false) => ({ id, vendorId: 1, productId: 2, name: "EasySMX",
    battery: { kind: "percent", percent: 40, charging } });
  const report = (...pads) => api.controllersChanged({ available: true, sequence: sequence++, pads });
  api.controllerNoticesReady();
  report(pad(1)); tick(500);
  for (let id = 2; id < 20; id++) {
    report(); tick(200); report(pad(id)); tick(800);
  }
  for (let i = 0; i < 12; i++) { report(pad(19, !!(i % 2))); tick(1000); }
  assert.equal(notifications.length, 1);
  report(pad(19)); report(pad(19), pad(20)); tick(2500);
  assert.equal(notifications.length, 2);
  report(pad(19), pad(20, true)); tick(3000);
  assert.equal(notifications.length, 3);
  report(pad(19)); tick(7000); report(pad(19), pad(21));
  assert.equal(notifications.length, 3);
  tick(2500);
  assert.equal(notifications.length, 4);
});

test("YouTube TV ignores clicks, simulated moves and touch, resets on reuse", () => {
  const handlers = {}, attrs = new Set(), messages = [];
  const window = {};
  window.top = window;
  const consent = { src: "https://consent.youtube.com/m", contentWindow: {
    postMessage(data, origin) { messages.push([data, origin]); },
  } };
  const root = { append(el) { el.isConnected = true; }, hasAttribute: key => attrs.has(key),
    toggleAttribute(key, state) { state ? attrs.add(key) : attrs.delete(key); } };
  const timers = new Map();
  let nextTimer = 1;
  const documentHandlers = {};
  runInNewContext(read("../src-tauri/src/youtube_site_navigation.js").split("    function visible(")[0] + "})();", {
    location: { hostname: "www.youtube.com", pathname: "/tv" },
    window, URL, Date, document: { documentElement: root, createElement: () => ({}), querySelectorAll: () => [consent],
      addEventListener(name, fn) { documentHandlers[name] = fn; } },
    MutationObserver: class { disconnect() {} observe() {} },
    setTimeout(fn) { timers.set(nextTimer, fn); return nextTimer++; },
    clearTimeout(id) { timers.delete(id); },
    addEventListener(name, fn) {
      const previous = handlers[name];
      handlers[name] = event => { previous?.(event); fn(event); };
    },
  });
  const rest = () => { const pending = [...timers.values()]; timers.clear(); pending.forEach(fn => fn()); };
  const move = { pointerType: "mouse", isTrusted: true, movementX: 5 };
  handlers.pointermove({ ...move, isTrusted: false });
  handlers.pointermove({ ...move, pointerType: "touch" });
  handlers.pointermove({ ...move, movementX: 0 });
  // A one-pixel nudge of a mouse left on the sofa is not a hand on it.
  handlers.pointermove({ ...move, movementX: 1 });
  assert.equal(attrs.size, 1);
  handlers.pointermove(move);
  assert.equal(attrs.size, 0);
  // Left alone, the mouse loses its pointer again, as everywhere else in Aster.
  rest();
  assert.equal(attrs.size, 1);
  handlers.pointermove(move);
  assert.equal(attrs.size, 0);
  handlers["aster-viewer-show"]();
  assert.equal(attrs.size, 1);
  assert.deepEqual(messages, [["aster-youtube-hide-consent-pointer", "https://consent.youtube.com"]]);
  handlers.pointermove(move);
  handlers.keydown();
  assert.equal(attrs.size, 1);
  assert.equal(messages.length, 2);
  // Pages inside the TV app, the player going full screen and focus coming back keep it hidden.
  for (const event of ["hashchange", "popstate", "focus"]) {
    handlers.pointermove(move);
    assert.equal(attrs.size, 0);
    handlers[event]();
    assert.equal(attrs.size, 1);
  }
  for (const event of ["fullscreenchange", "visibilitychange"]) {
    handlers.pointermove(move);
    documentHandlers[event]();
    assert.equal(attrs.size, 1);
  }
});

test("soundbites and themes run together, without overlapping duplicate theme jobs", async () => {
  const api = runInNewContext(plain("backgroundBatches.ts") + "\n({enqueueBatch,useBatchQueue})", {
    create, AbortController, finishBatchNotice() {}, t: s => s,
  });
  const done = {};
  for (const key of ["gameThemesDownload", "gameThemesStream", "gameSoundbitesDownload"])
    api.enqueueBatch(key, key, {}, () => new Promise(resolve => { done[key] = resolve; }));
  const state = key => api.useBatchQueue.getState().jobs[key].phase;
  assert.equal(state("gameThemesStream"), "queued");
  assert.equal(state("gameSoundbitesDownload"), "running");
  assert.equal(state("gameThemesDownload"), "running");
  done.gameThemesDownload("complete");
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(state("gameThemesStream"), "running");
  done.gameThemesStream("complete");
  done.gameSoundbitesDownload("complete");
});
