import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import test from "node:test";
import { runInNewContext } from "node:vm";

const file = readFileSync(new URL("./controlCenterWindow.ts", import.meta.url), "utf8");
const body = file.slice(file.indexOf("type PanelWindow"));
const script = stripTypeScriptTypes(body.replace(/^export /gm, ""));

function zoomFor(width, height, dpiScale) {
  const zoom = Math.max(1, Math.min(width / dpiScale / 1920, height / dpiScale / 1080));
  return Math.round(zoom * 100) / 100;
}

function harness() {
  const restores = [];
  const steps = [];
  let now = 0;
  let nextTimer = 1;
  let nextFrame = 1;
  const timers = new Map();
  const frames = new Map();
  let overlay = "menu";

  const store = {
    getState: () => ({ overlay }),
    setState(next) {
      const value = typeof next === "function" ? next({ overlay }) : next;
      if ("overlay" in value) overlay = value.overlay;
    },
  };

  const api = runInNewContext(script + `
    ;({ controlCenterViewportFits, controlCenterPresented,
        open(ticket, viewport) {
          const events = [];
          const attrs = new Set();
          const target = {
            dataset: { preparing: "" },
            toggleAttribute(name, force) {
              if (force) attrs.add(name);
              else attrs.delete(name);
              return attrs.has(name);
            },
            hasAttribute(name) { return attrs.has(name); },
            dispatchEvent(event) { events.push(event.type); return true; },
          };
          const child = {
            closed: false,
            innerWidth: viewport.innerWidth,
            innerHeight: viewport.innerHeight,
            devicePixelRatio: viewport.devicePixelRatio,
            requestAnimationFrame(cb) {
              const id = __scheduleFrame(cb);
              return id;
            },
            cancelAnimationFrame(id) { __cancelFrame(id); },
            close() { this.closed = true; },
            removeEventListener() {},
          };
          const opened = {
            ticket, child, target, events, detached: 0,
            detach() { this.detached++; },
            dispose() { child.close(); },
          };
          panel = opened;
          presenting = target;
          return opened;
        },
        current: () => panel?.ticket })`, {
    __scheduleFrame(cb) {
      const id = nextFrame++;
      frames.set(id, cb);
      return id;
    },
    __cancelFrame(id) { frames.delete(id); },
    flushSync: fn => fn(),
    useSyncExternalStore: (_, read) => read(),
    restoreGuide: (restore, ticket) => new Promise(resolve => restores.push({ restore, ticket, resolve })),
    invoke: async () => true,
    t: text => text,
    toast() {},
    useStore: store,
    markControlCenterStep: step => steps.push(step),
    bindPanelInput: () => () => {},
    window: {
      setTimeout(cb, ms) {
        const id = nextTimer++;
        timers.set(id, { cb, at: now + ms });
        return id;
      },
      clearTimeout(id) { timers.delete(id); },
    },
    performance: { now: () => now },
    Promise,
    Event: class { constructor(type) { this.type = type; } },
  });

  const stepFrame = (advanceMs = 16) => {
    now += advanceMs;
    const queued = [...frames.entries()];
    frames.clear();
    for (const [, cb] of queued) cb(now);
  };
  const settle = () => new Promise(resolve => setImmediate(resolve));

  return { api, restores, steps, stepFrame, settle, getOverlay: () => overlay };
}

test("accepts 3840x2160 at 175% DPI with 1.14 page zoom (excess and deficit rounding)", () => {
  const { api } = harness();
  const layout = { width: 3840, height: 2160 };
  const ratio = 1.75 * 1.14; // 1.995

  // Observed WebView2 viewport from issue #48 log: ceil(3840/1.75)=2195, ceil(2195/1.14)=1926
  assert.equal(api.controlCenterViewportFits({ innerWidth: 1926, innerHeight: 1083, devicePixelRatio: ratio }, layout), true);
  // Excess rounding on both axes
  assert.equal(api.controlCenterViewportFits({ innerWidth: 1926, innerHeight: 1084, devicePixelRatio: ratio }, layout), true);
  // Deficit rounding on both axes: floor(3840/1.75)=2194, floor(2194/1.14)=1924; floor(2160/1.75)=1234, floor(1234/1.14)=1082
  assert.equal(api.controlCenterViewportFits({ innerWidth: 1924, innerHeight: 1082, devicePixelRatio: ratio }, layout), true);
});

test("accepts double DIP + CSS zoom rounding across standard resolutions and Windows DPI scales", () => {
  const { api } = harness();
  const resolutions = [
    [1280, 720],
    [1366, 768],
    [1920, 1080],
    [1920, 1200],
    [2560, 1440],
    [3440, 1440],
    [3840, 2160],
    [5120, 2160],
    [7680, 4320],
  ];
  const dpiScales = [1, 1.25, 1.5, 1.75, 2, 2.25, 2.5, 3, 3.5, 4];

  for (const [width, height] of resolutions) {
    for (const dpiScale of dpiScales) {
      const zoom = zoomFor(width, height, dpiScale);
      const devicePixelRatio = dpiScale * zoom;
      for (const roundDip of [Math.floor, Math.round, Math.ceil]) {
        const dipW = roundDip(width / dpiScale);
        const dipH = roundDip(height / dpiScale);
        for (const roundCss of [Math.floor, Math.round, Math.ceil]) {
          const innerWidth = roundCss(dipW / zoom);
          const innerHeight = roundCss(dipH / zoom);
          assert.equal(
            api.controlCenterViewportFits({ innerWidth, innerHeight, devicePixelRatio }, { width, height }),
            true,
            `expected fit for ${width}x${height} @ dpi=${dpiScale} zoom=${zoom} -> ${innerWidth}x${innerHeight}`,
          );
        }
      }
    }
  }
});

test("rejects unresized 800x600 popup, resolution mismatches, taskbar crops, and invalid sizes", () => {
  const { api } = harness();

  // Default 800x600 popup backing surface before resize
  assert.equal(api.controlCenterViewportFits({ innerWidth: 800, innerHeight: 600, devicePixelRatio: 1 }, { width: 1920, height: 1080 }), false);
  assert.equal(api.controlCenterViewportFits({ innerWidth: 800, innerHeight: 600, devicePixelRatio: 1 }, { width: 1280, height: 720 }), false);
  assert.equal(api.controlCenterViewportFits({ innerWidth: 800, innerHeight: 600, devicePixelRatio: 1.995 }, { width: 3840, height: 2160 }), false);
  assert.equal(api.controlCenterViewportFits({ innerWidth: 401, innerHeight: 301, devicePixelRatio: 1.995 }, { width: 3840, height: 2160 }), false);

  // Monitor / exclusive-fullscreen mismatches
  assert.equal(api.controlCenterViewportFits({ innerWidth: 1920, innerHeight: 1080, devicePixelRatio: 1 }, { width: 3840, height: 2160 }), false);
  assert.equal(api.controlCenterViewportFits({ innerWidth: 1920, innerHeight: 1080, devicePixelRatio: 1 }, { width: 2560, height: 1440 }), false);
  assert.equal(api.controlCenterViewportFits({ innerWidth: 1920, innerHeight: 1080, devicePixelRatio: 1 }, { width: 1920, height: 1200 }), false);
  assert.equal(api.controlCenterViewportFits({ innerWidth: 1360, innerHeight: 768, devicePixelRatio: 1 }, { width: 1366, height: 768 }), false);

  // Partial height (e.g. taskbar-cropped work area) and off-by-more-than-rounding CSS px
  assert.equal(api.controlCenterViewportFits({ innerWidth: 1926, innerHeight: 1047, devicePixelRatio: 1.995 }, { width: 3840, height: 2160 }), false);
  assert.equal(api.controlCenterViewportFits({ innerWidth: 1928, innerHeight: 1083, devicePixelRatio: 1.995 }, { width: 3840, height: 2160 }), false);

  // Zero / degenerate dimensions
  assert.equal(api.controlCenterViewportFits({ innerWidth: 0, innerHeight: 0, devicePixelRatio: 1 }, { width: 1920, height: 1080 }), false);
  assert.equal(api.controlCenterViewportFits({ innerWidth: 1920, innerHeight: 1080, devicePixelRatio: 1 }, { width: 0, height: 1080 }), false);
});

test("controlCenterPresented waits for resize from 800x600 and reveals 3840x2160 @ 1.75 with 1.14 zoom", async () => {
  const { api, restores, steps, stepFrame } = harness();
  const opened = api.open(48, { innerWidth: 800, innerHeight: 600, devicePixelRatio: 1 });

  const done = api.controlCenterPresented(opened.target, { width: 3840, height: 2160, opaque: false });

  // Frame 1: popup is still at 800x600 -> must keep waiting and stay preparing.
  stepFrame(16);
  assert.equal(opened.target.dataset.preparing, "");
  assert.deepEqual([...opened.events], []);

  // Frame 2: WebView2 finishes resizing and zooming to 1926x1083 @ 1.995 -> reveals.
  opened.child.innerWidth = 1926;
  opened.child.innerHeight = 1083;
  opened.child.devicePixelRatio = 1.995;
  stepFrame(16);
  await done;

  assert.equal("preparing" in opened.target.dataset, false);
  assert.deepEqual([...opened.events], ["aster-panel-ready"]);
  assert.deepEqual(steps, ["native-ready", "fitted"]);
  assert.equal(opened.child.closed, false);
  assert.deepEqual(restores, []);
});

test("controlCenterPresented still closes the popup if the viewport stays stuck at 800x600", async () => {
  const { api, restores, steps, stepFrame, settle, getOverlay } = harness();
  const opened = api.open(49, { innerWidth: 800, innerHeight: 600, devicePixelRatio: 1 });

  const done = api.controlCenterPresented(opened.target, { width: 3840, height: 2160, opaque: false });
  for (let i = 0; i < 80; i++) stepFrame(16);
  await done;
  await settle();

  assert.equal(opened.target.dataset.preparing, "");
  assert.deepEqual([...opened.events], []);
  assert.deepEqual(steps, ["native-ready"]);
  assert.equal(getOverlay(), null);
  assert.deepEqual(restores.map(r => [r.ticket, r.restore]), [[49, true]]);

  restores[0].resolve(true);
  await settle();
  assert.equal(opened.child.closed, true);
});
