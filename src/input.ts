import { HOME_BUTTONS, chordOwnsInput, homeButtonsDown, homeShortcutIndex } from "./homeShortcut";
import { useSurfaceSuspended } from "./surface";
// Gamepad + keyboard input, routed to a priority stack of handlers.
import { useEffect, useLayoutEffect, useRef, useSyncExternalStore } from "react";
import { keepSoundAwake, pointerFeedback, prepareControlFeedback, setCueHook, sound, soundRevision } from "./sound";
import { showPointerRipple } from "./pointerRipple";
import { homeIntroPlaying } from "./homeIntro";
import { focusedLevel, horizontalRepeater, type HorizontalMove } from "./rightStick";
import { lean } from "./coverLife";
import { browserPadProfile, genericPad, nativePadProfile, type NativePadState, type PadProfile } from "./padProfiles";
import { claimPad, initialPadOwnership, onlyRealPad, PAD_HANDOFF_MS, settlePadClaim, type PadClaim, type PadOwnership } from "./padOwnership";

export type Action =
  | "up" | "down" | "left" | "right"
  | "a" | "b" | "x" | "y"
  | "lb" | "rb" | "lt" | "rt"
  | "menu" | "home" | "view" | "search" | "r3" | "l3";

/**
 * Return `false` to let a lower layer handle the action, `"edge"` when movement hit a
 * boundary, `"silent"` to skip the UI sound; anything else counts as handled.
 */
export type Result = void | boolean | "edge" | "silent";
export type PadPhase = "press" | "release";
export type Handler = (action: Action, repeat: boolean, phase: PadPhase | undefined, origin: InputOrigin, key?: string, viewPadId?: number) => Result;
type PadRepeat = (action: Action) => boolean;
type VerticalStick = (value: number, seconds: number) => void;
type PositionStick = (x: number, y: number, seconds: number) => void;

/** Base shell < view < page (details) < overlay (menus, search, launch). */
export const Layer = { base: 0, view: 10, shortcuts: 19, page: 20, overlay: 30, setup: 35, modal: 40, update: 50 } as const;

interface Entry {
  seq: number;
  priority: number;
  ref: { current: Handler };
  repeatPad: { current: PadRepeat | undefined };
  verticalStick: { current: VerticalStick | undefined };
  positionStick?: { current: PositionStick | undefined };
  /** Handles one button and lets the rest through (the shell's View): it never owns the screen. */
  passThrough: boolean;
}

let seq = 0;
const entries: Entry[] = [];
const listeners = new Set<() => void>();
const textEntries = new Set<{ passHome: boolean }>();
export const textEntryActive = () => textEntries.size > 0;
export const textEntryBlocksHome = () => [...textEntries].some(({ passHome }) => !passHome);

export function useTextEntryActive() {
  return useSyncExternalStore(onLayersChange, textEntryActive);
}

export function useTextEntry(passHome = false) {
  const suspended = useSurfaceSuspended();
  useLayoutEffect(() => {
    if (suspended) return;
    const entry = { passHome };
    textEntries.add(entry);
    listeners.forEach((listen) => listen());
    return () => {
      textEntries.delete(entry);
      listeners.forEach((listen) => listen());
    };
  }, [passHome, suspended]);
}

// Andrea, 10 Dec (E58): the shell's View layer sits above every screen but only takes View. Counting it as the
// top layer stopped the launch-window editor reading the left stick, so pass-through layers are skipped here.
export function topPriority(): number {
  return entries.reduce((m, e) => e.passThrough ? m : Math.max(m, e.priority), -1);
}

export function onLayersChange(cb: () => void): () => void {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

function focusedEditableField() {
  const field = document.activeElement;
  if (!(field instanceof HTMLElement) || field.closest("[inert], [hidden], [aria-hidden=true]")) return false;
  if (field instanceof HTMLTextAreaElement) return !field.disabled && !field.readOnly;
  if (field instanceof HTMLInputElement) {
    return !field.disabled && !field.readOnly && !field.hasAttribute("data-aster-navigation") &&
      /^(text|search|email|password|tel|url|number)$/.test(field.type);
  }
  return field.isContentEditable;
}

export function screensaverInputBlocked() {
  return textEntryActive() || topPriority() >= Layer.overlay || focusedEditableField();
}

function subscribeScreensaverInput(notify: () => void) {
  const off = onLayersChange(notify);
  let active = true;
  // focusout precedes the replacement focus. Read activeElement after both have settled.
  const changed = () => queueMicrotask(() => { if (active) notify(); });
  document.addEventListener("focusin", changed);
  document.addEventListener("focusout", changed);
  return () => {
    active = false;
    off();
    document.removeEventListener("focusin", changed);
    document.removeEventListener("focusout", changed);
  };
}

export function useScreensaverInputBlocked() {
  return useSyncExternalStore(subscribeScreensaverInput, screensaverInputBlocked);
}

export function useInput(handler: Handler, priority: number, active = true, padRepeat?: PadRepeat, analog?: VerticalStick | { position: PositionStick },
  passThrough = false) {
  const suspended = useSurfaceSuspended();
  active = active && !suspended;
  const ref = useRef(handler);
  const repeatPad = useRef(padRepeat);
  const verticalStick = typeof analog === "function" ? analog : undefined;
  const position = typeof analog === "object" ? analog.position : undefined;
  const stick = useRef(verticalStick);
  const positionStick = useRef(position);
  ref.current = handler;
  repeatPad.current = padRepeat;
  stick.current = verticalStick;
  positionStick.current = position;
  useEffect(() => {
    if (!active) return;
    const entry: Entry = { seq: ++seq, priority, ref, repeatPad, verticalStick: stick, positionStick, passThrough };
    entries.push(entry);
    listeners.forEach((l) => l());
    return () => {
      entries.splice(entries.indexOf(entry), 1);
      listeners.forEach((l) => l());
    };
  }, [active, priority, passThrough]);
}

const SOUND_FOR: Partial<Record<Action, keyof typeof sound>> = {
  up: "move", down: "move", left: "move", right: "move",
  a: "select", b: "back", lb: "tab", rb: "tab", lt: "tab", rt: "tab",
  menu: "open", view: "open", search: "open", r3: "open",
};

let lastInput = Date.now();
let wake: () => boolean = () => false;

/** Milliseconds since the player last did anything: buttons, keys, touch, mouse. */
export const idleFor = () => Date.now() - lastInput;

const markActivity = () => {
  lastInput = Date.now();
  keepSoundAwake();
};

/** Called before routing any input; returning true swallows it (e.g. to wake the screen). */
export function setWakeHandler(fn: () => boolean) {
  wake = fn;
}

type InputOrigin = "interface" | "browserPad" | "nativePad";

let onHome = () => {};

export function setHomeHandler(handler: () => void) {
  onHome = handler;
}

/** Andrea, 14 Dec: on a DualSense the haptics follow the interface sounds, on the side the focus moved to. */
const HAPTIC_CUES: Partial<Record<Action, string>> = {
  left: "left", right: "right", up: "up", down: "down", lb: "tabLeft", lt: "tabLeft", rb: "tabRight", rt: "tabRight",
  // Andrea, 14 Dec: «prende solo i pulsanti di movimento, tutto il resto aptici zero».
  a: "select", b: "back", x: "press", y: "press", menu: "press", view: "press", search: "press", r3: "press", l3: "press",
};
/** Andrea, 14 Dec: Settings › System has a switch for it, on unless turned off. */
let hapticsOn = true;
export function setPadHaptics(on: boolean) { hapticsOn = on; }
declare module "./types" {
  interface AsterSettings {
    /** Haptic feedback on a DualSense while moving through the interface; on when absent. */
    padHaptics?: boolean;
  }
}
function sendHaptic(cue: string | null | undefined) {
  if (!cue || !hapticsOn || device !== "pad" || padProfile.family !== "playstation" || !("__TAURI_INTERNALS__" in window)) return;
  void import("@tauri-apps/api/core").then(({ invoke }) => invoke("pad_haptic", { direction: cue })).catch(() => {});
}
/** Andrea, 14 Dec: «mancano effetti aptici per un sacco di azioni»: menus that open and close, switches,
 *  a launch, whatever a screen answers with its own sound. The tap follows the sound that played: null
 *  keeps the tap of the button that was pressed (a move has a side, the sound does not). */
const SOUND_CUES: Record<string, string | null> = {
  move: null, tab: null, slider: null, edge: "edge", select: "select", back: "back", success: "success", launch: "launch",
  open: "open", dropdownOpen: "open", dropdownClose: "close", toggleOn: "toggle", toggleOff: "toggle",
  navigationOpen: "menuOpen", activitiesOpen: "menuOpen", navigationClose: "menuClose", activitiesClose: "menuClose",
  erase: "press", caret: "press", note: "press",
};
/** While a press is being routed: the sound it has played so far (undefined: none yet). */
let routed: { cue?: string | null } | null = null;
setCueHook((name) => {
  const cue = SOUND_CUES[name] ?? null;
  if (routed) { if (cue || routed.cue === undefined) routed.cue = cue; }
  // A sound outside a press (a panel the Home button or the touchpad opened, an answer that came later).
  else sendHaptic(cue ?? "press");
});

export function dispatch(action: Action, repeat = false, origin: InputOrigin = "interface", phase?: PadPhase, key?: string, viewPadId?: number) {
  if (inputWindow !== window && inputWindow.document.body?.inert) return;
  markActivity();
  const woken = wake();
  if (action === "home") {
    if (textEntryBlocksHome()) return;
    if (origin !== "interface") {
      const now = performance.now();
      // The same physical press reported by the native bridge and by the browser's pad: they can arrive
      // far apart when the interface is busy (a long task holds one of them back), and a second toggle
      // would close the Control Center the first one just opened.
      if (lastPadHome && lastPadHome.origin !== origin && now - lastPadHome.at < SAME_HOME_PRESS) return;
      lastPadHome = { at: now, origin };
    }
    onHome();
    return;
  }
  if (woken) return;
  const feedback = (action === "a" || action === "b") && phase !== "release"
    ? prepareControlFeedback(inputWindow.document.activeElement, action) : undefined;
  const previousCue = soundRevision();
  const heard: { cue?: string | null } = {};
  routed = heard;
  try {
    for (const e of orderedEntries()) {
      const r = e.ref.current(action, repeat, phase, origin, key, viewPadId);
      if (r === false) continue;
      if (r === "edge") { sound.edge(); sendHaptic("edge"); }
      else {
        if (feedback && previousCue === soundRevision()) feedback();
        else if (!feedback && r !== "silent" && previousCue === soundRevision()) {
          const s = SOUND_FOR[action];
          if (s) sound[s]();
        }
        // A screen that answers "silent" and plays its own sound is felt too; one that stays quiet is not.
        if (r !== "silent" || heard.cue !== undefined) sendHaptic(heard.cue ?? HAPTIC_CUES[action]);
      }
      return e;
    }
  } finally { routed = null; }
}

const orderedEntries = () => [...entries].sort((p, q) => q.priority - p.priority || q.seq - p.seq);
/** The screen that owns the pad now: held buttons repeat and the stick scrolls only for it. */
const leadEntry = () => orderedEntries().find((entry) => !entry.passThrough);

/** A held action belongs to the screen that received the press, even if a dialog opens only briefly. */
export function onInputOwnerLost(cancel: () => void) {
  const owner = leadEntry();
  return onLayersChange(() => { if (leadEntry() !== owner) cancel(); });
}

// ---- Which device -------------------------------------------------------

/** Keyboard and pointer use the same hints. The most recent pad input supplies the controller profile. */
export type Device = "pad" | "keys";
let device: Device = "pad";
const deviceListeners = new Set<() => void>();
let padProfile = genericPad;
let padOwnership = initialPadOwnership();
let browserClaim: PadClaim | null = null;
let nativeState: NativePadState | undefined;
type PadSample = { claim: PadClaim; at: number };
let recentNativeInput: PadSample | undefined;
let recentBrowserInput: PadSample | undefined;
let deferredBrowserInput: PadSample | undefined;
let observedNativeActivity = 0;
let lastKeyboardOrPointerAt = -Infinity;

function subscribeDevice(notify: () => void) {
  deviceListeners.add(notify);
  return () => deviceListeners.delete(notify);
}

export function usePadProfile(): PadProfile {
  return useSyncExternalStore(subscribeDevice, () => padProfile);
}

export function usePadFamily() {
  return useSyncExternalStore(subscribeDevice, () => padProfile.family);
}

function updatePadOwnership(next: PadOwnership) {
  padOwnership = next;
  const profile = next.owner?.profile ?? genericPad;
  if (profile.family === padProfile.family && profile.model === padProfile.model && profile.home === padProfile.home) return;
  padProfile = profile;
  // One line in aster.log each time the button prompts change: which pad they follow now, and the
  // pads the native side lists (vendor:product, «v» for a virtual one). Tells a pad that left from one that took over.
  const owner = next.owner ? next.owner.key.split(":")[0].replace(/[^a-z0-9-]/gi, "") || "pad" : "none";
  const listed = nativeState?.pads.map((pad) =>
    `${(pad.vendorId ?? 0).toString(16)}:${(pad.productId ?? 0).toString(16)}${pad.virtual ? "v" : ""}`).join(",") || "none";
  void import("./api").then(({ api }) => api.log("info",
    `input/glyphs family=${profile.family} model=${profile.model ?? "none"} owner=${owner} native=${listed}`), () => {});
  for (const notify of deviceListeners) notify();
}

export function applyNativePadState(next: NativePadState, activity = false) {
  const previous = nativeState;
  if (previous && next.sequence < previous.sequence) return;
  if (activity && next.activitySequence > observedNativeActivity && next.activeId !== null) {
    observedNativeActivity = next.activitySequence;
    const sampledAt = nativeInputTime(next);
    if (sampledAt >= lastKeyboardOrPointerAt && acceptsPadInput()) {
      lastPadPress = Math.max(lastPadPress, sampledAt);
      setDevice("pad");
    }
  }
  if (previous?.sequence === next.sequence) return;
  nativeState = next;
  const pad = next.available ? next.pads.find((item) => item.id === next.activeId) : undefined;
  if (!pad) {
    if (previous?.activeId != null) {
      recentNativeInput = undefined;
      const browserPad = lastPad && inputWindow.navigator.getGamepads?.()[lastPad.index];
      // The virtual pad of a game that ended leaves the real one: its prompts, without waiting for a press.
      const only = next.available ? onlyRealPad(next.pads) : undefined;
      updatePadOwnership(initialPadOwnership(browserPad?.connected && browserPad.id === lastPad?.id ? browserClaim
        : only ? { key: `native:${only.id}`, profile: nativePadProfile(only) } : null));
    }
    return;
  }
  const nextClaim = { key: `native:${pad.id}`, profile: nativePadProfile(pad) };
  const detached = padOwnership.owner?.key.startsWith("native:") &&
    !next.pads.some((item) => `native:${item.id}` === padOwnership.owner?.key);
  if (detached) padOwnership = initialPadOwnership();
  if (next.activitySequence > (previous?.activitySequence ?? 0)) {
    const sampledAt = nativeInputTime(next);
    const sample = { claim: nextClaim, at: sampledAt };
    recentNativeInput = sample;
    if (deferredBrowserInput && samePadInput(deferredBrowserInput, sample)) deferredBrowserInput = undefined;
    if (!recentBrowserInput || recentBrowserInput.at <= sampledAt || samePadInput(recentBrowserInput, sample)) {
      updatePadOwnership(claimPad(padOwnership, nextClaim, sampledAt));
    }
  } else if (padOwnership.owner?.key === nextClaim.key || !previous || detached) {
    updatePadOwnership({ ...padOwnership, owner: nextClaim });
  }
}

function nativeInputTime(state: NativePadState) {
  const age = typeof state.activityAtUnixMs === "number" ? Math.max(0, Date.now() - state.activityAtUnixMs) : 0;
  return performance.now() - age;
}

function samePadInput(browser: PadSample, native: PadSample) {
  // A WebView report and an SDL report for the same input may arrive one poll apart.
  if (Math.abs(browser.at - native.at) > PAD_HANDOFF_MS) return false;
  const a = browser.claim.profile;
  const b = native.claim.profile;
  if (a.family === "generic" || b.family === "generic") return true;
  if (a.family !== b.family) return false;
  return a.model === b.model || a.model === null || b.model === null ||
    a.family === "xbox" && a.home === "generic" && a.model === "xbox360";
}

function showDevice(next: Device) {
  if (device === next) return;
  device = next;
  for (const notify of deviceListeners) notify();
}

function setDevice(d: Device, repeating = false) {
  const frame = inputWindow.document.documentElement;
  if (d === "pad" && repeating && device !== "pad") return;
  frame.removeAttribute("data-pointer-navigation");
  if (d === "pad" && !frame.hasAttribute("data-pad-cursor")) {
    if (inputWindow !== window) {
      document.documentElement.removeAttribute("data-pointer-navigation");
      document.documentElement.setAttribute("data-pad-cursor", "");
    }
    if ("__TAURI_INTERNALS__" in window) {
      void import("@tauri-apps/api/core").then(({ invoke }) => invoke("hide_pointer_for_pad")).catch(() => {});
    }
  }
  frame.toggleAttribute("data-pad-cursor", d === "pad");
  showDevice(d);
}

export function useInputDevice(): Device {
  return useSyncExternalStore(subscribeDevice, () => device);
}

// ---- Gamepad -------------------------------------------------------------

const BUTTONS: [number, Action][] = [
  [0, "a"], [1, "b"], [2, "x"], [3, "y"],
  [4, "lb"], [5, "rb"], [6, "lt"], [7, "rt"],
  [8, "view"], [9, "menu"], [10, "l3"], [11, "r3"],
  [12, "up"], [13, "down"], [14, "left"], [15, "right"], [16, "home"],
];
export type NativeNavigationSample = {
  id: number;
  buttons: number;
  axes: readonly [number, number, number, number, number, number];
  youtube_back_held?: boolean;
  panel_ticket?: number;
  /** A Home chord is in progress on this pad: its buttons and triggers are left out of the sample. */
  home_chord?: boolean;
};
type NavigationGamepad = Pick<Gamepad, "index" | "connected" | "mapping"> & {
  homeChord?: boolean;
  axes: readonly number[];
  buttons: readonly (Pick<GamepadButton, "pressed" | "value"> | undefined)[];
};
/** Index 17 is the touchpad press (SDL button 20); 16, Home, is read natively. */
const SDL_BUTTONS = [0, 1, 2, 3, 9, 10, -1, -1, 4, 6, 7, 8, 11, 12, 13, 14, -1, 20] as const;
let nativeNavigation: NavigationGamepad[] = [];
let nativePanelTicket: number | undefined;
let inputPanelTicket: number | undefined;
let nativeYouTubeBackHeld = false;
let resumeAfterYouTubeBack: (() => void) | undefined;

export function finishAfterYouTubeBackRelease(finish: () => void) {
  resumeAfterYouTubeBack = finish;
  return () => {
    if (resumeAfterYouTubeBack === finish) resumeAfterYouTubeBack = undefined;
  };
}

export function setNativeNavigation(samples: readonly NativeNavigationSample[]) {
  // SDL devices and WebView2 devices have separate ID spaces. Only use one source of
  // navigation actions per frame to avoid replaying the same physical press.
  nativePanelTicket = samples[0]?.panel_ticket;
  nativeYouTubeBackHeld = samples.some(sample => sample.youtube_back_held);
  nativeNavigation = samples.map(({ id, buttons, axes, home_chord }) => ({
    index: -(id + 1),
    connected: true,
    mapping: "standard",
    homeChord: home_chord === true,
    axes: axes.slice(0, 4).map((axis) => axis / (axis < 0 ? 32768 : 32767)),
    buttons: SDL_BUTTONS.map((which, index) => {
      const value = index === 6 || index === 7 ? Math.max(0, axes[index - 2] / 32767)
        : Number(which >= 0 && (buttons & (1 << which)) !== 0);
      return { pressed: value > 0.5, value };
    }),
  }));
}

const VERTICAL_DIRECTIONS = new Set<Action>(["up", "down"]);
const HORIZONTAL_DIRECTIONS = new Set<Action>(["left", "right"]);
const DIRECTIONS = new Set<Action>([...VERTICAL_DIRECTIONS, ...HORIZONTAL_DIRECTIONS]);
const REPEATS = new Set<Action>([...DIRECTIONS, "lb", "rb", "lt", "rt"]);
const repeatingKeys = new Set<Action>();
const repeatingPad = new Set<Action>();

export function isFastNavigation() {
  return repeatingPad.size > 0 || repeatingKeys.size > 0;
}

export function navigationScrollBehavior(reduced = false, axis: "x" | "y" = "y"): ScrollBehavior {
  const directions = axis === "x" ? HORIZONTAL_DIRECTIONS : VERTICAL_DIRECTIONS;
  for (const action of directions) {
    if (repeatingKeys.has(action) || repeatingPad.has(action)) return "instant";
  }
  return reduced ? "instant" : "smooth";
}

function syncFastNavigation() {
  document.documentElement.toggleAttribute("data-fast-navigation", isFastNavigation());
  if (inputWindow !== window) inputWindow.document.documentElement.toggleAttribute("data-fast-navigation", isFastNavigation());
}
const FIRST_REPEAT = 340;
const REPEAT_SLOW = 95;
const REPEAT_FAST = 48;
const REPEAT_ACCELERATES_AFTER = 1600;
let horizontalPadRepeatMs: number | undefined;

/** Time budget for a shelf to present the next card in the current pad repeat. */
export const padShelfRepeatMs = () => horizontalPadRepeatMs;

const STICK = 0.55;
const ANALOG_DEAD_ZONE = 0.18;

const held = new Map<Action, { since: number; last: number; owner?: Entry; blocked?: boolean; pointerInterrupted?: boolean }>();
let lastPad: Gamepad | null = null;
let lastAnalog: { owner: Entry; at: number } | null = null;
let lastPadHome: { at: number; origin: Exclude<InputOrigin, "interface"> } | null = null;

/** When the native bridge last reported the Guide button, and the report a browser fallback already deferred to. */
let nativeGuideAt = -Infinity;
let nativeGuideClaimed = -Infinity;
/** The native bridge reported this same press: the browser's fallback (which acts only on release) must not
 *  toggle the Control Center a second time. Each native report covers one browser release, within 3 s. */
function nativeHandledGuide() {
  if (nativeGuideAt <= nativeGuideClaimed || performance.now() - nativeGuideAt > 3000) return false;
  nativeGuideClaimed = nativeGuideAt;
  return true;
}

export function homeFromNative(windowsKey = false) {
  if (windowsKey) {
    lastKeyboardOrPointerAt = performance.now();
    setDevice("keys");
    dispatch("home");
    return;
  }
  nativeGuideAt = performance.now();
  setDevice("pad");
  dispatch("home", false, "nativePad");
}

export function markNativeGuidePresentation(windowsKey = false) {
  if (windowsKey) {
    lastKeyboardOrPointerAt = performance.now();
    setDevice("keys");
  } else {
    nativeGuideAt = performance.now();
    setDevice("pad");
    lastPadHome = { at: performance.now(), origin: "nativePad" };
  }
  markActivity();
  wake();
  sound.open();
}
let projectionSerial = 0, projectionUntil = 0;
function projectionInput([serial, blocked]: [number, boolean]) {
  if (serial < projectionSerial) return;
  projectionSerial = serial;
  // A fresh launch never inherits a late release. Expire if the bridge dies.
  projectionUntil = blocked ? performance.now() + 3000 : 0;
  if (blocked && inputWindow === window) pausePad();
}
function projectionCovered() {
  return performance.now() < projectionUntil;
}
function shieldProjection(event: Event) {
  if (!projectionCovered()) return;
  event.preventDefault();
  event.stopImmediatePropagation();
}

let backgroundOk = () => false;
let inputWindow: Window = globalThis.window;
let inputFrame = 0;

function acceptsPadInput() {
  const page = inputWindow.document;
  if (page.hidden || (inputWindow !== window && page.body?.inert)) return false;
  if (inputWindow === window && projectionCovered()) return false;
  // The detached WebView can be in front without owning DOM focus. Only a native
  // sample for this exact presentation may substitute for it, never a previous popup.
  if (inputWindow !== window && inputPanelTicket !== undefined && nativeNavigation.length) {
    return nativePanelTicket === inputPanelTicket;
  }
  return page.hasFocus() || (inputWindow === window && backgroundOk());
}

/**
 * Lets the pad drive Aster while visible but unfocused (Windows may deny focus at
 * autostart). The shell turns this off while a game runs, so input never leaks.
 */
export function setBackgroundInput(check: () => boolean) {
  backgroundOk = check;
}

type BrowserGuide = { started: number; epoch: number; opened: boolean; lastPressed: Map<number, string>; scope: number };
let browserGuide: BrowserGuide | undefined;
let guideScope = 0;
const guideConnections = new Map<number, number>();
function guideIdentity(pad: Gamepad) {
  return (guideConnections.get(pad.index) ?? 0) + ":" + pad.id;
}
function ownsGuide(press: BrowserGuide) {
  if (press.scope !== guideScope || !acceptsPadInput()) return false;
  const pads = inputWindow.navigator.getGamepads?.();
  return [...press.lastPressed].some(([index, id]) => {
    const pad = pads?.[index];
    return pad?.connected && guideIdentity(pad) === id;
  });
}

/** Fallback for environments where the native sampling command failed. */
const SAME_HOME_PRESS = 650;

function fallbackGuide(dashboard: boolean, press: BrowserGuide) {
  const windowMs = [press.epoch, Date.now()];
  // SDL polls independently. Wait one tick but preserve the observed press.
  window.setTimeout(async () => {
    if (!ownsGuide(press)) return;
    const {invoke} = await import("./asterApi");
    const seen = await invoke<boolean>("guide_native_ready", {windowMs}).catch(() => undefined);
    if (seen || !ownsGuide(press)) return;
    // A previous presentation may still have an unclaimed report. Only use
    // that coarser guard if the bridge could not match the sampled interval.
    if (seen === undefined && nativeHandledGuide()) return;
    if (dashboard) window.dispatchEvent(new Event("aster-web-dashboard"));
    else dispatch("home", false, seen === false ? "interface" : "browserPad");
  }, 48);
}
const menuPairs = new Map<number, { single: Action; chord: boolean }>();
const chordHeld = new Set<number>();
const pendingStick = new Set<number>();
/* Home + R2 / L2 is the volume, Home + Start the pad's mouse: nothing of a Home chord is navigation, not as a
   press, not as a repeat and not when it is let go. The native bridge hides the chord itself and says so
   (home_chord); this is the same rule for a pad only the WebView reads. Per pad: the buttons to ignore until
   each has been released. */
const browserChordMuted = new Map<number, Set<number>>();
function browserHomeChord(pad: NavigationGamepad, home: boolean) {
  const muted = browserChordMuted.get(pad.index);
  if (!home && !muted) return undefined;
  const hidden = muted ?? new Set<number>();
  pad.buttons.forEach((button, index) => {
    const down = !!button && (button.pressed || button.value > 0.1);
    if (!down) hidden.delete(index);
    else if (home) hidden.add(index);
  });
  if (!home && !hidden.size) {
    browserChordMuted.delete(pad.index);
    return undefined;
  }
  browserChordMuted.set(pad.index, hidden);
  return hidden;
}
let homeShortcut = 0;
const shortcutSubscribers = new Set<() => void>();
export function configureHomeShortcut(index?: number) {
  const next = homeShortcutIndex(index);
  if (next === homeShortcut) return;
  homeShortcut = next;
  guideScope++;
  browserGuide = undefined;
  menuPairs.clear();
  chordHeld.clear();
  pendingStick.clear();
  browserChordMuted.clear();
  for (const notify of shortcutSubscribers) notify();
}
function subscribeShortcut(notify: () => void) {
  shortcutSubscribers.add(notify);
  return () => { shortcutSubscribers.delete(notify); };
}
export function useHomeShortcut() {
  return useSyncExternalStore(subscribeShortcut, () => homeShortcut);
}
/** Outside React: the Home combination in use (0 for the Home button) and the pad last used, for a notice. */
export const currentHomeShortcut = () => homeShortcut;
export const currentPadProfile = (): PadProfile => padProfile;
const padInputs = new Map<number, { id: string; buttons: number; axes: number }>();

function recordPadInput(pad: Gamepad, analog: boolean) {
  let buttons = 0;
  let axes = 0;
  for (let index = 0; index < pad.buttons.length && index < 32; index++) {
    if (pad.buttons[index].pressed || pad.buttons[index].value > 0.5) buttons |= 1 << index;
  }
  for (let index = 0; index < pad.axes.length && index < 16; index++) {
    const value = pad.axes[index];
    const threshold = analog && (index === 1 || pad.mapping === "standard" && index === 3) ? ANALOG_DEAD_ZONE : STICK;
    if (Math.abs(value) > threshold) axes |= 1 << (2 * index + Number(value > 0));
  }
  const previous = padInputs.get(pad.index);
  if (previous?.id !== pad.id || previous.buttons !== buttons || previous.axes !== axes) {
    padInputs.set(pad.index, { id: pad.id, buttons, axes });
  }
  if (previous?.id !== pad.id) return (buttons | axes) !== 0;
  return ((buttons & ~previous.buttons) | (axes & ~previous.axes)) !== 0;
}

function claimBrowserPad(pad: Gamepad) {
  const now = performance.now();
  const sampledAt = pad.timestamp > 0 && pad.timestamp <= now + 1 ? Math.min(pad.timestamp, now) : now;
  const key = `browser:${pad.index}:${pad.id}`;
  lastPad = pad;
  if (browserClaim?.key !== key) browserClaim = { key, profile: browserPadProfile(pad.id) };
  const sample = { claim: browserClaim, at: sampledAt };
  if (!recentNativeInput || !samePadInput(sample, recentNativeInput)) {
    recentBrowserInput = sample;
    if (nativeState?.available) deferredBrowserInput = sample;
    else updatePadOwnership(claimPad(padOwnership, browserClaim, sampledAt));
  }
  if (sampledAt >= lastKeyboardOrPointerAt) {
    lastPadPress = Math.max(lastPadPress, sampledAt);
    setDevice("pad");
  }
}

function forgetBrowserPad(index: number) {
  padInputs.delete(index);
  menuPairs.delete(index);
  if (lastPad?.index !== index) return;
  if (deferredBrowserInput?.claim.key === browserClaim?.key) deferredBrowserInput = undefined;
  if (recentBrowserInput?.claim.key === browserClaim?.key) recentBrowserInput = undefined;
  const lostOwner = padOwnership.owner?.key === browserClaim?.key;
  lastPad = null;
  browserClaim = null;
  if (lostOwner) updatePadOwnership(initialPadOwnership(recentNativeInput?.claim ?? null));
}

type HorizontalMode = "pages" | "level" | "seek";
const horizontalTargets = new Set<{ priority: number; ref: { current: HorizontalMove }; mode: HorizontalMode }>();
export function useRightStick(handler: HorizontalMove, priority: number, active: boolean, mode: HorizontalMode = "pages") {
  const suspended = useSurfaceSuspended();
  active = active && !suspended;
  const ref = useRef(handler);
  ref.current = handler;
  useLayoutEffect(() => {
    if (!active) return;
    const target = { priority, ref, mode };
    horizontalTargets.add(target);
    return () => { horizontalTargets.delete(target); };
  }, [priority, active, mode]);
}
const repeatHorizontal = horizontalRepeater();
function rightTarget(levelOnly = false) {
  if (textEntryActive() || homeIntroPlaying()) return;
  const priority = topPriority();
  let selected: { priority: number; ref: { current: HorizontalMove }; mode: HorizontalMode } | undefined;
  for (const target of horizontalTargets) if (target.priority >= (selected?.priority ?? priority)) selected = target;
  if (selected && levelOnly && selected.mode === "pages") return;
  if (selected) return { owner: selected, move: selected.ref.current, page: selected.mode !== "level" };
  return focusedLevel(inputWindow.document);
}
function wakeFromStick() {
  markActivity();
  return wake();
}

// The right stick as read this frame, for the cover in focus to lean toward (coverLife.ts).
let rightStick = { x: 0, y: 0 };
let browserTilt: { x: number; y: number } | undefined;
/** The right stick as Aster read it this frame, from the native pad or the WebView's. */
export function currentRightStick() { return Math.hypot(rightStick.x, rightStick.y) > .2 || !browserTilt ? rightStick : browserTilt; }
let stickLeaning = false;

let lastPosition: { owner: Entry; at: number } | undefined;
let stickActive = false;

function activeActions(analog: boolean, position?: { x: number; y: number }): { actions: Set<Action>; vertical: number; viewPadId?: number } {
  let viewPadId: number | undefined;
  const out = new Set<Action>();
  rightStick = { x: 0, y: 0 };
  browserTilt = undefined;
  let vertical = 0;
  let moving = false;
  const browserPads = inputWindow.navigator.getGamepads?.() ?? [];
  let latest: Gamepad | undefined;
  const guidePressed = new Map<number, string>();
  let guidePadStillConnected = false;
  for (const pad of browserPads) {
    if (!pad?.connected) continue;
    if (nativeNavigation.length && pad.mapping === "standard") {
      const [, , x = 0, y = 0] = pad.axes;
      if (x*x + y*y > .04 && (!browserTilt || x*x + y*y > browserTilt.x**2 + browserTilt.y**2)) browserTilt = { x, y };
    }
    // Keep the WebView's handle for rumble and its source-specific identity fallback.
    if (recordPadInput(pad, analog) && (!latest || pad.timestamp > latest.timestamp ||
      pad.timestamp === latest.timestamp && pad.index === lastPad?.index)) {
      latest = pad;
    }
    if (pad.mapping === "standard" && "__TAURI_INTERNALS__" in window) {
      const touch = padProfile.model === "dualshock4" || padProfile.model === "dualsense";
      if (homeButtonsDown(homeShortcut, touch, key => !!pad.buttons[key]?.pressed)) guidePressed.set(pad.index, guideIdentity(pad));
      if (browserGuide?.lastPressed.has(pad.index)) guidePadStillConnected ||= browserGuide.lastPressed.get(pad.index) === guideIdentity(pad);
    }
  }
  const gamepads: readonly (NavigationGamepad | null)[] = nativeNavigation.length ? nativeNavigation : browserPads;
  const connected = new Set<number>();
  for (const pad of gamepads) {
    if (!pad?.connected) continue;
    connected.add(pad.index);
    // Andrea, 14 Dec: on a DualSense or DualShock 4 the navigation menu opens with a press of the touchpad
    // (button 17), not with Share.
    const touch = padProfile.model === "dualshock4" || padProfile.model === "dualsense";
    // A pad the WebView reads itself (index 0 and up) shows its own Home button, or the whole combination.
    const hidden = pad.index < 0 ? undefined : browserHomeChord(pad, "__TAURI_INTERNALS__" in window &&
      (!!pad.buttons[16]?.pressed && pad.mapping === "standard" || homeButtonsDown(homeShortcut, touch, key => !!pad.buttons[key]?.pressed)));
    const chord = !!pad.homeChord || !!hidden ||
      chordOwnsInput(homeShortcut, chordHeld.has(pad.index), touch, key => !!pad.buttons[key]?.pressed);
    if (chord) {
      pendingStick.delete(pad.index);
      chordHeld.add(pad.index);
      menuPairs.delete(pad.index);
    } else chordHeld.delete(pad.index);
    const touchpad = !!pad.buttons[17]?.pressed;
    const viewDown = touchpad || padProfile.family !== "playstation" && !!pad.buttons[8]?.pressed, menuDown = !!pad.buttons[9]?.pressed;
    let pair = menuPairs.get(pad.index);
    if (!chord && (viewDown || menuDown)) {
      if (!pair) { pair = {single: viewDown ? "view" : "menu", chord: false}; menuPairs.set(pad.index, pair); }
      // A paired press cannot also fire a single-button action on release.
      if (viewDown && menuDown) pair.chord = true;
    } else if (pair) {
      if (!pair.chord) {
        // Only a unique native View release identifies its SDL instance. Browser slots are unrelated.
        if (pair.single === "view") viewPadId = !out.has("view") && pad.index < -1 ? -pad.index - 1 : undefined;
        out.add(pair.single);
      }
      menuPairs.delete(pad.index);
    }
    for (const [i, action] of BUTTONS) {
      if (i === 8 || i === 9) continue;
      // A stick click can precede View/Menu by a frame. Like View and Menu,
      // dispatch the selected click on release only if it never formed a chord.
      if ((i === 10 || i === 11) && HOME_BUTTONS[homeShortcut].some(key => key === action)) {
        if (chord) pendingStick.delete(pad.index);
        else if (pad.buttons[i]?.pressed) pendingStick.add(pad.index);
        else if (pendingStick.delete(pad.index)) out.add(action);
        continue;
      }
      if (i === 16 && (homeShortcut || pad.mapping !== "standard")) continue;
      if (i === 16 && "__TAURI_INTERNALS__" in window) continue;
      if (hidden?.has(i)) continue;
      const b = pad.buttons[i];
      if (b && (b.pressed || b.value > 0.5)) out.add(action);
    }
    const [x = 0, y = 0, rightX = 0, rightY = 0] = pad.axes;
    moving ||= Math.hypot(x, y) > ANALOG_DEAD_ZONE || (pad.mapping === "standard" && Math.hypot(rightX, rightY) > .2);
    if (pad.mapping === "standard" && Math.hypot(rightX, rightY) > Math.hypot(rightStick.x, rightStick.y)) rightStick = { x: rightX, y: rightY };
    // The D-pad was read from the button table above. A two-axis editor gets
    // only the raw vector, never a second digital step past the navigation threshold.
    if (position) {
      if (x*x + y*y > position.x*position.x + position.y*position.y) {
        position.x = x;
        position.y = y;
      }
      continue;
    }
    if (x < -STICK) out.add("left");
    if (x > STICK) out.add("right");
    if (analog) {
      const candidate = pad.mapping === "standard" && Math.abs(rightY) > Math.abs(y) ? rightY : y;
      if (Math.abs(candidate) > Math.abs(vertical)) vertical = candidate;
    } else {
      if (y < -STICK) out.add("up");
      if (y > STICK) out.add("down");
    }
  }
  for (const index of menuPairs.keys()) if (!connected.has(index)) menuPairs.delete(index);
  for (const index of chordHeld) if (!connected.has(index)) chordHeld.delete(index);
  for (const index of pendingStick) if (!connected.has(index)) pendingStick.delete(index);
  for (const index of browserChordMuted.keys()) if (!connected.has(index)) browserChordMuted.delete(index);
  // A short stick gesture may never cross the digital navigation threshold.
  moving ||= !!browserTilt && Math.hypot(browserTilt.x, browserTilt.y) > .2;
  if (moving && !stickActive) setDevice("pad");
  stickActive = moving;
  for (const index of padInputs.keys()) if (!browserPads[index]?.connected) forgetBrowserPad(index);
  if (lastPad && (!browserPads[lastPad.index]?.connected || browserPads[lastPad.index]?.id !== lastPad.id)) {
    forgetBrowserPad(lastPad.index);
  }
  if (latest) claimBrowserPad(latest);
  if (guidePressed.size) {
    if (!browserGuide || !guidePadStillConnected) {
      browserGuide = { started: performance.now(), epoch: Date.now(), opened: false, lastPressed: guidePressed, scope: guideScope };
    }
    browserGuide.lastPressed = guidePressed;
    if (!browserGuide.opened && performance.now() - browserGuide.started >= 650) {
      browserGuide.opened = true;
      fallbackGuide(true, browserGuide);
    }
  } else if (browserGuide) {
    if (!browserGuide.opened && guidePadStillConnected) fallbackGuide(false, browserGuide);
    browserGuide = undefined;
  }
  return { actions: out, vertical, viewPadId };
}

// A handler that throws must not end the loop: the pad would stay dead until Aster restarts.
let lastInputError = 0;
let mainInputPolled = false;
// SDL publishes [] during gameplay. When the game closes, focus can arrive
// several frames before its first real sample. Don't replay the answer that
// just dismissed the game's dialog, even if requestAnimationFrame was paused.
let returningPad: { before: NavigationGamepad[]; until: number; sampled: boolean } | undefined;
/* An installer's dialog answers Start as Enter (app_controller.rs), and X or Y may answer it too. A press
   that closed the last window must not become Aster's menu or search when Aster comes back in front.
   Menu and View act on release, so a pair begun before the return is cancelled like a chord. */
const RETURN_GUARDED = ["a", "b", "x", "y"] as const;
function pausePad() {
  stickActive = false;
  if ((mainInputPolled || inputWindow !== window) && returningPad?.until !== Infinity) {
    returningPad = { before: nativeNavigation, until: Infinity, sampled: false };
  }
}
export const mainInputReady = () => mainInputPolled;
function poll(t: number) {
  try {
    const listening = pollFrame(t);
    if (!mainInputPolled && listening && inputWindow === window) mainInputPolled = true;
  }
  catch (error) {
    if (Date.now() - lastInputError > 5000) {
      lastInputError = Date.now();
      console.error(error);
      void import("./api").then(({ api }) => api.log("error", `input handler failed: ${error instanceof Error ? error.stack ?? error.message : String(error)}`), () => {});
    }
  }
  finally { scheduleInputFrame(); }
}

/** A line in aster.log about held buttons, at most one every 2 s. */
let inputLoggedAt = -Infinity;
function logInput(message: string) {
  const now = performance.now();
  if (now - inputLoggedAt < 2000) return;
  inputLoggedAt = now;
  void import("./api").then(({ api }) => api.log("info", `[ui] input: ${message}`), () => {});
}

function scheduleInputFrame() {
  inputFrame = inputWindow.requestAnimationFrame(() => poll(performance.now()));
}

function pollFrame(t: number) {
  const listening = acceptsPadInput();
  if (!listening) {
    pausePad();
    // A held button cannot start a second dashboard on focus return.
    if (browserGuide) browserGuide.opened = true;
    menuPairs.clear();
  }
  const input = listening && entries.some(e => e.verticalStick.current || e.positionStick?.current) ? leadEntry() : undefined;
  const analog = input?.verticalStick.current ? input : undefined;
  const position = input?.positionStick?.current ? { x: 0, y: 0 } : undefined;
  const { actions: now, vertical, viewPadId } = listening ? activeActions(!!analog, position) : { actions: new Set<Action>(), vertical: 0, viewPadId: undefined };
  if (listening && returningPad) {
    if (returningPad.until === Infinity) returningPad.until = t + 50;
    // A real, fresh neutral report is enough to re-arm immediately. The
    // fallback window covers missing reports, never a delay on every press.
    const up = !RETURN_GUARDED.some((action) => now.has(action)) && menuPairs.size === 0;
    const freshNeutral = up && nativeNavigation.length > 0 && nativeNavigation !== returningPad.before;
    if (freshNeutral || (t >= returningPad.until && (up || returningPad.sampled))) {
      returningPad = undefined;
    } else {
      // An absent pad just before the deadline is not a physical release.
      returningPad.sampled = nativeNavigation.length > 0 || padInputs.size > 0;
      for (const action of RETURN_GUARDED) {
        if (now.has(action) && !held.get(action)?.blocked) held.set(action, { since: t, last: t, blocked: true });
      }
      for (const pair of menuPairs.values()) pair.chord = true;
    }
  }
  if (position && input) {
    const dt = lastPosition?.owner === input ? Math.min(.036, Math.max(0, t - lastPosition.at) / 1000) : 0;
    lastPosition = { owner: input, at: t };
    if (Math.hypot(position.x, position.y) > ANALOG_DEAD_ZONE) lastInput = Date.now();
    input.positionStick?.current?.(position.x, position.y, dt);
  } else lastPosition = undefined;
  // A neutral SDL sample may coexist with a live standard WebView stick.
  // Route one sample per frame. The fallback can adjust levels, never page a menu.
  const fallback = browserTilt && Math.hypot(rightStick.x, rightStick.y) <= .2 ? browserTilt : undefined;
  const tilt = fallback ?? rightStick;
  const moved = repeatHorizontal(listening ? tilt.x : 0, tilt.y, t, () => rightTarget(!!fallback), wakeFromStick);
  if (moved) lastInput = Date.now();
  const canLean = !moved && listening && !analog && !position;
  const tipped = canLean && Math.hypot(tilt.x, tilt.y) > .2;
  if (tipped || stickLeaning) {
    // A selected cover can stay mounted under a menu, a game page or another tab.
    const priority = tipped ? topPriority() : -1;
    const surface = priority === Layer.modal ? "collection" : priority === Layer.overlay ? "search"
      : priority >= Layer.view && priority < Layer.page ? "view" : null;
    // Only a new tilt counts as activity. A resting offset must not keep the display awake.
    if (tipped && surface && !stickLeaning) lastInput = Date.now();
    lean(tilt.x, tilt.y, surface);
    if (tipped && !stickLeaning) logInput(`right stick: ${tilt !== rightStick || !nativeNavigation.length ? "web" : "native"}, surface=${surface}, target=${!!document.querySelector("[data-lean]")}`);
  }
  stickLeaning = tipped;
  if (deferredBrowserInput && t - deferredBrowserInput.at >= PAD_HANDOFF_MS) {
    const { claim, at } = deferredBrowserInput;
    deferredBrowserInput = undefined;
    if (!recentNativeInput || at >= recentNativeInput.at) updatePadOwnership(claimPad(padOwnership, claim, at));
  }
  if (padOwnership.pending) updatePadOwnership(settlePadClaim(padOwnership, t));
  if (lastAnalog && (lastAnalog.owner !== analog || Math.abs(vertical) <= ANALOG_DEAD_ZONE)) {
    lastAnalog.owner.verticalStick.current?.(0, 0);
    lastAnalog = null;
  }
  if (analog && Math.abs(vertical) > ANALOG_DEAD_ZONE) {
    const strength = (Math.min(1, Math.abs(vertical)) - ANALOG_DEAD_ZONE) / (1 - ANALOG_DEAD_ZONE);
    const seconds = Math.min(.04, (t - (lastAnalog?.at ?? t)) / 1000);
    if (!lastAnalog) {
      markActivity();
    } else {
      lastInput = Date.now();
    }
    analog.verticalStick.current?.(Math.sign(vertical) * strength ** 1.4, seconds);
    lastAnalog = { owner: analog, at: t };
  }
  const wasFast = repeatingPad.size > 0;
  repeatingPad.clear();
  for (const direction of DIRECTIONS) {
    const press = held.get(direction);
    if (now.has(direction) && press && !press.pointerInterrupted && t - press.since > FIRST_REPEAT) repeatingPad.add(direction);
  }
  if (wasFast !== (repeatingPad.size > 0)) {
    syncFastNavigation();
  }
  for (const action of now) {
    const h = held.get(action);
    if (!h) {
      setDevice("pad");
      const entry = dispatch(action, false, "browserPad", "press", undefined, action === "view" ? viewPadId : undefined);
      const owner = entry?.repeatPad.current?.(action) ? entry : undefined;
      held.set(action, { since: t, last: t, owner });
    } else if (!h.blocked && !h.pointerInterrupted && (h.owner || REPEATS.has(action)) && t - h.since > FIRST_REPEAT) {
      const heldMs = t - h.since;
      const rate = heldMs > REPEAT_ACCELERATES_AFTER ? REPEAT_FAST : REPEAT_SLOW;
      if (t - h.last >= rate) {
        if (h.owner && (leadEntry() !== h.owner || !h.owner.repeatPad.current?.(action))) {
          logInput(`held ${action} stopped repeating: the screen that owned it ${leadEntry() !== h.owner ? "is no longer in front" : "no longer repeats it"}`);
          h.blocked = true;
          continue;
        }
        h.last = t;
        setDevice("pad", true);
        if (HORIZONTAL_DIRECTIONS.has(action)) {
          const previousBudget = horizontalPadRepeatMs;
          horizontalPadRepeatMs = Math.min(rate, Math.max(REPEAT_FAST, REPEAT_ACCELERATES_AFTER - heldMs));
          try { dispatch(action, true, "browserPad"); }
          finally { horizontalPadRepeatMs = previousBudget; }
        } else {
          dispatch(action, true, "browserPad");
        }
      }
    }
  }
  for (const [action, h] of held) {
    if (now.has(action)) continue;
    held.delete(action);
    if (h.owner && !h.blocked && listening && leadEntry() === h.owner &&
        h.owner.repeatPad.current?.(action)) dispatch(action, false, "browserPad", "release");
  }
  if (resumeAfterYouTubeBack && !nativeYouTubeBackHeld && !now.has("b") && !now.has("lb")) {
    // While the site closes, poll both sources even when SDL supplies normal navigation.
    const browserBackHeld = [...(window.navigator.getGamepads?.() ?? [])].some(pad => pad?.connected &&
      [pad.buttons[1], pad.buttons[4]].some(button => button?.pressed || (button?.value ?? 0) > .5));
    if (!browserBackHeld) {
      const finish = resumeAfterYouTubeBack;
      resumeAfterYouTubeBack = undefined;
      finish();
    }
  }
  return listening;
}

/** Stops any rumble still running: when Aster loses the focus the browser never ends it by itself. */
export function stopRumble() {
  const actuator = (lastPad as (Gamepad & { vibrationActuator?: { reset?: () => Promise<unknown> } }) | null)?.vibrationActuator;
  actuator?.reset?.()?.catch?.(() => {});
}
if (typeof window !== "undefined") {
  window.addEventListener("blur", stopRumble);
  document.addEventListener("visibilitychange", () => { if (document.hidden) stopRumble(); });
}

export function rumble(strong = 0.35, weak = 0.7, duration = 140) {
  const actuator = (lastPad as (Gamepad & { vibrationActuator?: { playEffect?: Function } }) | null)?.vibrationActuator;
  actuator?.playEffect?.("dual-rumble", { duration, strongMagnitude: strong, weakMagnitude: weak }).catch?.(() => {});
}

// ---- Keyboard -------------------------------------------------------------

const KEYS: Record<string, Action> = {
  ArrowUp: "up", ArrowDown: "down", ArrowLeft: "left", ArrowRight: "right",
  Enter: "a", " ": "a", Escape: "b", Backspace: "b",
  // Andrea, 14 Dec: no function keys, letters that mean something. S search, Z the X action, 1 and 2 the
  // tabs, 3 and 4 the categories, Tab the Control Center, A the activities, O the options. The navigation
  // menu is Esc, which already opens it from the first level. F10 stays only for a text field, where a
  // letter is typed instead.
  z: "x", s: "y", "1": "lb", "2": "rb", "3": "lt", "4": "rt",
  Tab: "home", "/": "search", a: "r3", o: "menu", F10: "menu", ContextMenu: "menu",
};
// Keys that still navigate while a text field is focused.
const TEXT_SAFE = new Set(["ArrowUp", "ArrowDown", "Escape", "Enter", "F2"]);

// ---- Mouse side buttons ---------------------------------------------------

const MOUSE_BACK = 3;
const MOUSE_FORWARD = 4;
let pointerBack = false;
let lastPointerBack = -Infinity;

/**
 * The mouse Back button (XButton1) is the B button: it replays Escape on the focused
 * element, so local Escape handlers (inline keyboard, text fields, editors) and the
 * layered "b" dispatch behave exactly as for the controller/keyboard. Forward is inert.
 * WebView2 would otherwise run its own history navigation on these buttons.
 */
function onMouseSide(e: MouseEvent) {
  if (e.button !== MOUSE_BACK && e.button !== MOUSE_FORWARD) return;
  // Cancelling pointerdown would suppress mousedown, so pointer events only stop here.
  if (!e.type.startsWith("pointer")) e.preventDefault();
  e.stopPropagation();
  if (e.type !== "mousedown" || e.button !== MOUSE_BACK || !e.isTrusted) return;
  lastPointerBack = performance.now();
  replayBack();
}

function replayBack() {
  const page = inputWindow.document;
  const target = page.activeElement ?? page.body;
  pointerBack = true;
  try {
    target.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", code: "Escape", bubbles: true, cancelable: true, composed: true }));
  } finally {
    pointerBack = false;
  }
}

let lastPadPress = -Infinity;
/** A key that arrives while a pad button is down, or right after a press, comes from the pad. */
function padSendsKeys() {
  return performance.now() - lastPadPress < PAD_HANDOFF_MS;
}

function onKey(e: KeyboardEvent) {
  // Some mouse drivers report the side buttons as Browser Back/Forward keys instead.
  if (e.key === "BrowserBack" || e.key === "BrowserForward") {
    e.preventDefault();
    e.stopImmediatePropagation();
    // A driver that sends both the button and the key must not go back twice.
    if (e.key === "BrowserBack" && !e.repeat && performance.now() - lastPointerBack > 400) replayBack();
    return;
  }
  const target = e.target as HTMLElement | null;
  const typing = (target?.tagName === "INPUT" && target.getAttribute("type") !== "range" && !target.hasAttribute("data-aster-navigation")) || target?.tagName === "TEXTAREA";
  if (e.isComposing || e.keyCode === 229) return;
  if (textEntryActive() && (e.key === "F1" || e.key === "Tab" || e.key === "F2")) {
    if (e.key === "F2" || textEntryBlocksHome()) {
      e.preventDefault();
      return;
    }
  }
  if (typing && e.key !== "F1" && e.key !== "Tab" && !TEXT_SAFE.has(e.key) && !(textEntryActive() && e.key === "F10")) {
    lastKeyboardOrPointerAt = performance.now();
    setDevice("keys");
    markActivity();
    return;
  }
  if (e.ctrlKey || e.metaKey || e.altKey || (e.shiftKey && e.key === "Tab")) return;
  const action = KEYS[e.key] ?? KEYS[e.key.toLowerCase()];
  if (!action) return;
  e.preventDefault();
  // The mouse stays the active device: hints and focus rings must not jump to the keyboard.
  // Nor does a pad that sends keys of its own (Steam Input's desktop layout, Windows
  // controller mappings): the hints keep showing the pad's buttons.
  if (!pointerBack && !e.repeat && !padSendsKeys()) {
    lastKeyboardOrPointerAt = performance.now();
    setDevice("keys");
  }
  // Andrea, 10 Dec (E53): a held key repeats where the screen asks for it, as a held pad button does
  // (the on-screen keyboard repeats F, Delete, as well as Q and E, which move the cursor).
  if (e.repeat && !REPEATS.has(action) && !leadEntry()?.repeatPad.current?.(action)) return;
  if (e.repeat && DIRECTIONS.has(action) && !repeatingKeys.has(action)) {
    repeatingKeys.add(action);
    syncFastNavigation();
  }
  dispatch(action, e.repeat, "interface", undefined, pointerBack ? undefined : e.key);
}

const MOUSE_IDLE_MS = 2500;
let gamingCursorDelay: number | null | undefined;
let restartPointerTimer: (() => void) | undefined;
export function configureGamingCursor(active: boolean, autoHide: boolean, idle: number) {
  gamingCursorDelay = active ? autoHide ? Math.min(5000, Math.max(250, idle || 250)) : null : undefined;
  restartPointerTimer?.();
}

function installMouseIdle(window: Window, signal: AbortSignal) {
  const document = window.document;
  const frame = document.documentElement;
  let lastX: number | undefined;
  let lastY: number | undefined;
  let timeout: number | undefined;
  let rest: number | undefined;
  const reveal = () => {
    window.clearTimeout(timeout);
    window.clearTimeout(rest);
    frame.removeAttribute("data-mouse-idle");
    frame.removeAttribute("data-mouse-rest");
  };
  let buttons = 0;
  const resetIdle = () => {
    reveal();
    if (buttons || document.hidden) return;
    // Everywhere in Aster a mouse left alone takes its pointer away; where the screen is all picture (a film,
    // the screensaver) it goes sooner, after the delay chosen in the settings.
    rest = window.setTimeout(() => { if (!document.hidden) frame.setAttribute("data-mouse-rest", ""); }, MOUSE_IDLE_MS);
    if (gamingCursorDelay === null) return;
    timeout = window.setTimeout(() => {
      if (!document.hidden && gamingCursorDelay !== null) frame.setAttribute("data-mouse-idle", "");
    }, gamingCursorDelay ?? MOUSE_IDLE_MS);
  };
  /** The mouse has not been touched: no pointer, and the timers start with its next movement. */
  const hide = () => {
    reveal();
    frame.setAttribute("data-mouse-rest", "");
    frame.setAttribute("data-mouse-idle", "");
  };
  restartPointerTimer = () => { if (!frame.hasAttribute("data-mouse-rest")) resetIdle(); };
  // Aster opens without a pointer: it appears when the mouse moves.
  hide();
  // A hidden pointer comes back for a movement meant as one, not for a mouse nudged on the sofa.
  let nudged = 0;
  let nudgedAt = 0;
  const point = (event: PointerEvent | WheelEvent) => {
    if (!event.isTrusted) return;
    // The Home composing itself after setup takes no input: the mouse doesn't even take the focus over.
    if (homeIntroPlaying()) return;
    if ("pointerType" in event && event.pointerType !== "mouse") {
      if (event.type === "pointerdown") {
        for (const press of held.values()) press.pointerInterrupted = true;
        lastKeyboardOrPointerAt = performance.now();
        showDevice("keys");
      }
      return;
    }
    // The window coming back under a mouse that is not moving reports where the pointer is: that is no movement.
    if (event.type === "pointerenter") return;
    if (event.type === "pointermove") {
      // Only the distance from where the pointer was last seen counts: the first report after the window
      // appears, or comes back, only says where the pointer is.
      const known = lastX !== undefined && lastY !== undefined;
      const travelled = known ? Math.abs(event.clientX - lastX!) + Math.abs(event.clientY - lastY!) : 0;
      lastX = event.clientX;
      lastY = event.clientY;
      if (!travelled) return;
      if (frame.hasAttribute("data-mouse-rest") || frame.hasAttribute("data-pad-cursor")) {
        const now = performance.now();
        if (now - nudgedAt > 400) nudged = 0;
        nudgedAt = now;
        nudged += travelled;
        if (nudged < 4) return;
      }
      nudged = 0;
    } else {
      lastX = event.clientX;
      lastY = event.clientY;
    }
    // A held navigation button must be released before it can reclaim focus from the mouse.
    for (const press of held.values()) press.pointerInterrupted = true;
    lastKeyboardOrPointerAt = performance.now();
    frame.removeAttribute("data-pad-cursor");
    frame.setAttribute("data-pointer-navigation", "");
    showDevice("keys");
    if (window === globalThis.window && event.type === "pointerdown" && (event.button === 0 || event.button === 2)) {
      showPointerRipple(event.clientX, event.clientY, event.button === 2);
    }
    buttons = event.buttons;
    resetIdle();
  };
  for (const type of ["pointermove", "pointerdown", "pointerup", "wheel"] as const) {
    window.addEventListener(type, point, { capture: true, passive: true, signal });
  }
  frame.addEventListener("pointerenter", point, { passive: true, signal });
  const leave = () => {
    buttons = 0;
    hide();
    frame.removeAttribute("data-pointer-navigation");
    lastX = lastY = undefined;
  };
  frame.addEventListener("pointerleave", leave, { signal });
  // Andrea, 11 Dec: holding left or right on the Home, the covers stopped after a while though the stick was still
  // held. Coming back to the window ended every held press, and Aster's own background windows (Discord, YouTube,
  // the curtain) take the front for an instant and give it back. Only a real absence ends a held press now.
  let blurredAt: number | undefined;
  const restorePointer = () => {
    buttons = 0;
    lastX = lastY = undefined;
    const away = blurredAt === undefined ? Infinity : performance.now() - blurredAt;
    blurredAt = undefined;
    if (away > 600) {
      if (held.size) logInput(`held ${[...held.keys()].join("+")} ended: Aster came back after ${Math.round(away)} ms away`);
      for (const press of held.values()) press.pointerInterrupted = true;
    } else if (held.size) {
      logInput(`held ${[...held.keys()].join("+")} kept: Aster was away only ${Math.round(away)} ms`);
    }
    // Coming back to Aster shows no pointer by itself: only the mouse moving does.
    hide();
  };
  window.addEventListener("focus", restorePointer, { signal });
  window.addEventListener("blur", () => { blurredAt = performance.now(); leave(); }, { signal });
  document.addEventListener("visibilitychange", () => document.hidden ? leave() : restorePointer(), { signal });
  signal.addEventListener("abort", reveal, { once: true });
}

function bindInputWindow(window: Window, signal: AbortSignal) {
  window.addEventListener("keydown", onKey, { signal });
  if (window !== globalThis.window) {
    window.addEventListener("click", pointerFeedback, { capture: true, passive: true, signal });
    window.addEventListener("contextmenu", pointerFeedback, { capture: true, passive: true, signal });
  }
  window.addEventListener("gamepaddisconnected", (event) => {
    const index = event.gamepad.index;
    guideConnections.set(index, (guideConnections.get(index) ?? 0) + 1);
    forgetBrowserPad(index);
  }, { signal });
  for (const type of ["pointerdown", "pointerup", "mousedown", "mouseup", "auxclick"] as const) {
    window.addEventListener(type, onMouseSide, { capture: true, signal });
  }
  window.addEventListener("keyup", (event) => {
    const action = KEYS[event.key];
    if (action && repeatingKeys.delete(action)) syncFastNavigation();
  }, { signal });
  window.addEventListener("blur", () => {
    if (inputWindow === window && !acceptsPadInput()) { guideScope++; pausePad(); }
    repeatingKeys.clear();
    repeatingPad.clear();
    syncFastNavigation();
  }, { signal });
  window.document.addEventListener("visibilitychange", () => {
    if (inputWindow === window && window.document.hidden) { guideScope++; pausePad(); }
  }, { signal });
  // Touch and mouse never go through dispatch(), but they are activity all the same:
  // without this, a tap woke the screensaver and the next idle check put it straight back.
  for (const type of ["pointerdown", "pointermove", "wheel"] as const) {
    window.addEventListener(type, markActivity, { passive: true, capture: true, signal });
  }
  installMouseIdle(window, signal);
}

export function bindPanelInput(panel: Window, ticket: number) {
  const listeners = new AbortController();
  inputWindow.cancelAnimationFrame(inputFrame);
  guideScope++;
  inputWindow = panel;
  inputPanelTicket = ticket;
  // The popup can acquire focus even before the first main-frame sample.
  pausePad();
  bindInputWindow(panel, listeners.signal);
  scheduleInputFrame();
  return () => {
    if (inputWindow !== panel) return;
    if (!panel.closed) panel.cancelAnimationFrame(inputFrame);
    listeners.abort();
    guideScope++;
    inputWindow = window;
    inputPanelTicket = undefined;
    restartPointerTimer = mainPointerTimer;
    scheduleInputFrame();
  };
}

let mainPointerTimer: (() => void) | undefined;
let started = false;
export function startInput() {
  if (started) return;
  started = true;
  if ("__TAURI_INTERNALS__" in window) {
    void import("@tauri-apps/api/event").then(({ listen }) =>
      listen<[number, boolean]>("aster-projection-input", ({ payload }) => projectionInput(payload), { target: "main" })
    ).catch(() => {});
    for (const type of ["keydown", "keypress", "beforeinput", "pointerdown", "pointerup", "mousedown",
      "mouseup", "click", "dblclick", "auxclick", "contextmenu", "wheel"]) {
      window.addEventListener(type, shieldProjection, { capture: true, passive: false });
    }
  }
  bindInputWindow(window, new AbortController().signal);
  mainPointerTimer = restartPointerTimer;
  scheduleInputFrame();
}
