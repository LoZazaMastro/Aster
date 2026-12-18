// Onda: a single motion from the press to the logo's arrival. No game audio is loaded here.
import { cue } from "./sound";

type Gesture = { flightMs: number; logo: boolean; splash: boolean };
const D = 293.665, E = 329.628, Fs = 369.994, A = 440;
const buffers = new WeakMap<AudioContext, { air: AudioBuffer; room: AudioBuffer }>();
const silent = () => {};
let stopGesture = silent, stopLanding = silent;

// The short impulse and filtered air are shared only within Aster's current audio context.
function material(c: AudioContext) {
  const cached = buffers.get(c);
  if (cached) return cached;
  let seed = 1931;
  const noise = () => ((seed = Math.imul(1664525, seed) + 1013904223 | 0) / 2147483648);
  const rate = c.sampleRate;
  const air = c.createBuffer(1, Math.ceil(rate * .49), rate);
  const samples = air.getChannelData(0);
  for (let i = 0; i < samples.length; i++) samples[i] = noise();
  const room = c.createBuffer(2, Math.ceil(rate * .245), rate);
  for (let ch = 0; ch < 2; ch++) {
    const data = room.getChannelData(ch);
    const start = Math.round(rate * (.011 + .003 * ch));
    const level = .035 * Math.sqrt(48000 / rate);
    for (let i = start; i < data.length; i++) {
      const t = (i - start) / rate;
      data[i] = noise() * level * Math.min(1, t * 170) * Math.exp(-t * 29);
    }
    data[start] += .32;
    data[Math.round(rate * (.029 - ch * .005))] -= .16;
  }
  const result = { air, room };
  buffers.set(c, result);
  return result;
}

function schedule(options: Gesture, landingOnly = false) {
  let cancelled = false;
  let fade = silent;
  const requested = performance.now();
  // Use the ordinary Aster cue revision, volume, mute and limiter, including on a mouse press.
  cue((context, output) => {
    // An audio device may wake up well after the game is on screen. Never replay a stale launch.
    if (cancelled || performance.now() - requested > 80) return;
    fade = synth(context, output, options, landingOnly);
  })();
  return () => {
    if (cancelled) return;
    cancelled = true;
    fade();
    fade = silent;
  };
}

export function playLaunchGesture(options: Gesture): () => void {
  stopGesture();
  stopLanding();
  stopLanding = silent;
  return stopGesture = schedule(options);
}

/** For an expected game sound that failed at contact. Leave the flight's tail intact. */
export function playLaunchLanding(): () => void {
  stopLanding();
  return stopLanding = schedule({ flightMs: 0, logo: true, splash: true }, true);
}

function synth(c: AudioContext, output: GainNode, { flightMs, logo, splash }: Gesture, landingOnly: boolean) {
  const land = landingOnly ? 0 : Number.isFinite(flightMs) ? Math.min(5, Math.max(.16, flightMs / 1000)) : 1.02 / 1.3;
  const start = c.currentTime + .004;
  const bus = c.createGain(), master = c.createGain();
  // The UI's output already applies a 7.2x trim at full volume.
  master.gain.value = .73 / 7.2;
  bus.connect(master).connect(output);
  if (logo) {
    const room = c.createConvolver(), wet = c.createGain();
    room.normalize = false;
    room.buffer = material(c).room;
    wet.gain.value = .20;
    bus.connect(room).connect(wet).connect(master);
  }

  const sources = new Set<AudioScheduledSourceNode>();
  function play(src: AudioScheduledSourceNode, at: number, length: number, pan: number, endPan: number,
    shape: [number, number][], filter?: AudioNode) {
    const gain = c.createGain(), stereo = c.createStereoPanner();
    const t = start + at;
    gain.gain.setValueAtTime(0, t);
    for (const [phase, value] of shape) gain.gain.linearRampToValueAtTime(value, t + phase * length);
    gain.gain.linearRampToValueAtTime(0, t + length);
    stereo.pan.setValueAtTime(pan, t);
    stereo.pan.linearRampToValueAtTime(endPan, t + length);
    (filter ? src.connect(filter) : src).connect(gain).connect(stereo).connect(bus);
    sources.add(src);
    src.onended = () => {
      sources.delete(src);
      src.disconnect();
      if (!sources.size) window.setTimeout(() => { bus.disconnect(); master.disconnect(); }, 280);
    };
    src.start(t);
    src.stop(t + length + .002);
  }

  function stop() {
    const now = c.currentTime;
    master.gain.setValueAtTime(master.gain.value, now);
    master.gain.linearRampToValueAtTime(0, now + .025);
    for (const source of sources) source.stop(now + .03);
  }

  // A soft mallet. Each partial relaxes into pitch at its own speed.
  function note(at: number, hz: number, amp: number, rise: number, length: number, pan: number, bend = 1) {
    const src = c.createOscillator(), t = start + at;
    const k = rise / length;
    src.frequency.setValueAtTime(hz * bend, t);
    src.frequency.exponentialRampToValueAtTime(hz, t + Math.min(rise * 2.4, length * .5));
    play(src, at, length, pan, pan * .72, [
      [k * .35, amp * .24], [k, amp], [k + .07, amp * .84],
      [.35, amp * .34], [.59, amp * .099], [.82, amp * .014]
    ]);
  }


  // Only pitched notes on landing. The two filtered noise voices belong to flight alone.
  function landing() {
    note(land, D / 2, .138, .019, .56, 0, 1.21);
    note(land + .016, D, .066, .029, .71, -.08, .973);
    note(land + .034, A, .041, .037, .76, .13, 1.009);
    for (const [offset, hz, side, level] of [[.042, D * 2, -.22, .042], [.107, A * 2, .34, .028], [.203, D * 4, -.46, .013]]) {
      const bead = c.createOscillator(), at = land + offset;
      bead.frequency.setValueAtTime(hz * .62, start + at);
      bead.frequency.exponentialRampToValueAtTime(hz, start + at + .042);
      play(bead, at, .37, side, side * 1.56, [[.031, level], [.13, level * .62], [.43, level * .12], [.8, level * .01]]);
    }
  }
  if (landingOnly) {
    landing();
    return stop;
  }

  // The short launch has no flight or landing. Its last partial ends before 350 ms.
  if (!logo) {
    note(0, D, .140, .015, .30, -.10, .985);
    note(.013, A, .104, .019, .32, .12);
    note(.028, E * 2, .060, .020, .23, .18, .973);
    note(.009, A * 2, .019, .013, .12, -.18);
    return stop;
  }

  // D–A–E, the three pitches of Aster's launch, opening out from D3.
  const a = 1, d = 1, w = .62;
  note(0, D / 2, .179, .018 * a, .435 * d, 0, 1.065);
  note(.004, D, .109, .020 * a, .395 * d, -.16, .982);
  note(.024 * a, A, .115, .026 * a, .55 * d, -.52, .988);
  note(.072 * a, E * 2, .073, .029 * a, .46 * d, .43, .972);
  note(.012 * a, D * 4, .024, .012 * a, .145 * d, .28, 1.025);

  // The lift is continuous. Two strands meet on A just before the logo settles.
  const strand = (offset: number, from: number, to: number, amp: number, side: number) => {
    const src = c.createOscillator(), t = start + offset * land;
    src.frequency.setValueAtTime(from, t);
    src.frequency.exponentialRampToValueAtTime(from * 1.012, t + .18 * land);
    src.frequency.exponentialRampToValueAtTime(to, start + .88 * land);
    play(src, offset * land, (.99 - offset) * land, side, -side * .68,
      [[.21, amp * .81], [.54, amp * .87], [.80, amp], [.92, amp * .53]]);
  };
  strand(.07, D / 2, A / 2, .069, -.28);
  strand(.13, D, A, .043, w * .84);


  // Filter the air before its amplitude envelope. The stereo motion contracts at contact.
  function air(offset: number, from: number, to: number, amp: number, side: number, sample: number) {
    const src = c.createBufferSource(), tone = c.createBiquadFilter();
    src.buffer = material(c).air;
    src.loop = true;
    src.playbackRate.value = sample;
    tone.type = "bandpass";
    tone.Q.value = 1.16;
    tone.frequency.setValueAtTime(from, start + offset * land);
    tone.frequency.exponentialRampToValueAtTime(to, start + land * .91);
    tone.frequency.exponentialRampToValueAtTime(to * .53, start + land + .06);
    const length = (1 - offset) * land + .065;
    const p = amp * Math.sqrt(c.sampleRate / 48000);
    play(src, offset * land, length, side, -side * .63, [
      [.19, p * .15], [.58, p * .63], [.78, p], [.89, p * .68], [.96, p * .17]
    ], tone);
  }
  air(.05, 310, 1560, .134, -w, 1);
  air(.31, 1030, 3980, .062, w, .781);

  // The drop is the end of this gesture. Its energy crests just before the
  // game's own sound starts, with no second attack over that first beat.
  note(land - .087 * a, D / 4, .061, .041 * a, .211 * d, 0, 1.13);
  note(land - .074 * a, D / 2, .180, .038 * a, .225 * d, 0, 1.225);
  note(land - .050 * a, D, .112, .027 * a, .195 * d, -.07, .895);
  note(land - .038 * a, A, .064, .023 * a, .177 * d, .19, .928);
  note(land - .042 * a, Fs, .040, .028 * a, .181 * d, -.33, .985);
  note(land - .023 * a, E * 2, .033, .017 * a, .148 * d, w * .61, .951);
  note(land - .017 * a, D * 2, .027, .014 * a, .154 * d, -w * .51, 1.017);
  if (splash) landing();
  return stop;
}
