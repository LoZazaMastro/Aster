import { api, isTauri } from "./api";

/** Request 145: Andrea sees the Control Center open and close in jerks on his TV with the pad, while the
 *  same animation is smooth in an isolated copy. Each opening and closing writes one line to the log with
 *  how long it took from the request and how many frames it lost, so his own presses tell where it goes. */
let requested: { at: number; from: string } | undefined;
const steps: string[] = [];

export function markControlCenterRequest(from: string) {
  requested = { at: Date.now(), from };
  steps.length = 0;
}

/** A step of the separate window's preparation, written with the next opening's line. */
export function markControlCenterStep(step: string) {
  if (requested) steps.push(`${step}@${Date.now() - requested.at}`);
}

export function traceControlCenterFrames(view: Window, phase: "open" | "close", where: "window" | "popup") {
  if (!isTauri) return;
  const request = phase === "open" ? requested : undefined;
  const preparation = phase === "open" ? steps.join(",") : "";
  if (phase === "open") { requested = undefined; steps.length = 0; }
  const started = Date.now();
  const gaps: number[] = [];
  let last = 0;
  let first = 0;
  const tick = (now: number) => {
    if (!last) {
      first = Date.now() - started;
      // Item 52: the first painted frame, on the same wall clock as Rust's [home.timing] lines (home_timing.rs).
      const epoch = Math.round((view.performance.timeOrigin + now) * 1000);
      api.log("info", `[home.timing] ${where === "popup" ? "panel" : "main"}-first-paint-${phase} epoch_us=${epoch}`);
    }
    else gaps.push(now - last);
    last = now;
    if (Date.now() - started < 700 && !view.closed) { view.requestAnimationFrame(tick); return; }
    const worst = gaps.length ? Math.round(Math.max(...gaps)) : 0;
    const late = gaps.filter((gap) => gap > 25).length;
    const since = request ? ` from=${request.from} since_request_ms=${started - request.at}` : "";
    const steps = preparation ? ` steps=${preparation}` : "";
    api.log("info", `[ui] control center trace ${phase} where=${where}${since}${steps} first_frame_ms=${first} frames=${gaps.length + 1} worst_ms=${worst} over_25ms=${late}`);
  };
  view.requestAnimationFrame(tick);
}
