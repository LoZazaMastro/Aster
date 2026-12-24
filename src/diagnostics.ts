import { invoke } from "./asterApi";

type FrameSample = {
  unixMs: number;
  frames: number;
  medianMs: number;
  p95Ms: number;
  maxMs: number;
  over33Ms: number;
  firstCallbackMs: number;
  observedMs: number;
  interrupted: boolean;
  trigger: "move" | "show";
  longFrames?: number;
  longestFrameMs?: number;
  blockingMs?: number;
};
type FrameTrigger = FrameSample["trigger"];
type LongFrame = { end: number; duration: number; blocking: number };
const homeFrames: FrameSample[] = [];
let pendingFrame: { trigger: FrameTrigger; id: number; finish: (interrupted: boolean) => void } | null = null;
let uiErrors = 0;
let rejectedPromises = 0;
window.addEventListener("error", event => {
  // Match main.tsx's exclusion for Chromium's deferred observer delivery.
  if (!event.message?.includes("ResizeObserver loop")) uiErrors++;
});
window.addEventListener("unhandledrejection", () => { rejectedPromises++; });

export function stopHomeMotionSample() {
  if (!pendingFrame) return;
  cancelAnimationFrame(pendingFrame.id);
  pendingFrame.finish(true);
}
document.addEventListener("visibilitychange", () => {
  if (document.hidden) stopHomeMotionSample();
});

// Count complete long frames only. Buffered events could belong to the
// previous screen. Extract numbers immediately, never script names or URLs.
function observeLongFrames(start: number) {
  let observer: PerformanceObserver | undefined;
  const frames: LongFrame[] = [];
  let valid = true;
  function collect(entries: PerformanceEntry[]) {
    for (const entry of entries) {
      const { startTime, duration } = entry;
      if (startTime < start || duration < 50) continue;
      const blocking = (entry as PerformanceEntry & { blockingDuration?: number }).blockingDuration;
      if (frames.length >= 32 || !Number.isFinite(startTime + duration) || typeof blocking !== "number"
        || !Number.isFinite(blocking) || blocking < 0 || blocking > duration) {
        valid = false;
        return;
      }
      frames.push({ end: startTime + duration, duration, blocking });
    }
  }
  try {
    if (typeof PerformanceObserver === "undefined"
      || !PerformanceObserver.supportedEntryTypes?.includes("long-animation-frame")) return;
    observer = new PerformanceObserver(list => collect(list.getEntries()));
    observer.observe({ type: "long-animation-frame" });
  } catch {
    observer?.disconnect();
    return;
  }
  const active = observer;
  return (end: number) => {
    try { collect(active.takeRecords()); }
    catch { valid = false; }
    finally { active.disconnect(); }
    if (!valid) return;
    let count = 0, longest = 0, total = 0, previous = start;
    for (const frame of frames) {
      if (frame.end > end) continue;
      if (frame.end - frame.duration < previous - 0.001) return;
      previous = frame.end;
      count++;
      longest = Math.max(longest, frame.duration);
      total += frame.blocking;
    }
    return { longFrames: count, longestFrameMs: Math.round(longest), blockingMs: Math.round(total) };
  };
}

// A move always takes priority over the sample that began when Home opened.
export function sampleHomeMotion(trigger: FrameTrigger = "move") {
  if (document.hidden) return;
  if (pendingFrame) {
    if (trigger !== "move" || pendingFrame.trigger !== "show") return;
    stopHomeMotionSample();
  }
  const unixMs = Date.now();
  const start = performance.now();
  let last: number | null = null;
  let firstCallback = 0;
  const intervals: number[] = [];
  const finishLongFrames = observeLongFrames(start);
  const sample = { trigger, id: requestAnimationFrame(frame), finish };
  pendingFrame = sample;

  function frame(now: number) {
    if (pendingFrame !== sample) return;
    if (document.hidden) return finish(true);
    // The frame timestamp can precede this callback. Record how long the
    // move actually waited without folding short partial refreshes into the median.
    if (last === null) firstCallback = performance.now() - start;
    const elapsed = now - (last ?? start);
    if (elapsed > 0 && (last !== null || elapsed > 33)) intervals.push(elapsed);
    last = Math.max(start, now);
    if (Math.max(last - start, firstCallback) < 1000) {
      sample.id = requestAnimationFrame(frame);
      return;
    }
    finish(false);
  }

  function finish(interrupted: boolean) {
    pendingFrame = null;
    const observed = Math.max((last ?? start) - start, firstCallback);
    const longFrames = finishLongFrames?.(start + observed);
    if (document.hidden || last === null) return;
    // Keep a quarter-second of motion or a single long frame. Never count
    // the time between the last visible frame and the view's unmount.
    if (interrupted && (observed < 250 || intervals.length < 3)
      && firstCallback < 50 && !intervals.some(ms => ms >= 50)) return;
    if (!intervals.length && firstCallback >= 50) intervals.push(firstCallback);
    intervals.sort((a, b) => a - b);
    const frames = intervals.length;
    if (!frames) return;
    const middle = Math.floor(frames / 2);
    const median = frames % 2 ? intervals[middle] : (intervals[middle - 1] + intervals[middle]) / 2;
    homeFrames.push({
      unixMs, frames, medianMs: Math.round(median),
      p95Ms: Math.round(intervals[Math.ceil(frames * .95) - 1]), maxMs: Math.round(intervals[frames - 1]),
      over33Ms: intervals.filter(ms => ms > 33).length,
      firstCallbackMs: Math.round(firstCallback), observedMs: Math.round(observed), interrupted, trigger,
      ...longFrames,
    });
    if (homeFrames.length > 12) homeFrames.shift();
  }
}

const CODECS = {
  h264: 'video/mp4; codecs="avc1.42E01E"',
  hevc: 'video/mp4; codecs="hvc1.1.6.L93.B0"',
  av1: 'video/mp4; codecs="av01.0.08M.08"',
  vp8: 'video/webm; codecs="vp8"',
  aac: 'audio/mp4; codecs="mp4a.40.2"',
  ac3: 'audio/mp4; codecs="ac-3"',
  eac3: 'audio/mp4; codecs="ec-3"',
  dts: 'audio/mp4; codecs="dtsc"',
};

function connectedGamepads() {
  try { return Array.from(navigator.getGamepads?.() ?? []); }
  catch { return []; }
}

function diagnosticCapabilities() {
  const video = document.createElement("video");
  const controllers = connectedGamepads().flatMap((pad) => pad?.connected ? [{
    standardMapping: pad.mapping === "standard",
    buttons: Math.min(pad.buttons.length, 255),
    axes: Math.min(pad.axes.length, 255),
  }] : []).slice(0, 8);
  const declaredCodecSupport = Object.fromEntries(
    Object.entries(CODECS).map(([name, type]) => [name, video.canPlayType(type) !== ""]),
  );
  return {
    viewportWidth: window.innerWidth, viewportHeight: window.innerHeight, controllers, declaredCodecSupport,
    reducedMotion: matchMedia("(prefers-reduced-motion: reduce)").matches,
    deviceScalePercent: Math.round(window.devicePixelRatio * 100),
    webviewMajor: Number(navigator.userAgent.match(/Edg\/(\d+)/)?.[1]) || null,
    homeFrames: homeFrames.slice(), uiErrors, rejectedPromises,
  };
}

export function exportAsterDiagnostics(destination: string) {
  return invoke<string>("export_aster_diagnostics", {
    destination,
    client: diagnosticCapabilities(),
  });
}
