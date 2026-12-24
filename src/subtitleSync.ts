// Compare the external captions against dialogue already timed to this media file.
// A positive delay means the external text appeared too early. Never infer speech
// from volume peaks (music and effects are often louder than the dialogue).
type Cue = { start: number; end: number; text: string };
type Match = { at: number; delay: number };

function cues(value: unknown, from: number, to: number): Cue[] {
  if (!Array.isArray(value) || value.length > 12000) return [];
  const result: Cue[] = [];
  for (const line of value) {
    if (!line || !Number.isFinite(line.start) || line.start < from || line.start > to ||
        !Number.isFinite(line.end) || line.end <= line.start || line.end - line.start > 15 ||
        typeof line.text !== "string" || line.text.length > 1024) continue;
    const text = line.text.replace(/\{[^}]*\}|<[^>]*>/g, "").toLowerCase().replace(/[^\p{L}\p{N}]+/gu, "");
    if (text) result.push({ start: line.start, end: line.end, text });
    if (result.length > 300) return [];
  }
  return result.sort((a, b) => a.start - b.start);
}

// Require several independent, unambiguous matches across time. Reject competing
// offsets and a drifting delay (e.g. a different frame rate or cut).
type Fit = { delay: number; spread: number; span: number };

function consensus(matches: Match[], minimum: number, span: number): Fit | undefined {
  if (matches.length < minimum) return;
  const votes = new Map<number, number>();
  for (const match of matches) {
    const bin = Math.round(match.delay * 10);
    for (let i = bin - 1; i <= bin + 1; i++) votes.set(i, (votes.get(i) ?? 0) + 1);
  }
  const [best, count] = [...votes].sort((a, b) => b[1] - a[1])[0];
  if (count < minimum || [...votes].some(([bin, n]) => Math.abs(bin - best) > 4 && n >= count * .6)) return;
  const unique = matches.filter((m) => Math.abs(m.delay * 10 - best) <= 1.51)
    .filter((m, i, all) => i === 0 || m.at - all[i - 1].at >= .5);
  if (unique.length < minimum || unique[unique.length - 1].at - unique[0].at < span) return;
  const median = (part: Match[]) => part.map((m) => m.delay).sort((a, b) => a - b)[Math.floor(part.length / 2)];
  const half = Math.floor(unique.length / 2);
  if (Math.abs(median(unique.slice(0, half)) - median(unique.slice(half))) > .12) return;
  const delay = median(unique);
  // How far the matches stray from the delay: a speed close to the right one fits too, but less tightly.
  const spread = unique.reduce((sum, m) => sum + Math.abs(m.delay - delay), 0) / unique.length;
  return { delay: Math.abs(delay) < .3 ? 0 : Math.round(delay * 10) / 10, spread,
    span: unique[unique.length - 1].at - unique[0].at };
}

/**
 * As in Stremio Origin (src/core/subsync.c: "new time = old * f + d"), a subtitle timed for
 * another release of the film often runs at another frame rate, 25 against 23.976 fps above all. Its delay
 * then grows along the film and a single delay never fits. The speed is never guessed freely: only the
 * standard ratios Origin tries, and only one of them may fit. mpv applies the same model,
 * video time = subtitle time × sub-speed + sub-delay (sub/dec_sub.c, pts_from_subtitle).
 */
const SPEEDS = [1, 25 / 23.976, 23.976 / 25, 24 / 23.976, 23.976 / 24, 25 / 24, 24 / 25];
export type SubtitleTiming = { delay: number; speed: number };

function offsetAt(reference: Cue[], primary: unknown, speed: number): Fit | undefined {
  const external = cues(primary, (reference[0].start - 12) / speed, (reference[reference.length - 1].start + 12) / speed)
    .map((cue) => ({ ...cue, start: cue.start * speed, end: cue.end * speed }));
  if (external.length < 10) return;
  const words: Match[] = [];
  const timing: Match[] = [];
  for (const ref of reference) {
    for (const sub of external) {
      const delay = ref.start - sub.start;
      if (Math.abs(delay) > 12) continue;
      if (ref.text.length >= 6 && ref.text === sub.text) words.push({ at: ref.start, delay });
      if (Math.abs(ref.end - sub.end - delay) <= .16) timing.push({ at: ref.start, delay });
    }
  }
  // Translations often share no words. In that case most cue starts AND
  // durations must agree, over a longer interval.
  const textDelay = consensus(words, Math.max(10, Math.ceil(words.length * .7)), 25);
  // Only count dialogue that could have been observed on both clocks.
  // After resuming a film the two samples can start several minutes apart.
  const overlap = reference.filter((cue) => cue.start >= external[0].start - 12 &&
    cue.start <= external[external.length - 1].start + 12);
  const timeDelay = consensus(timing, Math.max(18, Math.ceil(overlap.length * .7)), 50);
  if (textDelay !== undefined && timeDelay !== undefined && Math.abs(textDelay.delay - timeDelay.delay) > .2) return;
  return textDelay ?? timeDelay;
}

export function subtitleTiming(primary: unknown, embedded: unknown, now: number): SubtitleTiming | undefined {
  if (!Number.isFinite(now)) return;
  const reference = cues(embedded, now - 240, now + 30);
  if (reference.length < 10) return;
  const fits = SPEEDS.flatMap((speed) => {
    const fit = offsetAt(reference, primary, speed);
    return fit === undefined ? [] : [{ ...fit, speed }];
  });
  if (!fits.length) return;
  // A 0.1% speed difference is only 25 ms over the shortest sample. Until it
  // exceeds the timing noise, more dialogue is safer than a false correction.
  fits.sort((a, b) => a.spread - b.spread || Math.abs(a.speed - 1) - Math.abs(b.speed - 1));
  const best = fits[0];
  if (fits.some((fit) => Math.abs(fit.speed - best.speed) > .01)) return;
  for (const other of fits.slice(1)) {
    const drift = best.span * Math.abs(other.speed / best.speed - 1);
    if (best.span < 50 || drift < 4 * best.spread || best.spread >= .8 * other.spread) return;
  }
  return { delay: best.delay, speed: best.speed };
}

/** The delay alone, for a subtitle that runs at the film's own speed. */
export function subtitleOffset(primary: unknown, embedded: unknown, now: number): number | undefined {
  const timing = subtitleTiming(primary, embedded, now);
  return timing?.speed === 1 ? timing.delay : undefined;
}

// libmpv-wrapper cannot read a whole node synchronously. Read just the current
// cue when its start changes, rechecking the timestamp after the async calls.
export function dialogueSample(read: (key: string) => Promise<string | null>, finish: (delay?: number, speed?: number) => void) {
  const primary: Cue[] = [];
  const secondary: Cue[] = [];
  let active = true;
  let generation = 0;
  let events = 0;
  const stop = (timing?: SubtitleTiming) => {
    if (!active) return;
    active = false;
    finish(timing?.delay, timing?.speed);
  };
  return {
    cancel() { active = false; },
    expire() { stop(); },
    seek() { generation++; primary.length = secondary.length = 0; },
    async capture(isSecondary: boolean, start: number) {
      if (!active || !Number.isFinite(start)) return;
      if (++events > 240) return stop();
      const epoch = generation;
      const prefix = isSecondary ? "secondary-sub-" : "sub-";
      const [text, end] = await Promise.all([read(prefix + "text"), read(prefix + "end")]);
      if (!active || !text || text.length > 1024 || !end || !(Number(end) > start)) return;
      const check = await read(prefix + "start");
      if (!active || generation !== epoch || !check || Math.abs(Number(check) - start) > .001) return;
      const list = isSecondary ? secondary : primary;
      if (list.some((cue) => cue.start === start)) return;
      list.push({ start, end: Number(end), text });
      if (primary.length < 10 || secondary.length < 10) return;
      const timing = subtitleTiming(primary, secondary, start);
      if (timing !== undefined) stop(timing);
    },
  };
}
