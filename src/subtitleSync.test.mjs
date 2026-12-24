import assert from "node:assert/strict";
import { test } from "node:test";
import { dialogueSample, subtitleOffset, subtitleTiming } from "./subtitleSync.ts";

const embedded = Array.from({ length: 42 }, (_, i) => {
  const start = 10 + i * 3 + Math.sin(i * 5);
  return { start, end: start + 1.5 + .55 * Math.cos(i * 3), text: "Dialogue number " + i };
});

function external(delay, cues = embedded) {
  return cues.map(({ start, end, text }, i) => ({
    start: start - delay + .02 * Math.sin(i), end: end - delay, text: "<i>" + text + "!</i>",
  }));
}

test("external text ahead or behind the dialogue, including jitter and slightly changed endings", () => {
  for (const delay of [1.8, -2.2, 0, 7.3]) {
    const lines = external(delay).map((line) => ({ ...line, end: line.end + .36 }));
    assert.equal(subtitleOffset(lines, embedded, 160), delay);
  }
  assert.equal(subtitleOffset(external(.12), embedded, 155), 0);
});

test("translated lines must agree on both cue starts and durations", () => {
  const lines = external(1.7).map((line, i) => ({ ...line, text: "Traduzione " + i }));
  assert.equal(subtitleOffset(lines, embedded, 160), 1.7);
  assert.equal(subtitleOffset(lines.map((line) => ({ ...line, end: line.end + .9 })), embedded, 160), undefined);
});

test("no adjustment with too few cues, invalid data, a different cut, drifting delay or rhythmic ambiguity", () => {
  const periodic = embedded.map((line, i) => ({ start: i * 3, end: i * 3 + 2, text: "yeah" }));
  assert.equal(subtitleOffset(external(1, periodic), periodic, 155), undefined);
  assert.equal(subtitleOffset(external(1), embedded.slice(0, 8), 75), undefined);
  assert.equal(subtitleOffset(null, embedded, 155), undefined);
  assert.equal(subtitleOffset(external(13), embedded, 155), undefined);
  assert.equal(subtitleOffset([...external(1).slice(0, 18), ...external(-1).slice(18)], embedded, 155), undefined);
  // A drift that is no standard frame-rate ratio is still refused.
  const drift = embedded.map(({ start, end, text }) => ({ start: start * .93, end: end * .93, text }));
  assert.equal(subtitleOffset(drift, embedded, 155), undefined);
  assert.equal(subtitleTiming(drift, embedded, 155), undefined);
});

test("a subtitle timed for a 25 fps release is matched with its speed", () => {
  for (const [ratio, speed] of [[23.976 / 25, 25 / 23.976], [25 / 23.976, 23.976 / 25], [23.976 / 24, 24 / 23.976]]) {
    for (const at of [0, 3000]) {
      const film = embedded.map((cue) => ({ ...cue, start: cue.start + at, end: cue.end + at }));
      for (const delay of [0, 1.5, -2.3]) {
        // The subtitle's own clock: (video time - delay) / speed, as mpv's pts_to_subtitle.
        const lines = film.map(({ start, end, text }, i) => ({ start: (start - delay) * ratio + .02 * Math.sin(i), end: (end - delay) * ratio, text }));
        const found = subtitleTiming(lines, film, at + 150);
        assert.ok(found, `ratio ${ratio.toFixed(4)} at ${at} s, delay ${delay}`);
        assert.equal(found.speed, speed);
        assert.ok(Math.abs(found.delay - delay) <= .1, `delay ${found.delay} for ${delay}`);
        // The delay-only answer stays for subtitles at the film's speed.
        assert.equal(subtitleOffset(lines, film, at + 150), undefined);
      }
    }
  }
});

test("the sample reports the speed it found", async () => {
  const values = {};
  const found = [];
  const sample = dialogueSample(async (key) => String(values[key]), (delay, speed) => found.push([delay, speed]));
  const lines = embedded.map(({ start, end, text }) => ({ start: (start - 1.2) * 23.976 / 25, end: (end - 1.2) * 23.976 / 25, text }));
  for (let i = 0; i < 30 && !found.length; i++) {
    for (const [secondary, cue] of [[true, embedded[i]], [false, lines[i]]]) {
      for (const [k, v] of Object.entries(cue)) values[(secondary ? "secondary-sub-" : "sub-") + k] = v;
      await sample.capture(secondary, cue.start);
    }
  }
  assert.equal(found.length, 1);
  assert.ok(Math.abs(found[0][0] - 1.2) <= .1);
  assert.equal(found[0][1], 25 / 23.976);
});

test("small timestamp variations do not change playback rate after a few lines", async () => {
  const values = {};
  const found = [];
  const sample = dialogueSample(async key => values[key], (delay, speed) => found.push([delay, speed]));
  const events = [];
  for (let i = 0; i < 60; ++i) {
    const time = 180 + i * 3;
    const start = time - 1.6 + (i < 10 ? .003 * i : .04 * Math.sin(i));
    const text = "Phrase number " + i;
    events.push({ start: time, end: time + 1.5, text, secondary: true },
      { start, end: start + 1.5, text, secondary: false });
  }
  for (const cue of events.sort((a, b) => a.start - b.start)) {
    for (const k of ["start", "end", "text"]) values[(cue.secondary ? "secondary-sub-" : "sub-") + k] = String(cue[k]);
    await sample.capture(cue.secondary, cue.start);
  }
  assert.deepEqual(found, [[1.6, 1]]);
});

test("observed dialogue is matched once, then no further cue text is read", async () => {
  const values = {};
  const offsets = [];
  let reads = 0;
  const sample = dialogueSample(async (key) => { reads++; return String(values[key]); }, (value) => offsets.push(value));
  async function emit(secondary, cue) {
    for (const [k, v] of Object.entries(cue)) values[(secondary ? "secondary-sub-" : "sub-") + k] = v;
    await sample.capture(secondary, cue.start);
  }
  const lines = external(-1.7);
  for (let i = 0; i < 20; i++) {
    await emit(true, embedded[i]);
    await emit(false, lines[i]);
  }
  assert.deepEqual(offsets, [-1.7]);
  const finalReads = reads;
  await emit(true, embedded[20]);
  assert.equal(reads, finalReads);
});

test("seek drops previous evidence and manual adjustment discards in-flight samples", async () => {
  const values = {};
  const offsets = [];
  const sample = dialogueSample(async (key) => String(values[key]), (value) => offsets.push(value));
  for (let i = 0; i < 15; i++) {
    if (i === 8) sample.seek();
    for (const secondary of [false, true]) {
      const cue = secondary ? embedded[i] : external(-1.7)[i];
      for (const [k, v] of Object.entries(cue)) values[(secondary ? "secondary-sub-" : "sub-") + k] = v;
      await sample.capture(secondary, cue.start);
    }
  }
  assert.deepEqual(offsets, []);
  sample.cancel();
  for (let i = 15; i < 39; i++) await sample.capture(true, embedded[i].start);
  assert.deepEqual(offsets, []);
});
