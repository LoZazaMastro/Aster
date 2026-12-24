/** The catalogue may know a running time before a streamed file has been probed.
 * Only use the selected episode's own length, never a series-wide average. */
export function runtimeSeconds(value?: number | string): number | undefined {
  const match = typeof value === "string" ? value.match(/^\s*(?:(\d+)\s*h\s*)?(\d+)\s*min\.?\s*$/i) : null;
  const minutes = typeof value === "number" ? value : match ? Number(match[1] ?? 0) * 60 + Number(match[2]) : 0;
  return Number.isFinite(minutes) && minutes > 0 && minutes <= 1440 ? minutes * 60 : undefined;
}

/** A remux may report Infinity until the final frame. The catalogue is only
 * an estimate for the progress bar, never evidence that a seek is possible. */
export function directDuration(end?: number, hint?: number) {
  const duration = end && Number.isFinite(end) && end > 0 ? end : hint;
  return duration && Number.isFinite(duration) && duration > 0 ? duration : undefined;
}

export function directSeekable(video: Pick<HTMLMediaElement, "duration" | "seekable">, time: number) {
  if (Number.isFinite(video.duration) && video.duration > 0) return true;
  const ranges = video.seekable;
  for (let i = 0; i < ranges.length; ++i) {
    if (time >= ranges.start(i) && time <= ranges.end(i)) return true;
  }
  return false;
}

/** MediaSource reports the length of the converted segment at endOfStream.
 * A completed segment is not proof that the original file has ended. */
export function conversionEnd(full: number, probe: number | undefined, hint: number | undefined, retryAt?: number) {
  const known = probe ?? hint;
  // A catalogue duration is approximate. Never chase a small difference in credits.
  if (!known || full >= known - (probe ? 10 : Math.max(90, known * .05))) return "complete";
  if (retryAt !== undefined && full <= retryAt + 1) return "stalled";
  return "partial";
}
