import { useEffect, useReducer } from "react";

/** Redraws once a second until `until` (Unix ms), so a «retrying in 0:08» label counts down. */
export function useCountdown(until: number | undefined) {
  const [, tick] = useReducer((n: number) => n + 1, 0);
  useEffect(() => {
    if (until === undefined || !Number.isFinite(until) || until <= Date.now()) return;
    const timer = window.setInterval(() => {
      tick();
      if (Date.now() >= until) window.clearInterval(timer);
    }, 1000);
    return () => window.clearInterval(timer);
  }, [until]);
}

/** The soonest of several countdowns, for one hook over a list. */
export function soonest(times: (number | undefined)[]): number | undefined {
  const now = Date.now();
  const ahead = times.filter((at): at is number => at !== undefined && Number.isFinite(at) && at > now);
  return ahead.length ? Math.min(...ahead) : undefined;
}
