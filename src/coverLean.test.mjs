import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import test from "node:test";
import { runInNewContext } from "node:vm";

const read = (name) => readFileSync(new URL(name, import.meta.url), "utf8");

// The real coverLife.ts against a minimal DOM and a manual display clock.
function stage(hz = 60) {
  let time = 0, frames = [];
  const style = (props) => ({ setProperty: (k, v) => { props[k] = v; }, removeProperty: (k) => { delete props[k]; } });
  const attrs = (set) => ({ setAttribute: (k) => set.add(k), removeAttribute: (k) => set.delete(k) });
  const cardProps = {}, cardAttrs = new Set(), frameAttrs = new Set();
  const card = { style: style(cardProps), ...attrs(cardAttrs) };
  const frame = { style: style({}), ...attrs(frameAttrs), parentElement: card, isConnected: true,
    classList: { contains: (c) => c === "cover-frame" }, closest: () => null };
  const view = { querySelector: () => frame };
  const document = { querySelector: (selector) => selector.startsWith(".view.is-active") ? view : null };
  const source = stripTypeScriptTypes(read("./coverLife.ts")).replace(/^export /gm, "");
  const api = runInNewContext(source + "\n({ lean, easeOut })", {
    document, performance: { now: () => time },
    requestAnimationFrame: (fn) => frames.push(fn), cancelAnimationFrame: () => { frames = []; },
  });
  const deg = (k) => Number.parseFloat(cardProps[k] ?? "0");
  return {
    api, frameAttrs, cardProps,
    angle: () => [deg("--lean-x"), deg("--lean-y")],
    // One display frame: the input loop calls lean while the stick is tipped (and once on release).
    frame(stick) {
      time += 1000 / hz;
      const pending = frames; frames = [];
      pending.forEach((fn) => fn());
      if (stick) api.lean(stick[0], stick[1], "view");
    },
    release() { api.lean(0, 0, "view"); },
  };
}

// CSS ease-out, solved independently (Newton on x(t) of cubic-bezier(0, 0, .58, 1)).
function cssEaseOut(p) {
  let t = p;
  for (let n = 0; n < 40; n++) {
    const x = 3 * .58 * (1 - t) * t * t + t ** 3 - p, dx = 3 * .58 * (2 * t - 3 * t * t) + 3 * t * t;
    t = Math.min(1, Math.max(0, t - x / (dx || 1)));
  }
  return 3 * t * t - 2 * t ** 3;
}

test("the lean follows the approved 120 ms ease-out curve", () => {
  const { api } = stage();
  for (let p = 0; p <= 1.0001; p += .05) assert.ok(Math.abs(api.easeOut(p) - cssEaseOut(p)) < 1e-5, `p=${p}`);
  assert.equal(api.easeOut(-1), 0);
  assert.equal(api.easeOut(2), 1);
});

test("full right stick turns the cover 10 degrees within 120 ms and back upright within 120 ms", () => {
  const s = stage();
  const trace = [];
  for (let n = 0; n < 9; n++) { s.frame([1, 0]); trace.push(s.angle()[1]); }
  // Same sensitivity as before: dead zone .2, 10 degrees at full tilt, right turns the right edge away.
  assert.equal(s.angle()[0], 0);
  assert.equal(trace.at(-1), 10);
  // As with the CSS transition, the frame that starts it still shows the old angle.
  assert.equal(trace[0], 0);
  assert.ok(trace[1] > 0 && trace[1] < 10, "moving from the next frame");
  for (let n = 1; n < trace.length; n++) assert.ok(trace[n] >= trace[n - 1], "never overshoots or steps back");
  s.release();
  let back = 0;
  while (s.frameAttrs.has("data-lean") && back < 30) { s.frame(null); back++; }
  assert.ok(back <= 9, `upright and released after ${back} frames`);
  assert.deepEqual(s.angle(), [0, 0]);
  assert.equal(s.cardProps["--lean-y"], undefined);
});

test("small offsets inside the dead zone do not move the cover; up tips the top away", () => {
  const s = stage();
  s.frame([.19, -.19]);
  assert.equal(s.frameAttrs.has("data-lean"), false);
  for (let n = 0; n < 10; n++) s.frame([0, -1]);
  assert.deepEqual(s.angle(), [10, 0]);
});

test("a shortcut that lets presses through never decides where the stick leans", () => {
  const input = read("./input.ts");
  const top = input.slice(input.indexOf("export function topPriority"), input.indexOf("export function onLayersChange"));
  const Layer = { base: 0, view: 10, shortcuts: 19, page: 20, overlay: 30, setup: 35, modal: 40, update: 50 };
  const surfaceOf = (entries) => {
    const priority = runInNewContext(stripTypeScriptTypes(top).replace(/^export /gm, "") + "\ntopPriority()", { entries });
    return priority === Layer.modal ? "collection" : priority === Layer.overlay ? "search"
      : priority >= Layer.view && priority < Layer.page ? "view" : null;
  };
  // Home with a download running: the Activities R3 shortcut is registered just under overlays.
  assert.equal(surfaceOf([{ priority: Layer.view }, { priority: Layer.overlay - 1, passThrough: true }]), "view");
  assert.equal(surfaceOf([{ priority: Layer.view }, { priority: Layer.overlay - 1, passThrough: false }]), null);
  // Activities registers R3 exactly that way.
  const activities = read("./components/Activities.tsx");
  const r3 = activities.slice(activities.indexOf('if (action !== "r3") return false;'));
  const registration = r3.slice(r3.indexOf("}, "), r3.indexOf("\n", r3.indexOf("}, ")));
  assert.match(registration, /canOpen && !opened, undefined, undefined, true\);\s*$/);
});

for (const hz of [60, 120, 144]) {
  test(`continuous stick motion advances on every frame at ${hz} Hz`, () => {
    const s = stage(hz);
    const trace = [];
    for (let i = 0; i <= hz; i++) {
      s.frame([.25 + .75 * i / hz, 0]);
      trace.push(s.angle()[1]);
    }
    for (let i = 1; i < trace.length; i++) assert.ok(trace[i] > trace[i - 1], "stalled frame " + i);
    assert.ok(trace.at(-1) > 9 && trace.at(-1) <= 10);
    for (let i = 0; i < hz; i++) s.frame([-.25 - .75 * i / hz, 0]);
    assert.ok(s.angle()[1] < -9);
    s.release();
    for (let i = 0; i <= Math.ceil(.12 * hz); i++) s.frame(null);
    assert.deepEqual(s.angle(), [0, 0]);
  });
}
