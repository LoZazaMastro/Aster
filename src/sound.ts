// UI sounds synthesised with WebAudio: no assets, nothing to load.

let ctx: AudioContext | null = null;
let master: GainNode | null = null;
let enabled = true;
export const DEFAULT_SOUND_VOLUME = 100;
let volume = DEFAULT_SOUND_VOLUME;
let cueRevision = 0;
export const soundRevision = () => cueRevision;
type Cue = (context: AudioContext, output: GainNode) => void;
let pendingCue: { play: Cue; at: number } | null = null;
let resuming: Promise<void> | null = null;

/** How long after the player's last input the speakers stay held. */
const AWAKE_FOR = 2 * 60_000;
/** Far below hearing, but not zero, which is all Chromium checks for. */
const HUM_LEVEL = 1e-4;
const RESUME_CUE_MAX_AGE = 1500;
const CUE_RELEASE = .008;
let hum: ConstantSourceNode | null = null;
let humStop = 0;

const soundIsOn = () => enabled && volume > 0;
const outputLevel = () => enabled ? 7.2 * volume / 100 : 0;

function updateSoundOutput() {
  if (master) master.gain.value = outputLevel();
  if (soundIsOn()) {
    keepSoundAwake();
  } else {
    pendingCue = null;
    stopHum();
  }
}

export function setSoundEnabled(on: boolean) {
  enabled = on;
  updateSoundOutput();
}

export function setSoundVolume(percent: number) {
  volume = Number.isFinite(percent) ? Math.max(0, Math.min(100, percent)) : DEFAULT_SOUND_VOLUME;
  updateSoundOutput();
}

/** Creating the context costs ~100 ms; do it up front instead of on the first key press. */
export function warmUpSound() {
  if (ctx && ctx.state !== "closed") return;
  let context: AudioContext;
  try { context = new AudioContext(); } catch { return; }
  stopHum();
  ctx = context;
  master = context.createGain();
  master.gain.value = outputLevel();
  // Keep the normal cue levels and leave headroom for the background player's peaks.
  const limiter = context.createWaveShaper();
  limiter.curve = Float32Array.from({ length: 2049 }, (_, index) => {
    const sample = index / 1024 - 1;
    const level = Math.abs(sample);
    const limited = level > .50 ? .50 + .12 * Math.tanh((level - .50) / .12) : level;
    return Math.sign(sample) * limited;
  });
  master.connect(limiter).connect(context.destination);
  resuming = null;
  context.addEventListener("statechange", () => onStateChange(context));
  keepSoundAwake();
}

function stopHum() {
  clearTimeout(humStop);
  hum?.stop();
  hum?.disconnect();
  hum = null;
}

/**
 * After half a minute of silence Chromium lets go of the speakers, and the first sound after that
 * comes late while it takes them back. A signal too quiet to hear holds them while the player is
 * around; it stops a while after the last input, and while Aster is out of sight, so that
 * Windows can still sleep.
 */
export function keepSoundAwake() {
  if (!soundIsOn() || ctx?.state !== "running" || document.hidden) return;
  clearTimeout(humStop);
  humStop = window.setTimeout(stopHum, AWAKE_FOR);
  if (hum) return;
  hum = ctx.createConstantSource();
  hum.offset.value = HUM_LEVEL;
  hum.connect(ctx.destination);
  hum.start();
}

function onStateChange(context: AudioContext) {
  if (ctx !== context) return;
  if (context.state !== "running") { stopHum(); return; }
  keepSoundAwake();
  const cue = pendingCue;
  pendingCue = null;
  if (soundIsOn() && !document.hidden && master && cue && performance.now() - cue.at < RESUME_CUE_MAX_AGE) cue.play(context, master);
}

/**
 * Andrea, 10 Dec: «Quando si rientra da un gioco i suoni dell'interfaccia di aster non funzionano». During a game
 * Chromium suspends the context; a resume asked then could stay pending for good, and every later cue only
 * waited behind it. A resume that has not landed in a second no longer blocks the next one, and a context that
 * still does not run is replaced by a new one, which also takes back an audio device a game held.
 */
const RESUME_WAIT = 1000;
let resumingSince = 0;
/** Keep the audio context alive while a headphone chain is using it. */
let holders = 0;

/** E94: the Control Center opens (over a game, usually). If a game left the sounds' context stopped, a
 *  fresh one is made now, so the first move in the panel is already heard. */
export function wakeSound() {
  if (!ctx || ctx.state === "running" || holders > 0) return;
  logSound(`panel opened with the context ${ctx.state}: making a new one`);
  rebuiltAt = performance.now();
  rebuildSound();
}

function rebuildSound() {
  if (holders > 0) return;
  const old = ctx;
  stopHum();
  ctx = null;
  master = null;
  resuming = null;
  if (old && old.state !== "closed") void old.close().catch(() => {});
  warmUpSound();
  const fresh = ctx as AudioContext | null;
  if (fresh && fresh.state !== "running") void fresh.resume().then(() => onStateChange(fresh), () => {});
}

function resumeSound(trustedGesture = false) {
  const current = ctx;
  if (!current || current.state === "running" || current.state === "closed") return;
  if (resuming && !trustedGesture && performance.now() - resumingSince < RESUME_WAIT) return;
  const attempt = current.resume();
  resuming = attempt;
  resumingSince = performance.now();
  void attempt.then(() => onStateChange(current), () => {}).finally(() => { if (resuming === attempt) resuming = null; });
  window.setTimeout(() => {
    if (ctx === current && current.state !== "running" && soundIsOn() && !document.hidden) rebuildSound();
  }, RESUME_WAIT + 200);
}

// Back in Aster after a while away (a game, an app): start again with a fresh context, so the first cue plays.
let blurredAt = 0;
window.addEventListener("blur", () => { blurredAt = performance.now(); });
window.addEventListener("focus", () => {
  const away = blurredAt && performance.now() - blurredAt > 5000;
  blurredAt = 0;
  if (away && ctx && soundIsOn()) rebuildSound();
});

function unlockFromGesture(event: Event) {
  if (!soundIsOn() || !event.isTrusted) return;
  warmUpSound();
  resumeSound(true);
}
for (const event of ["pointerdown", "pointerup", "keydown"] as const) {
  window.addEventListener(event, unlockFromGesture, { capture: true, passive: true });
}

const NATIVE_TOGGLE = 'input[type="checkbox"], input[type="radio"]';
const DISABLED_CONTROL = ':disabled, [aria-disabled="true"], [inert]';
const toggleListeners = new WeakMap<Element, () => void>();
const silentControl = () => {};

function checkedValue(control: Element) {
  if (control.matches(NATIVE_TOGGLE)) return (control as HTMLInputElement).checked;
  const value = control.getAttribute("aria-checked");
  return value === "true" ? true : value === "false" ? false : undefined;
}

/** Prepare before handling an action, then check the switch that really changed after it.
 *  A rejected save, cancelled confirmation or ignored press has no switch sound. */
export function prepareControlFeedback(control: Element | null, action: "a" | "b", nativeClick = false): (() => void) | undefined {
  if (!control || control.closest(DISABLED_CONTROL)) return;
  // The dropdown knows when it actually opens/closes, including an option clicked with A.
  if (control.closest("[data-preference-option]") ||
      (control.closest("[data-preference-picker]") && control.matches('[aria-haspopup="listbox"]') &&
        (action === "a" || control.getAttribute("aria-expanded") === "true"))) return silentControl;
  if (action !== "a") return;
  const element = control.closest(`[aria-checked], ${NATIVE_TOGGLE}`);
  if (!element) return;
  const toggle = element;
  const before = checkedValue(toggle);
  if (before === undefined) return;
  return () => {
    toggleListeners.get(toggle)?.();
    const native = nativeClick && toggle.matches(NATIVE_TOGGLE);
    const observer = new MutationObserver(review);
    const timer = window.setTimeout(dispose, 2000);
    function dispose() {
      observer.disconnect();
      toggle.removeEventListener("change", nativeChanged);
      window.clearTimeout(timer);
      toggleListeners.delete(toggle);
    }
    function play(checked: boolean) {
      dispose();
      if (checked) sound.toggleOn();
      else sound.toggleOff();
    }
    function nativeChanged() {
      const after = checkedValue(toggle);
      if (after !== undefined && (native || after !== before)) play(after);
    }
    function review() {
      if (!toggle.isConnected) { dispose(); return; }
      if (!native) nativeChanged();
    }
    toggleListeners.set(toggle, dispose);
    toggle.addEventListener("change", nativeChanged);
    observer.observe(toggle, { attributeFilter: ["aria-checked"] });
    review();
  };
}

export function pointerFeedback(event: MouseEvent) {
  const context = event.type === "contextmenu";
  if (!event.isTrusted || (context ? event.button !== 2 : event.button !== 0)) return;
  const target = event.composedPath().find((node): node is Element => (node as Element | null)?.nodeType === 1);
  const clickable = target?.closest(context ? "[data-ui-context]" :
    'button, a[href], label, [data-ui-click], [role="button"], [role="link"], [role="tab"], [role="option"], [role^="menuitem"], [role="checkbox"], [role="switch"], input[type="checkbox"], input[type="radio"]');
  const control = clickable?.tagName === "LABEL" ? (clickable as HTMLLabelElement).control : clickable;
  if (!control || control.closest(DISABLED_CONTROL)) return;
  // The keyboard activates native checkboxes itself. Other keyboard actions are routed by input.ts.
  if (!context && event.detail === 0 && !control.matches(NATIVE_TOGGLE)) return;
  const semantic = !context && prepareControlFeedback(control, "a", true);
  if (semantic) { semantic(); return; }
  const clicked = context ? sound.open : control.matches('[role="tab"]') ? sound.tab : sound.select;
  const now = cueRevision;
  window.setTimeout(() => {
    // Hint buttons and some actions already play their own cue.
    if (now === cueRevision) clicked();
  }, 0);
}
window.addEventListener("click", pointerFeedback, { capture: true, passive: true });
window.addEventListener("contextmenu", pointerFeedback, { capture: true, passive: true });
document.addEventListener("visibilitychange", () => {
  if (document.hidden) { pendingCue = null; stopHum(); }
  else keepSoundAwake();
});

/** At most one line every few seconds: what the sounds' context was doing when a cue could not play. */
let loggedAt = -Infinity;
function logSound(message: string) {
  const now = performance.now();
  if (now - loggedAt < 5000) return;
  loggedAt = now;
  void import("./api").then(({ api }) => api.log("info", `ui sounds: ${message} focus=${document.hasFocus()} holders=${holders}`)).catch(() => {});
}

/** Andrea, 11 Dec (E87): with a game running, the Control Center made no sound. The context a game left
 *  suspended waited for a resume that did not come: a cue that finds it stopped asks for a fresh one at once,
 *  at most every two seconds. */
let rebuiltAt = -Infinity;

export function cue(play: Cue) {
  return () => {
    if (!soundIsOn() || document.hidden) return;
    cueRevision++;
    warmUpSound();
    if (!ctx || !master) return;
    if (ctx.state === "running") {
      pendingCue = null;
      keepSoundAwake();
      play(ctx, master);
    } else {
      // Keep the most recent full effect while Chromium restores the audio device.
      pendingCue = { play, at: performance.now() };
      logSound(`cue waiting, context ${ctx.state}`);
      if (performance.now() - rebuiltAt > 2000 && holders === 0) {
        rebuiltAt = performance.now();
        rebuildSound();
      } else resumeSound();
    }
  };
}

function tone(c: AudioContext, out: GainNode, freq: number, dur: number, opts: {
  type?: OscillatorType; gain?: number; to?: number; delay?: number; hold?: number; attack?: number;
} = {}) {
  const t = c.currentTime + (opts.delay ?? 0);
  const osc = c.createOscillator();
  const g = c.createGain();
  osc.type = opts.type ?? "sine";
  osc.frequency.setValueAtTime(freq, t);
  if (opts.to) osc.frequency.exponentialRampToValueAtTime(opts.to, t + dur);
  g.gain.setValueAtTime(0, t);
  const attackGain = opts.gain ?? 0.05;
  const attackEnd = t + (opts.attack ?? .006);
  g.gain.linearRampToValueAtTime(attackGain, attackEnd);
  if (opts.hold) g.gain.setValueAtTime(attackGain, attackEnd + opts.hold);
  g.gain.exponentialRampToValueAtTime(0.0001, t + dur);
  g.gain.linearRampToValueAtTime(0, t + dur + CUE_RELEASE);
  osc.connect(g).connect(out);
  osc.start(t);
  osc.stop(t + dur + CUE_RELEASE);
  osc.onended = () => { osc.disconnect(); g.disconnect(); };
}

function whoosh(c: AudioContext, out: GainNode, dur: number, from: number, to: number, gain = 0.06) {
  const t = c.currentTime;
  const buf = c.createBuffer(1, Math.ceil(c.sampleRate * (dur + CUE_RELEASE)), c.sampleRate);
  const data = buf.getChannelData(0);
  for (let i = 0; i < data.length; i++) data[i] = Math.random() * 2 - 1;
  const src = c.createBufferSource();
  src.buffer = buf;
  const filter = c.createBiquadFilter();
  filter.type = "bandpass";
  filter.Q.value = 1.4;
  filter.frequency.setValueAtTime(from, t);
  filter.frequency.exponentialRampToValueAtTime(to, t + dur);
  const g = c.createGain();
  g.gain.setValueAtTime(0, t);
  g.gain.linearRampToValueAtTime(gain, t + dur * 0.35);
  g.gain.exponentialRampToValueAtTime(0.0001, t + dur);
  g.gain.linearRampToValueAtTime(0, t + dur + CUE_RELEASE);
  src.connect(filter).connect(g).connect(out);
  src.onended = () => { src.disconnect(); filter.disconnect(); g.disconnect(); };
  src.start(t);
}

export function sliderSound(previous: number, value: number, max = 100) {
  if (!Number.isFinite(value) || !Number.isFinite(max) || max <= 0) return;
  const next = Math.max(0, Math.min(max, value));
  if (next === previous) return;
  cueHook?.("slider");
  const semitones = [0, 2, 4, 7, 9, 12, 14, 16, 19, 21, 24];
  const pitch = 293.665 * 2 ** (semitones[Math.round((semitones.length - 1) * next / max)] / 12);
  cue((context, output) => pluck(context, output, pitch, .067, .055))();
}

// D, F sharp, A and E are shared with the ambient loop. A short octave brightens
// the start while the fundamental gives the cue its body.
const D = 293.665, E = 329.628, F_SHARP = 369.994, A = 440;
function pluck(c: AudioContext, out: GainNode, pitch: number, length: number, gain: number, delay = 0) {
  tone(c, out, pitch, length, { gain, delay, attack: .003, hold: .002 });
  tone(c, out, pitch * 2, Math.min(.035, length), { gain: gain * .16, delay, attack: .002 });
}

export const sound = {
  erase: cue((c, out) => tone(c, out, E * 2, .041, { gain: .044, to: D, attack: .003 })),
  caret: cue((c, out) => pluck(c, out, E * 2, .028, .038)),
  move: cue((c, out) => pluck(c, out, A, .039, .062)),
  edge: cue((c, out) => pluck(c, out, D / 2, .064, .071)),
  select: cue((c, out) => {
    pluck(c, out, D * 2, .099, .069);
    pluck(c, out, A * 2, .114, .035, .031);
  }),
  success: cue((c, out) => {
    pluck(c, out, D * 2, .147, .065);
    pluck(c, out, F_SHARP * 2, .165, .048, .058);
    pluck(c, out, A * 2, .225, .047, .109);
  }),
  back: cue((c, out) => {
    pluck(c, out, A, .079, .062);
    pluck(c, out, D, .092, .039, .026);
  }),
  tab: cue((c, out) => {
    pluck(c, out, E, .06, .054);
    pluck(c, out, A, .073, .027, .023);
  }),
  open: cue((c, out) => {
    pluck(c, out, D, .115, .054);
    pluck(c, out, E * 2, .15, .034, .032);
  }),
  navigationOpen: cue((c, out) => {
    pluck(c, out, D, .115, .056);
    pluck(c, out, A, .158, .04, .032);
    pluck(c, out, E * 2, .175, .025, .09);
  }),
  navigationClose: cue((c, out) => {
    pluck(c, out, E * 2, .079, .042);
    pluck(c, out, D, .156, .056, .035);
  }),
  activitiesOpen: cue((c, out) => {
    pluck(c, out, F_SHARP, .12, .049);
    pluck(c, out, A, .156, .034, .039);
    pluck(c, out, D * 2, .166, .027, .086);
  }),
  activitiesClose: cue((c, out) => {
    pluck(c, out, D * 2, .102, .042);
    pluck(c, out, F_SHARP, .128, .044, .032);
  }),
  toggleOn: cue((c, out) => {
    pluck(c, out, F_SHARP, .057, .055);
    pluck(c, out, A, .074, .04, .018);
  }),
  toggleOff: cue((c, out) => {
    pluck(c, out, F_SHARP, .053, .052);
    pluck(c, out, D, .071, .039, .017);
  }),
  dropdownOpen: cue((c, out) => {
    pluck(c, out, A, .065, .053);
    pluck(c, out, E * 2, .084, .033, .022);
  }),
  dropdownClose: cue((c, out) => {
    pluck(c, out, E * 2, .053, .041);
    pluck(c, out, A, .069, .045, .018);
  }),
  launch: cue((c, out) => {
    pluck(c, out, D / 2, .22, .059);
    pluck(c, out, A, .23, .046, .078);
    pluck(c, out, E * 2, .30, .036, .153);
  }),
};

/** Andrea, 14 Dec: «mancano effetti aptici per un sacco di azioni». The pad's haptics follow the interface's
 *  sounds: every cue names itself here, sound on or off, and input.ts turns it into a tap on a DualSense. */
let cueHook: ((name: string) => void) | undefined;
export function setCueHook(hook: (name: string) => void) { cueHook = hook; }
for (const name of Object.keys(sound) as (keyof typeof sound)[]) {
  const play = sound[name];
  sound[name] = () => { cueHook?.(name); play(); };
}

/**
 * The voice of Aster's eye: small, soft and warm, a notch below the interface sounds.
 * Used by the opening pieces and the mascot; the same on/off and volume as every other cue.
 */

/** A hall: a stereo impulse of decaying noise, built once per audio context. */
const halls = new WeakMap<AudioContext, ConvolverNode>();
function hall(c: AudioContext, out: GainNode) {
  let conv = halls.get(c);
  if (!conv) {
    const seconds = 2.4;
    const buf = c.createBuffer(2, Math.ceil(c.sampleRate * seconds), c.sampleRate);
    for (let ch = 0; ch < 2; ch++) {
      const data = buf.getChannelData(ch);
      for (let i = 0; i < data.length; i++) data[i] = (Math.random() * 2 - 1) * Math.pow(1 - i / data.length, 3.2);
    }
    conv = c.createConvolver();
    conv.buffer = buf;
    halls.set(c, conv);
  }
  try { conv.disconnect(); } catch { /* first use */ }
  conv.connect(out);
  return conv;
}

/** A short burst of filtered noise: the mechanical part of a click. */
function knock(c: AudioContext, out: AudioNode, dur: number, freq: number, gain: number, delay = 0) {
  const t = c.currentTime + delay;
  const buf = c.createBuffer(1, Math.ceil(c.sampleRate * (dur + CUE_RELEASE)), c.sampleRate);
  const data = buf.getChannelData(0);
  for (let i = 0; i < data.length; i++) data[i] = (Math.random() * 2 - 1) * Math.pow(1 - i / data.length, 4);
  const src = c.createBufferSource();
  src.buffer = buf;
  const filter = c.createBiquadFilter();
  filter.type = "bandpass";
  filter.frequency.value = freq;
  filter.Q.value = .9;
  const g = c.createGain();
  g.gain.value = gain;
  src.connect(filter).connect(g).connect(out);
  src.start(t);
  src.onended = () => { src.disconnect(); filter.disconnect(); g.disconnect(); };
}

/** Aster's own voice (dialogue blips, the sounds of its scenes) plays five times louder than it was
 *  first drawn: one shared gain per output, so each cue keeps its own balance. */
const EYE_BOOST = 5;
const eyeBuses = new WeakMap<AudioNode, GainNode>();
function eye(play: Cue): () => void {
  return cue((c, out) => {
    let bus = eyeBuses.get(out);
    if (!bus) { bus = c.createGain(); bus.gain.value = EYE_BOOST; bus.connect(out); eyeBuses.set(out, bus); }
    play(c, bus);
  });
}

/** «Goccia»: the drop (520 → 900 Hz), then C5 and G5, soft, with a little room. Andrea, 17 Dec: only the
 *  sound of the wink changes, not its timing, so it keeps the old two notes' clock: the first at 0 for
 *  0.14 s, the second at 0.1 s, over by 0.6 s. */
function winkDrop(c: AudioContext, out: GainNode, at: number) {
  const send = c.createGain();
  send.gain.value = .25;
  send.connect(hall(c, out));
  const both = c.createGain();
  both.connect(out);
  both.connect(send);
  tone(c, both, 520, .14, { gain: .03, to: 900, delay: at, attack: .004 });
  tone(c, both, 523.25, .5, { gain: .012, delay: at + .1, attack: .02 });
  tone(c, both, 783.99, .5, { gain: .009, delay: at + .1, attack: .02 });
  window.setTimeout(() => { both.disconnect(); send.disconnect(); }, (at + 3) * 1000);
}

export const eyeSound = {
  /** A theatre's follow spot coming on in the dark: the lamp's heavy clunk, ringing in the hall. */
  spotlight: eye((c, out) => {
    const send = c.createGain();
    send.gain.value = .55;
    send.connect(hall(c, out));
    const both = c.createGain();
    both.connect(out);
    both.connect(send);
    knock(c, both, .05, 1900, .07);
    knock(c, both, .09, 420, .09, .012);
    tone(c, both as GainNode, 92, .28, { type: "sine", gain: .1, to: 46, delay: .01 });
    tone(c, both as GainNode, 233, .14, { type: "triangle", gain: .012, delay: .015 });
    window.setTimeout(() => { both.disconnect(); send.disconnect(); }, 3200);
  }),
  /** A letter of a line of dialogue: a tiny voiced blip, a little different each time. */
  blip: eye((c, out) => tone(c, out, 560 + Math.random() * 120, .035, { type: "square", gain: .006 })),
  /** The lids part: a single soft note rising a fifth. */
  open: eye((c, out) => tone(c, out, 523, .26, { type: "sine", gain: .028, to: 784 })),
  /** A glance to one side: a breath of air, barely audible. */
  glance: eye((c, out) => whoosh(c, out, .12, 2200, 3600, .008)),
  blink: eye((c, out) => tone(c, out, 1800, .018, { type: "sine", gain: .012, to: 1500 })),
  surprised: eye((c, out) => tone(c, out, 880, .08, { type: "sine", gain: .026, to: 1320 })),
  /** The pupil lands in the «a»: one drop of a note. */
  pop: eye((c, out) => tone(c, out, 660, .07, { type: "sine", gain: .04, to: 990 })),
  /** A colour clicks into the «a» like a block settling: one short, soft metallic «deng». */
  lock: eye((c, out) => {
    tone(c, out, 1175, .16, { type: "triangle", gain: .03 });
    tone(c, out, 2350, .07, { type: "sine", gain: .008 });
  }),
  /** A line of light drawing the letter: a thin, quiet sweep. */
  draw: eye((c, out) => tone(c, out, 1320, .8, { type: "sine", gain: .008, to: 1760 })),
  letters: eye((c, out) => whoosh(c, out, .26, 1400, 2800, .01)),
  /** The wink: «Goccia», chosen by Andrea on 17 Dec (the two notes before were the coin of a famous
   *  platformer). A round drop bouncing up, then an open fifth left in the air. */
  happy: eye((c, out) => winkDrop(c, out, 0)),
};

/**
 * Music heard from outside someone's headphones: whatever goes into `input` comes out the way it
 * leaks from earcups next to you, only the thin top of it and quiet. An analyser on that sound
 * reports its hits (`onBeat`), so an animation can move with what is actually heard.
 */
export type HeadphoneChain = { context: AudioContext; input: GainNode; dispose: () => void };
export function headphoneChain(level: number, onBeat?: (strength: number) => void): HeadphoneChain | null {
  if (!soundIsOn() || document.hidden) return null;
  warmUpSound();
  const c = ctx;
  const out = master;
  if (!c || !out) return null;
  if (c.state !== "running") resumeSound();
  keepSoundAwake();
  const input = c.createGain();
  const bus = c.createGain();
  bus.gain.value = 0;
  bus.gain.linearRampToValueAtTime(level, c.currentTime + .6);
  const lowCut = c.createBiquadFilter();
  lowCut.type = "highpass"; lowCut.frequency.value = 1700; lowCut.Q.value = .8;
  const lowCut2 = c.createBiquadFilter();
  lowCut2.type = "highpass"; lowCut2.frequency.value = 1400; lowCut2.Q.value = .7;
  const topCut = c.createBiquadFilter();
  topCut.type = "lowpass"; topCut.frequency.value = 6500; topCut.Q.value = .5;
  const cup = c.createBiquadFilter();
  cup.type = "peaking"; cup.frequency.value = 3000; cup.Q.value = 1.6; cup.gain.value = 7;
  input.connect(lowCut).connect(lowCut2).connect(cup).connect(topCut).connect(bus).connect(out);
  // Hits: short-term energy of the leak against its recent average.
  const analyser = c.createAnalyser();
  analyser.fftSize = 512;
  topCut.connect(analyser);
  const samples = new Float32Array(analyser.fftSize);
  let average = 0;
  let last = 0;
  let frame = 0;
  const listen = () => {
    analyser.getFloatTimeDomainData(samples);
    let sum = 0;
    for (const v of samples) sum += v * v;
    const energy = Math.sqrt(sum / samples.length);
    const now = performance.now();
    if (energy > .002 && energy > average * 1.45 && now - last > 190) { last = now; onBeat?.(Math.min(1, energy / (average * 3 || 1))); }
    average = average * .93 + energy * .07;
    frame = requestAnimationFrame(listen);
  };
  if (onBeat) frame = requestAnimationFrame(listen);
  holders++;
  let held = true;
  return {
    context: c,
    input,
    dispose: () => {
      if (held) { held = false; holders--; }
      cancelAnimationFrame(frame);
      const t = c.currentTime;
      bus.gain.cancelScheduledValues(t);
      bus.gain.setValueAtTime(bus.gain.value, t);
      bus.gain.linearRampToValueAtTime(0, t + .4);
      window.setTimeout(() => { for (const node of [input, lowCut, lowCut2, cup, topCut, analyser, bus]) node.disconnect(); }, 700);
    },
  };
}

/** A little rock loop (hi-hat, snare, kick, a distorted power-chord riff) played into `input`;
 *  the stand-in when the real song isn't at hand. Returns a stop function. */
export function rockLoop(c: AudioContext, input: AudioNode): () => void {
  const drive = c.createWaveShaper();
  drive.curve = Float32Array.from({ length: 1025 }, (_, i) => { const x = i / 512 - 1; return Math.tanh(x * 6); });
  drive.connect(input);
  const noise = c.createBuffer(1, c.sampleRate * .3, c.sampleRate);
  const data = noise.getChannelData(0);
  for (let i = 0; i < data.length; i++) data[i] = Math.random() * 2 - 1;
  const hit = (t: number, dur: number, gain: number, freq: number) => {
    const src = c.createBufferSource(); src.buffer = noise;
    const f = c.createBiquadFilter(); f.type = "highpass"; f.frequency.value = freq;
    const g = c.createGain();
    g.gain.setValueAtTime(gain, t); g.gain.exponentialRampToValueAtTime(.0001, t + dur);
    src.connect(f).connect(g).connect(input);
    src.start(t); src.stop(t + dur + .02);
    src.onended = () => { src.disconnect(); f.disconnect(); g.disconnect(); };
  };
  const kick = (t: number) => {
    const o = c.createOscillator(); const g = c.createGain();
    o.frequency.setValueAtTime(140, t); o.frequency.exponentialRampToValueAtTime(50, t + .12);
    g.gain.setValueAtTime(.9, t); g.gain.exponentialRampToValueAtTime(.0001, t + .14);
    o.connect(g).connect(input); o.start(t); o.stop(t + .16);
    o.onended = () => { o.disconnect(); g.disconnect(); };
  };
  const chord = (t: number, root: number, dur: number) => {
    for (const ratio of [1, 1.5, 2]) {
      const o = c.createOscillator(); o.type = "sawtooth"; o.frequency.value = root * ratio;
      o.detune.value = (Math.random() - .5) * 14;
      const g = c.createGain();
      g.gain.setValueAtTime(.16, t); g.gain.setValueAtTime(.16, t + dur * .8); g.gain.linearRampToValueAtTime(.0001, t + dur);
      o.connect(g).connect(drive); o.start(t); o.stop(t + dur + .02);
      o.onended = () => { o.disconnect(); g.disconnect(); };
    }
  };
  // 132 bpm, eighth notes; a two-bar riff E5 E5 G5 A5 | E5 E5 D5 B4.
  const eighth = 60 / 132 / 2;
  const RIFF = [82.4, 82.4, 0, 98, 0, 110, 110, 0, 82.4, 82.4, 0, 73.4, 0, 61.7, 61.7, 0];
  let step = 0;
  let next = c.currentTime + .08;
  const schedule = () => {
    while (next < c.currentTime + .25) {
      const s = step % 16;
      hit(next, .04, .35, 7000);
      if (s % 8 === 4) hit(next, .16, .9, 1800);
      if (s % 8 === 0 || s % 8 === 5) kick(next);
      if (RIFF[s]) chord(next, RIFF[s], eighth * .95);
      step++;
      next += eighth;
    }
  };
  schedule();
  const timer = window.setInterval(schedule, 60);
  return () => { window.clearInterval(timer); window.setTimeout(() => drive.disconnect(), 800); };
}

/**
 * The Home composing itself after setup: soft mallet notes, one per piece, on a major pentatonic
 * (no note can clash with another), panned where the piece is on screen, in a little room.
 * Times are in seconds from now, on the audio clock, so the notes keep time with the animation.
 */
const PENTATONIC = [0, 2, 4, 7, 9];
/** A note of C major pentatonic: 0 is C4, 5 is C5, negative goes below. */
export function pentatonic(step: number) {
  const octave = Math.floor(step / 5);
  const degree = ((step % 5) + 5) % 5;
  return 261.63 * 2 ** (octave + PENTATONIC[degree] / 12);
}

/** One note of the composition: a soft, rounded tone (a sine with a slow-ish strike, a whisper of
 *  its octave and a slightly detuned twin for width), long and quiet, like a premium device's
 *  chime rather than a percussion bar: no bright inharmonic overtone, no hard attack. */
function mallet(c: AudioContext, out: AudioNode, freq: number, at: number, level: number, pan: number) {
  const t = c.currentTime + Math.max(0, at);
  const panner = c.createStereoPanner();
  panner.pan.value = Math.max(-1, Math.min(1, pan * .7));
  const tone = c.createBiquadFilter();
  tone.type = "lowpass";
  tone.frequency.value = 2600;
  tone.Q.value = .3;
  tone.connect(panner);
  panner.connect(out);
  const nodes: AudioNode[] = [panner, tone];
  const partial = (ratio: number, gain: number, attack: number, decay: number, detune = 0) => {
    const osc = c.createOscillator();
    const g = c.createGain();
    osc.type = "sine";
    osc.frequency.value = freq * ratio;
    osc.detune.value = detune;
    g.gain.setValueAtTime(0, t);
    g.gain.linearRampToValueAtTime(gain * level, t + attack);
    g.gain.exponentialRampToValueAtTime(.0001, t + decay);
    g.gain.linearRampToValueAtTime(0, t + decay + CUE_RELEASE);
    osc.connect(g).connect(tone);
    osc.start(t);
    osc.stop(t + decay + CUE_RELEASE);
    nodes.push(osc, g);
  };
  partial(1, .034, .028, 2.4);
  partial(1, .016, .045, 2.1, 5);
  partial(2, .005, .03, .9);
  partial(.5, .008, .09, 1.6);
  window.setTimeout(() => nodes.forEach((node) => node.disconnect()), (Math.max(0, at) + 2.8) * 1000);
}

/** A bus for one composition, with a touch of room. */
function introBus(c: AudioContext, out: GainNode) {
  let bus = eyeBuses.get(out);
  if (!bus) { bus = c.createGain(); bus.gain.value = EYE_BOOST; bus.connect(out); eyeBuses.set(out, bus); }
  const dry = c.createGain();
  dry.gain.value = .18;
  const send = c.createGain();
  send.gain.value = .085;
  dry.connect(bus);
  dry.connect(send).connect(hall(c, bus));
  window.setTimeout(() => { dry.disconnect(); send.disconnect(); }, 11000);
  return dry;
}

/* «Vetro» (Andrea, 17 Dec: the pentatonic runs sounded like a toy; from the previews in
   Anteprime\suoni-ingresso he chose these). Blown-glass bells, barely there, all inside one chord
   (D major 9): a sine carrier with a modulator at 3.5× whose depth falls over 1.2 s (the strike, then
   a pure ring), each bell fading out on its own in 2.6 s; the covers settle downwards like light. */
const midi = (note: number) => 440 * 2 ** ((note - 69) / 12);
function glassBell(c: AudioContext, out: AudioNode, freq: number, at: number, level: number, pan = 0) {
  const t = c.currentTime + Math.max(0, at);
  const panner = c.createStereoPanner();
  panner.pan.value = Math.max(-1, Math.min(1, pan));
  panner.connect(out);
  const lowpass = c.createBiquadFilter();
  lowpass.type = "lowpass";
  lowpass.frequency.value = 5200;
  lowpass.connect(panner);
  const envelope = c.createGain();
  envelope.gain.setValueAtTime(0, t);
  envelope.gain.linearRampToValueAtTime(level, t + .004);
  envelope.gain.exponentialRampToValueAtTime(.0001, t + 2.6);
  envelope.gain.linearRampToValueAtTime(0, t + 2.6 + CUE_RELEASE);
  envelope.connect(lowpass);
  const carrier = c.createOscillator();
  carrier.frequency.value = freq;
  const modulator = c.createOscillator();
  modulator.frequency.value = freq * 3.5;
  const depth = c.createGain();
  depth.gain.setValueAtTime(freq * 1.2, t);
  depth.gain.exponentialRampToValueAtTime(freq * .02, t + 1.2);
  modulator.connect(depth).connect(carrier.frequency);
  carrier.connect(envelope);
  const end = t + 2.6 + CUE_RELEASE + .02;
  for (const osc of [carrier, modulator]) { osc.start(t); osc.stop(end); }
  carrier.onended = () => [carrier, modulator, depth, envelope, lowpass, panner].forEach((node) => node.disconnect());
}

/** A low, round sine under the bells (the logo's impact, the last chord). */
function glassFloor(c: AudioContext, out: AudioNode, freq: number, at: number, attack: number, length: number, level: number) {
  const t = c.currentTime + Math.max(0, at);
  const osc = c.createOscillator();
  osc.frequency.value = freq;
  const g = c.createGain();
  g.gain.setValueAtTime(0, t);
  g.gain.linearRampToValueAtTime(level, t + attack);
  g.gain.exponentialRampToValueAtTime(.0001, t + length);
  g.gain.linearRampToValueAtTime(0, t + length + CUE_RELEASE);
  osc.connect(g).connect(out);
  osc.start(t);
  osc.stop(t + length + CUE_RELEASE + .02);
  osc.onended = () => { osc.disconnect(); g.disconnect(); };
}

/** The glass hall: 3.6 s, soft (dark noise), dry .5 and send .6 as in the preview. Each cue gets its own
 *  convolver over one shared impulse, so a new cue never cuts the tail of the one before. */
const glassHalls = new WeakMap<AudioContext, AudioBuffer>();
function glassBus(c: AudioContext, out: GainNode) {
  let impulse = glassHalls.get(c);
  if (!impulse) {
    impulse = c.createBuffer(2, Math.ceil(c.sampleRate * 3.6), c.sampleRate);
    for (let ch = 0; ch < 2; ch++) {
      const data = impulse.getChannelData(ch);
      let smooth = 0;
      for (let i = 0; i < data.length; i++) { smooth += (Math.random() * 2 - 1 - smooth) * .5; data[i] = smooth * Math.pow(1 - i / data.length, 2.4); }
    }
    glassHalls.set(c, impulse);
  }
  const room = c.createConvolver();
  room.buffer = impulse;
  const dry = c.createGain();
  dry.gain.value = .5;
  const send = c.createGain();
  send.gain.value = .6;
  dry.connect(out);
  dry.connect(send).connect(room).connect(out);
  window.setTimeout(() => { dry.disconnect(); send.disconnect(); room.disconnect(); }, 12000);
  return dry;
}
const GLASS_SECTIONS = [74, 78, 81, 85, 88];
const GLASS_COVERS = [81, 78, 76, 73, 69, 66];

export type IntroNote = { at: number; step: number; pan?: number; level?: number };
/** The pad's tap for each note of the presentation, at the moment the note sounds. */
function introTaps(times: number[], name: string) {
  if (document.hidden) return;
  for (const at of times) window.setTimeout(() => cueHook?.(name), at * 1000);
}

export const introSound = {
  /** The camera diving into the pupil: a breath of air rising with a soft glide under it. */
  zoom: () => {
    // Andrea, 14 Dec: the presentation after «A per iniziare» is felt on the pad too, sound on or off.
    cueHook?.("launch");
    cue((c, out) => {
      whoosh(c, out, 1.3, 220, 1500, .028);
      tone(c, out, 130.81, 1.35, { type: "sine", gain: .022, to: 196 });
    })();
  },
  /** Notes of the composition, scheduled together on the audio clock. */
  notes: (notes: IntroNote[]) => (introTaps(notes.map(({ at }) => at), "note"), cue((c, out) => {
    const bus = introBus(c, out);
    // An octave lower than first written: warmer, less of a toy.
    for (const note of notes) mallet(c, bus, pentatonic(note.step) / 2, note.at, note.level ?? 1, note.pan ?? 0);
  })()),
  /** The logo's wink before the Home composes itself: the same «Goccia» as the startup wink. */
  wink: (at: number) => (introTaps([at], "note"), eye((c, out) => winkDrop(c, out, at))()),
  /** A section of the navigation forming: one glass bell, high in the chord. */
  section: (index: number, pan = 0) => (introTaps([0], "note"), cue((c, out) => {
    glassBell(c, glassBus(c, out), midi(GLASS_SECTIONS[index % GLASS_SECTIONS.length]), 0, .010 + (index % 2) * .002, pan);
  })()),
  /** The logo taking the navigation in: a bell on D with a low D under it. */
  impact: (pan = 0) => (introTaps([0], "note"), cue((c, out) => {
    const bus = glassBus(c, out);
    glassBell(c, bus, midi(62), 0, .02, pan);
    glassFloor(c, bus, midi(38), 0, .02, 1.4, .045);
  })()),
  /** The covers of the Home: one bell each, settling downwards, scheduled together. */
  covers: (covers: { at: number; pan?: number }[]) => (introTaps(covers.map(({ at }) => at), "note"), cue((c, out) => {
    const bus = glassBus(c, out);
    covers.forEach(({ at, pan = 0 }, i) => glassBell(c, bus, midi(GLASS_COVERS[i % GLASS_COVERS.length]), at, .013, pan));
  })()),
  /** The last chord: five bells rolled up D major 7 over a low D and A. */
  chord: (at: number) => (introTaps([at], "success"), cue((c, out) => {
    const bus = glassBus(c, out);
    [62, 66, 69, 73, 76].forEach((note, i) => glassBell(c, bus, midi(note), at + i * .09, .014, (i - 2) * .25));
    for (const note of [38, 45]) glassFloor(c, bus, midi(note), at, .5, 4, .02);
  })()),
};
