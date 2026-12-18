// The same physical axis can arrive from SDL or the browser. Called once, only
// after the input router has already selected the current navigation device.
export type HorizontalMove = (direction: "left" | "right", repeat: boolean) => void;
export const stickLevels = new WeakMap<Element, HorizontalMove>();

export function focusedLevel(page: Document) {
  const focus = page.activeElement;
  if (!focus) return;
  // Settings labels and quick tiles are the focus stop before pressing A.
  const native = focus.matches('input[type="range"]') ? focus : focus.matches("button")
    ? focus.nextElementSibling?.matches("input.volume-slider") ? focus.nextElementSibling
      : focus.closest(".aster-settings-volume,.cc-quick-tile.is-level")?.querySelector("input.volume-slider")
    : null;
  // Some editors move their highlight without moving DOM focus. Only use
  // that selection in the active dialog, never a slider behind a popup.
  const scope = focus.closest('dialog[open], [aria-modal="true"]') ?? page;
  const level = scope.querySelector<HTMLInputElement>('input[data-stick-focused="true"]') ?? native;
  if (!level || level.matches(':disabled,[data-stick-focused="false"]') ||
      level.closest('[inert],[hidden],[aria-disabled="true"]') || !level.getClientRects().length) return;
  const adjust = stickLevels.get(level);
  if (adjust) return { owner: level, move: adjust };
  // Standalone speaker controls and the playback scrubber use native ranges.
  // Keep the same input listeners, bounds and focus as a drag on that range.
  const range = level as HTMLInputElement;
  const move: HorizontalMove = direction => {
    const before = range.valueAsNumber, up = direction === "right";
    if (range.step === "any") range.valueAsNumber = before + (up ? 5 : -5);
    else if (up) range.stepUp();
    else range.stepDown();
    if (range.valueAsNumber !== before) range.dispatchEvent(new (page.defaultView?.Event ?? Event)("input", { bubbles: true }));
  };
  return { owner: level, move };
}

export type StickTarget = { owner: object; move: HorizontalMove; page?: boolean };
export function horizontalRepeater() {
  let held: { owner?: object; direction: "left" | "right"; next: number } | undefined;
  return (x: number, y: number, now: number, target: () => StickTarget | undefined, wake: () => boolean) => {
    const amount = Math.abs(x);
    if (amount < .29) { held = undefined; return false; }
    const direction = x < 0 ? "left" : "right";
    const repeat = held?.direction === direction;
    if (amount < (repeat ? .35 : .47) || amount <= Math.abs(y)) return false;
    // Keep ownership until neutral. A new menu, focus or game must not inherit a hold.
    if (repeat && held && now < held.next) return !!held.owner;
    const dest = target();
    if (!dest || (repeat && held?.owner !== dest.owner) || (!repeat && wake())) {
      held = { direction, next: Infinity };
      return false;
    }
    const delay = dest.page ? (repeat ? 175 : 320)
      : !repeat ? 270 : Math.round(115 - 86 * Math.max(0, Math.min(1, (amount - .35) / .65)));
    held = { direction, owner: dest.owner, next: now + delay };
    dest.move(direction, repeat);
    return true;
  };
}

// In edit mode, shoulder buttons jump ten displayed units. A coarse control
// (e.g. a delay in milliseconds) must still land on one of its legal stops.
export function sliderJump(action: string, value: number, min = 0, max = 100, step = 1): number | undefined {
  if (action !== "lb" && action !== "rb") return;
  const unit = step > 0 ? step : 1;
  const distance = Math.max(1, Math.round(10 / unit)) * unit;
  return Math.min(max, Math.max(min, Number((value + (action === "lb" ? -distance : distance)).toFixed(6))));
}
