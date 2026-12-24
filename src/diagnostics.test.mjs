import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { test } from "node:test";
import vm from "node:vm";

function home({ loaf = false } = {}) {
  const entries = [];
  const observers = new Set();
  class FakeObserver {
    static supportedEntryTypes = ["long-animation-frame"];
    constructor(callback) { this.callback = callback; }
    observe({ type, buffered }) {
      assert.equal(type, "long-animation-frame");
      assert(!buffered);
      if (loaf === "unsupported") throw new Error("not available");
      observers.add(this);
    }
    takeRecords() {
      if (loaf === "broken") throw new Error("not available");
      return entries.splice(0);
    }
    disconnect() { observers.delete(this); }
  }
  const script = readFileSync(new URL("./diagnostics.ts", import.meta.url), "utf8");
  const source = stripTypeScriptTypes(script.replace(/^import [^\n]+\n/, "").replace(/^export /gm, ""));
  let id = 0, clock = 0;
  const events = {};
  const frames = new Map();
  const document = {
    hidden: false,
    addEventListener(name, fn) { events[name] = fn; },
    createElement() { return { canPlayType: () => "" }; },
  };
  const page = vm.runInNewContext(source + "\n({ sampleHomeMotion, stopHomeMotionSample, exportAsterDiagnostics })", {
    ...(loaf && { PerformanceObserver: FakeObserver }),
    document, navigator: { userAgent: "" }, window: { addEventListener() {} },
    matchMedia: () => ({ matches: false }), performance: { now: () => clock },
    requestAnimationFrame(fn) { frames.set(++id, fn); return id; },
    cancelAnimationFrame(key) { frames.delete(key); },
    invoke(name, { client }) {
      assert.equal(name, "export_aster_diagnostics");
      return client.homeFrames;
    },
  });
  return {
    move: page.sampleHomeMotion, leave: page.stopHomeMotionSample,
    samples: () => page.exportAsterDiagnostics("test"),
    loaf(entry) { entries.push(entry); },
    observing: () => observers.size,
    pending: () => frames.size,
    deliver() {
      for (const observer of observers) observer.callback({ getEntries: () => observer.takeRecords() });
    },
    hide() { document.hidden = true; events.visibilitychange(); },
    tick(delay, callbackLag = 0) {
      clock += delay;
      const queued = [...frames.values()];
      frames.clear();
      for (const cb of queued) cb(clock - callbackLag);
    },
  };
}

test("first callback reports a missed refresh independently of steady high refresh intervals", () => {
  const h = home();
  h.move();
  h.tick(32, 23);
  for (let i = 0; i < 145; ++i) h.tick(1000 / 144, 23);
  const [sample] = h.samples();
  assert.equal(sample.firstCallbackMs, 32);
  assert.equal(sample.medianMs, 7);
  assert.equal(sample.maxMs, 7);
  assert.equal(sample.interrupted, false);
  assert(sample.observedMs >= 1000);
});

test("leaving Home keeps a visible stall once, even if it blocked the first callback", () => {
  for (const lag of [0, 310]) {
    const h = home();
    h.move();
    h.tick(310, lag);
    h.leave();
    h.leave();
    h.tick(5000);
    const [sample] = h.samples();
    assert.equal(h.samples().length, 1);
    assert.equal(sample.firstCallbackMs, 310);
    assert.equal(sample.interrupted, true);
    assert.equal(sample.observedMs, 310);
    assert.equal(sample.maxMs, 310);
    assert.equal(sample.over33Ms, 1);
  }
});

test("a short stable fragment is discarded, a quarter-second or a long interval is retained", () => {
  const h = home();
  h.move();
  for (let n = 0; n < 12; n++) h.tick(20);
  h.leave();
  assert.equal(h.samples().length, 0);
  h.move();
  for (let n = 0; n < 13; n++) h.tick(20);
  h.leave();
  assert.equal(h.samples()[0].observedMs, 260);
  assert.equal(h.samples()[0].interrupted, true);
  h.move();
  h.tick(16);
  h.tick(50);
  h.leave();
  assert.equal(h.samples()[1].maxMs, 50);
});

test("hidden pages and canceled frames never add a sample", () => {
  const h = home();
  h.move();
  h.leave();
  h.move();
  h.tick(310);
  h.hide();
  h.tick(1500);
  h.leave();
  assert.equal(h.samples().length, 0);
});

test("a delayed callback finishes the observation without a second frame", () => {
  const h = home();
  for (let n = 0; n < 15; n++) {
    h.move();
    h.move();
    h.tick(1300 + n, 1300 + n);
  }
  assert.equal(h.samples().length, 12);
  assert.equal(h.samples()[0].firstCallbackMs, 1303);
  assert.equal(h.samples().at(-1).interrupted, false);
});

test("long animation frames count only inside the window, and the observer never outlives it", () => {
  const h = home({ loaf: true });
  h.loaf({ startTime: -400, duration: 60, blockingDuration: 10 });
  h.move();
  assert.equal(h.observing(), 1);
  h.loaf({ startTime: 5, duration: 120, blockingDuration: 70 });
  h.loaf({ startTime: 200, duration: 55, blockingDuration: 5 });
  h.tick(120);
  for (let n = 0; n < 60; n++) h.tick(16);
  const [sample] = h.samples();
  assert.equal(h.observing(), 0);
  assert.equal(sample.trigger, "move");
  assert.equal(sample.longFrames, 2);
  assert.equal(sample.longestFrameMs, 120);
  assert.equal(sample.blockingMs, 75);
});

test("show counts only complete frames after the screen change", () => {
  const h = home({ loaf: true });
  h.tick(1000);
  h.move("show");
  h.loaf({ startTime: 700, duration: 180, blockingDuration: 130 });
  h.loaf({ startTime: 980, duration: 100, blockingDuration: 50 });
  h.loaf({ startTime: 1100, duration: 90, blockingDuration: 40, scripts: ["private"] });
  h.tick(200);
  h.deliver();
  h.loaf({ startTime: 1200, duration: 70, blockingDuration: 0 });
  h.loaf({ startTime: 1950, duration: 100, blockingDuration: 50 });
  for (let n = 0; n < 60; n++) h.tick(16);
  const [sample] = h.samples();
  assert.equal(sample.trigger, "show");
  assert.equal(sample.longFrames, 2);
  assert.equal(sample.longestFrameMs, 90);
  assert.equal(sample.blockingMs, 40);
  assert(!JSON.stringify(sample).includes("private"));
});

test("a move interrupts a reveal and never restarts another move", () => {
  for (const hz of [30, 60, 144, 240]) {
    const h = home({ loaf: true });
    h.move("show");
    for (let n = 0; n < hz / 3; n++) h.tick(1000 / hz);
    h.move();
    h.move("show");
    for (let n = 0; n < hz; n++) {
      h.move();
      assert.equal(h.observing(), 1);
      assert.equal(h.pending(), 1);
      h.tick(1000 / hz);
    }
    h.tick(1000 / hz);
    const [opening, motion] = h.samples();
    assert.equal(opening.interrupted, true);
    assert.equal(opening.trigger, "show");
    assert.equal(motion.trigger, "move");
    assert.equal(motion.interrupted, false);
    assert.equal(motion.medianMs, Math.round(1000 / hz));
    assert.equal(motion.longFrames, 0);
    assert.equal(h.pending(), 0);
    assert.equal(h.observing(), 0);
  }
});

test("immediate movement gets a fresh sample even without a previous callback", () => {
  const h = home({ loaf: true });
  h.move("show");
  h.move();
  h.tick(16);
  h.tick(1040);
  assert.equal(h.samples().length, 1);
  assert.equal(h.samples()[0].trigger, "move");
  assert.equal(h.observing(), 0);
});

test("unavailable observers and incomplete metrics do not affect movement", () => {
  for (const loaf of ["broken", "unsupported", true]) {
    const h = home({ loaf });
    h.move();
    h.loaf({ startTime: 30, duration: 70 });
    h.tick(16);
    h.tick(1040);
    assert.equal(h.samples().length, 1);
    assert.equal("longFrames" in h.samples()[0], false);
    assert.equal(h.observing(), 0);
    assert.equal(h.pending(), 0);
  }
});

test("a hidden page disconnects the observer without a sample; unsupported pages omit the fields", () => {
  const h = home({ loaf: true });
  h.move();
  h.tick(16);
  h.hide();
  h.tick(16);
  assert.equal(h.observing(), 0);
  assert.equal(h.samples().length, 0);
  const plain = home();
  plain.move();
  for (let n = 0; n < 70; n++) plain.tick(16);
  assert.equal("longFrames" in plain.samples()[0], false);
});
