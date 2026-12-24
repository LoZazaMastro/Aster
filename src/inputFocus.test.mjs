import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import test from "node:test";
import { HOME_BUTTONS, chordOwnsInput, homeButtonsDown, homeShortcutIndex } from "./homeShortcut.ts";
import { focusedLevel, horizontalRepeater } from "./rightStick.ts";
import { runInNewContext } from "node:vm";

// Run the actual polling loop, SDL mapping and browser fallback with a manual frame clock.
const input = readFileSync(new URL("./input.ts", import.meta.url), "utf8");
const source = input.slice(input.indexOf("const BUTTONS:"), input.indexOf("/** Stops any rumble"))
  + input.slice(input.indexOf("function bindInputWindow("), input.indexOf("export function bindPanelInput("));
const script = stripTypeScriptTypes(source.replace(/^export /gm, ""));
function controller() {
  let time = 0, focus = true, pads = [];
  const events = [], stick = [], handlers = {};
  const document = { hasFocus: () => focus, hidden: false, documentElement: { toggleAttribute() {} },
    addEventListener(name, fn) { handlers[name] = fn; } };
  const window = { document, navigator: { getGamepads: () => pads }, requestAnimationFrame() {},
    addEventListener(name, fn) { handlers[name] = fn; } };
  const entry = { repeatPad: { current: () => true }, verticalStick: { current: (value) => stick.push(value) } };
  const api = runInNewContext(script + "\nbindInputWindow(window); ({ poll, setNativeNavigation, setBackgroundInput, configureHomeShortcut })", {
    HOME_BUTTONS, chordOwnsInput, homeButtonsDown, homeShortcutIndex,
    window, document, focusedLevel, horizontalRepeater, entries: [entry], leadEntry: () => entry, performance: { now: () => time },
    dispatch: (action, repeat, _, phase) => { events.push([action, repeat, phase]); return entry; },
    console: { error(error) { throw error; } }, padProfile: {}, padOwnership: {}, nativeState: null,
    setDevice() {}, claimPad() {}, updatePadOwnership() {}, browserPadProfile() {},
    lastPadPress: 0, lastKeyboardOrPointerAt: 0, recentNativeInput: null, recentBrowserInput: null,
    deferredBrowserInput: null, browserClaim: null, onKey() {}, onMouseSide() {}, markActivity() {},
    installMouseIdle() {}, lastInput: 0,
  });
  return {
    events, stick, focus: (value) => { focus = value; }, blur() { focus = false; handlers.blur(); },
    background: () => api.setBackgroundInput(() => true),
    shortcut: api.configureHomeShortcut,
    tick(t) { time = t; api.poll(t); },
    sdl(buttons, y = 0) { api.setNativeNavigation(buttons === null ? [] : [{ id: 1, axes: [0,y,0,0,0,0], buttons }]); },
    browser(mask) {
      pads = [{ connected: true, id: "pad", index: 0, mapping: "standard", axes: [],
        buttons: [1,2].map(bit => ({ pressed: !!(mask & bit), value: Number(!!(mask & bit)) })) }];
    },
  };
}

test("a staggered Home shortcut consumes both buttons, but a single stick click still works", () => {
  for (const [index, first, second] of [[1,4,6], [2,7,4], [3,8,4], [4,7,6], [5,8,6]]) {
    const p = controller();
    p.shortcut(index);
    p.sdl(0); p.tick(0);
    p.sdl(1 << first); p.tick(15);
    p.sdl((1 << first) | (1 << second)); p.tick(35);
    p.sdl(1 << second); p.tick(65);
    p.sdl(0); p.tick(80);
    p.sdl(1 << 5); p.tick(100);
    p.sdl(0); p.tick(120);
    assert.deepEqual(p.events, []);
    if (index > 1) {
      p.sdl(1 << first); p.tick(150);
      p.sdl(0); p.tick(175);
      assert.deepEqual(p.events, [[first === 7 ? "l3" : "r3", false, "press"]]);
    }
  }
});

for (const [action, mask] of [["a", 1], ["b", 2]]) {
  for (const source of ["sdl", "browser"]) {
    test(`${source} held ${action} is not a new press after the game's dialog closes`, () => {
      const p = controller();
      p[source](0); p.tick(0); p.focus(false); p.tick(20);
      p[source](mask); p.focus(true); p.tick(400); p.tick(800);
      p[source](0); p.tick(810);
      assert.deepEqual(p.events, []);
      p[source](mask); p.tick(820);
      assert.deepEqual(p.events, [[action, false, "press"]]);
    });
  }
  test(`empty samples before and after the first held ${action} do not unlock it`, () => {
    const p = controller();
    p.sdl(0); p.tick(0); p.blur(); p.sdl(null); p.focus(true); // rAF suspended throughout
    p.tick(500); p.tick(516); p.sdl(mask); p.tick(525);
    p.sdl(null); p.tick(533); p.sdl(mask); p.tick(545); p.tick(1100);
    p.sdl(0); p.tick(1110);
    assert.deepEqual(p.events, []);
    p.sdl(mask); p.tick(1120);
    assert.deepEqual(p.events, [[action, false, "press"]]);
  });
}

test("no delay at startup, at background startup or after a fresh neutral SDL sample", () => {
  const p = controller();
  p.focus(false); p.tick(0); p.sdl(1); p.focus(true); p.tick(1);
  assert.deepEqual(p.events, [["a", false, "press"]]);
  p.focus(false); p.tick(5); p.sdl(null); p.focus(true); p.tick(10);
  p.sdl(0); p.tick(20); p.sdl(2); p.tick(21);
  assert.deepEqual(p.events.at(-1), ["b", false, "press"]);
  const bg = controller();
  bg.background(); bg.tick(0); bg.blur(); bg.sdl(1); bg.tick(1);
  assert.deepEqual(bg.events, [["a", false, "press"]]);
});

test("the return guard leaves navigation and analog input immediate", () => {
  const p = controller();
  p.tick(0); p.focus(false); p.tick(15); p.focus(true);
  p.sdl(1 | (1 << 14), 21000); p.tick(100);
  assert.deepEqual(p.events, [["right", false, "press"]]);
  assert.ok(p.stick[0] > 0);
});

test("the first SDL sample can land one frame past the nominal guard", () => {
  const p = controller();
  p.sdl(0); p.tick(0); p.focus(false); p.sdl(null); p.tick(50); p.focus(true);
  for (const t of [100, 116, 132, 148]) p.tick(t);
  p.sdl(1); p.tick(164); p.tick(800);
  assert.deepEqual(p.events, []);
  p.sdl(0); p.tick(810); p.sdl(1); p.tick(820);
  assert.deepEqual(p.events, [["a", false, "press"]]);
});

test("a real browser press after resting at the focus boundary stays immediate", () => {
  const p = controller();
  p.browser(0); p.tick(0); p.focus(false); p.tick(50); p.focus(true);
  p.tick(100); p.tick(132); p.browser(1); p.tick(151);
  assert.deepEqual(p.events, [["a", false, "press"]]);
});

test("A held from the dialog does not prevent a new B", () => {
  const p = controller();
  p.tick(0); p.focus(false); p.tick(20); p.focus(true);
  p.sdl(1); p.tick(100); p.sdl(3); p.tick(160);
  assert.deepEqual(p.events, [["b", false, "press"]]);
});
