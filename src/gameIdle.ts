// Only idle work subscribes to this gate. A new launch during the cooldown
// keeps the same promise pending, so a series of launches never drains the queue.
let running = false;
let resume: ReturnType<typeof setTimeout> | undefined;
let held: Promise<void> | undefined;
let release: (() => void) | undefined;

export function setGameBusy(active: boolean) {
  if (active === running) return;
  running = active;
  if (active) {
    clearTimeout(resume);
    held ??= new Promise<void>((resolve) => { release = resolve; });
  } else {
    // Let the Home screen and the last session's artwork appear first.
    resume = setTimeout(() => {
      if (running) return;
      held = undefined;
      release?.();
      release = undefined;
      resume = undefined;
    }, 2500);
  }
}

export function gameBusy() { return held !== undefined; }

export async function waitForGameIdle() {
  while (held) await held;
}

/** Also defer building long lists. Unmounting or changing the view releases
 * the captured library immediately, even during a long session. */
export function scheduleWhenGameIdle(delay: number, work: () => void) {
  let pending: (() => void) | undefined = work;
  const timer = setTimeout(async () => {
    while (pending && gameBusy()) await waitForGameIdle();
    pending?.();
    pending = undefined;
  }, delay);
  return () => { clearTimeout(timer); pending = undefined; };
}
