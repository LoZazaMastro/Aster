import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { runInNewContext } from "node:vm";

function load(file, api, context = {}) {
  const script = readFileSync(new URL(file, import.meta.url), "utf8")
    .replace(/^(?:import |export type \{).*$/gm, "").replace(/^export /gm, "");
  return runInNewContext(stripTypeScriptTypes(script) + "\n({" + api + "})", context);
}

function harness(startup = false) {
  let now = 0, serial = 0, sequence = 0;
  const tasks = new Map(), notices = [], warnings = [];
  const { applyControllerBatteries } = load("controllerBatteryState.ts", "applyControllerBatteries");
  const { nativePadProfile } = load("padProfiles.ts", "nativePadProfile");
  const api = load("controllerNotice.ts", "controllersChanged,controllerNoticesReady,controllerAnnouncedSince", {
    nativePadProfile, Date: { now: () => now },
    notify: ({ key }, tone, category, preview, opts) => notices.push({ at: now, key, silent: opts.silent, id: opts.controller.padId }),
    window: {
      setTimeout(fn, ms) { tasks.set(++serial, { fn, at: now + ms }); return serial; },
      clearTimeout(key) { tasks.delete(key); },
    },
  });
  const tick = ms => {
    const end = now + ms;
    for (;;) {
      const due = [...tasks].filter(([, task]) => task.at <= end).sort((a, b) => a[1].at - b[1].at)[0];
      if (!due) break;
      tasks.delete(due[0]);
      now = due[1].at;
      due[1].fn();
    }
    now = end;
  };
  const emit = state => {
    const changed = api.controllersChanged(state);
    for (const pad of applyControllerBatteries(state, nativePadProfile)) {
      if (!changed.has(pad.id)) warnings.push(pad.id);
    }
  };
  api.controllerNoticesReady();
  if (!startup) tick(500);
  return {
    notices, warnings, tick, emit, since: api.controllerAnnouncedSince,
    report(...pads) { emit({ sequence: ++sequence, available: true, pads }); },
    ids: () => notices.map(event => event.id),
  };
}
const percent = (level, charging = false) => ({ kind: "percent", percent: level, charging, source: "sdl" });
const pad = (id, properties = {}) => ({
  id, vendorId: 0x045e, productId: 0x028e, name: "EasySMX", family: "xbox", model: "xbox360",
  virtual: false, battery: percent(50), ...properties,
});

test("repeated receiver replacement without USB identifiers or a name is a single notice", () => {
  const h = harness();
  for (let id = 1; id <= 24; id++) {
    h.report(pad(id, { vendorId: id % 2 ? null : 0, productId: null, name: null }));
    h.tick(700); h.report(); h.tick(300);
  }
  assert.deepEqual(h.ids(), [1]);
});

test("an identical low battery reading after a delayed reconnect stays quiet, then re-arms", () => {
  const h = harness();
  h.report(pad(1, { battery: percent(10) }));
  for (let id = 2; id <= 18; id++) {
    h.report(); h.tick(200);
    h.report(pad(id, { battery: { kind: "unknown" } }));
    h.tick(300); h.report(pad(id, { battery: percent(10) })); h.tick(500);
  }
  assert.deepEqual(h.ids(), [1]);
  assert.deepEqual(h.warnings, []);
  h.report(pad(18, { battery: percent(27) })); h.tick(100);
  h.report(pad(18, { battery: percent(20) }));
  assert.deepEqual(h.warnings, [18]);
});

test("a short overlap at low charge does not fire a separate battery warning", () => {
  const h = harness();
  const a = pad(1), b = pad(2, { battery: percent(10) });
  h.report(a); h.tick(500); h.report(a, b); h.tick(2499); h.report(b); h.tick(5000);
  assert.deepEqual(h.ids(), [1]);
  assert.deepEqual(h.warnings, []);
});

test("a real second pad is announced exactly once, including a third after the first two", () => {
  const h = harness();
  const a = pad(1), b = pad(2), c = pad(3);
  h.report(a, b, c); h.tick(2499);
  assert.deepEqual(h.ids(), [1]);
  h.tick(1);
  assert.deepEqual(h.ids(), [1, 2, 3]);
  h.report(a, c); h.tick(100); h.report(a, c, pad(4)); h.tick(10000);
  assert.deepEqual(h.ids(), [1, 2, 3]);
});

test("two identical controllers arriving before startup can settle into one", () => {
  const h = harness(true);
  h.report(pad(1), pad(2)); h.tick(499);
  assert.equal(h.notices.length, 0);
  h.tick(1); h.report(pad(2)); h.tick(10000);
  assert.deepEqual(h.ids(), [1]);
  assert.equal(h.notices[0].silent, false);
});

test("an absent controller is eligible again at six seconds, including a reused ID", () => {
  const h = harness();
  h.report(pad(1)); h.report(); h.tick(5999); h.report(pad(2)); h.tick(200);
  assert.deepEqual(h.ids(), [1]);
  h.report(); h.tick(6000); h.report(pad(2)); h.tick(5000);
  assert.deepEqual(h.ids(), [1, 2]);
});

test("same product with incomplete vendor information keeps its name, a conflicting VID is distinct", () => {
  const h = harness();
  h.report(pad(1)); h.report(); h.tick(200);
  h.report(pad(2, { name: "  easysmx  ", vendorId: null })); h.tick(300);
  h.report(pad(2), pad(3, { vendorId: 0x1234 }));
  assert.deepEqual(h.ids(), [1, 3]);
});

test("anonymous unrelated models are never treated as a cable overlap", () => {
  const h = harness();
  const anonymous = { name: null, vendorId: null, productId: null };
  h.report(pad(1, anonymous), pad(2, { ...anonymous, family: "nintendo", model: "switch-pro" }));
  assert.deepEqual(h.ids(), [1, 2]);
});

test("a stable charge change does not replace the connection timestamp", () => {
  const h = harness();
  h.report(pad(1)); h.tick(1000);
  h.report(pad(1, { battery: percent(60, true) })); h.tick(2499);
  assert.deepEqual(h.ids(), [1]);
  h.tick(1);
  assert.deepEqual(h.ids(), [1, 1]);
  assert.notEqual(h.notices[1].key, "Controller connected");
  assert.equal(h.since(800), false);
});

test("a virtual pad or stale inventory does not mark the receiver present", () => {
  const h = harness();
  h.report(pad(1, { virtual: true })); h.report(pad(2));
  h.emit({ sequence: 1, available: true, pads: [pad(3, { name: "Other" })] });
  h.tick(3000); assert.deepEqual(h.ids(), [2]);
});

test("an unknown battery receives at most 1.5 s before a notice", () => {
  const h = harness();
  h.report(pad(1, { battery: { kind: "unknown" } })); h.tick(1499);
  assert.equal(h.notices.length, 0);
  h.tick(1); h.report(pad(1)); h.tick(500);
  assert.deepEqual(h.ids(), [1]);
});

test("changing receiver IDs cannot postpone the first unknown battery notice forever", () => {
  const h = harness();
  for (let id = 1; id <= 18; id++) {
    h.report(pad(id, { battery: { kind: "unknown" } }));
    h.tick(800);
    h.report();
    h.tick(200);
  }
  assert.deepEqual(h.ids(), [2]);
  assert.equal(h.notices[0].at, 2000);
});

test("the first interface can disappear before either endpoint is announced", () => {
  const h = harness(true);
  h.report(pad(1), pad(2)); h.tick(300);
  h.report(pad(2)); h.tick(200);
  assert.deepEqual(h.ids(), [2]);
  h.tick(5000);
  assert.deepEqual(h.ids(), [2]);
});
