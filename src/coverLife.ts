// The cover in focus leans a little toward the right stick, like a case held in the hand.
// Nothing runs while the stick rests: `lean` is called by the input loop only when it moves or has just let go.

const FOCUSED = [
  ".cover.is-focused .cover-frame",
  ".cinema-card.is-focused .cinema-poster",
  ".music-provider-item.is-focused > .music-provider-item-art",
  ".music-bp-player-cover:has(> .music-bp-cover-link.is-focused) > .music-bp-art",
  ".apps-shelf .app-tile.is-focused .app-tile-frame",
].join(",");
const DEAD = .2;
const DEGREES = 10;
const SURFACES = {
  view: ".view.is-active:not([inert])",
  search: ".search .search-results.is-active",
  collection: ".cinema-extras-shade:not([inert]) .cinema-collection",
};
// The approved feel of the lean: `transition: transform 120ms ease-out` toward each new angle,
// and back upright the same way. The input loop retargets every frame, as the CSS transition did.
const RESPONSE = 120;
type Motion = { frame: HTMLElement; host: HTMLElement; x: number; y: number; from: [number, number];
  to: [number, number]; start: number; returning: number };
const motions = new WeakMap<HTMLElement, Motion>();
let leaning: Motion | undefined;

/** A game cover draws its focus glow on the card around the frame (`.cover::before`), so the
    card gets the same angles and the glow leans with the frame instead of staying behind. */
function engage(frame: HTMLElement, at: number): Motion {
  const previous = motions.get(frame);
  if (previous) {
    cancelAnimationFrame(previous.returning);
    return previous;
  }
  const host = frame.classList.contains("cover-frame") ? frame.parentElement ?? frame : frame;
  const motion: Motion = { frame, host, x: 0, y: 0, from: [0, 0], to: [0, 0], start: at, returning: 0 };
  motions.set(frame, motion);
  frame.setAttribute("data-lean", "");
  if (host !== frame) host.setAttribute("data-lean-glow", "");
  return motion;
}

function angle(m: Motion, x: number, y: number) {
  if (m.x.toFixed(2) !== x.toFixed(2)) m.host.style.setProperty("--lean-x", x.toFixed(2) + "deg");
  if (m.y.toFixed(2) !== y.toFixed(2)) m.host.style.setProperty("--lean-y", y.toFixed(2) + "deg");
  m.x = x;
  m.y = y;
}

/** CSS `ease-out`, cubic-bezier(0, 0, .58, 1), at `progress` of the duration. */
export function easeOut(progress: number) {
  if (progress <= 0) return 0;
  if (progress >= 1) return 1;
  let low = 0, high = 1, t = progress;
  for (let n = 0; n < 24; n++) {
    t = (low + high) / 2;
    const x = 1.74 * (1 - t) * t * t + t * t * t;
    if (x < progress) low = t; else high = t;
  }
  return 3 * t * t - 2 * t * t * t;
}

/** Like a CSS transition: a new target starts a fresh 120 ms ease-out from the angle shown now. */
function steer(m: Motion, x: number, y: number, now: number) {
  // Advance the previous segment before accepting another sample, even during continuous motion.
  const k = easeOut((now - m.start) / RESPONSE);
  angle(m, m.from[0] + (m.to[0] - m.from[0]) * k, m.from[1] + (m.to[1] - m.from[1]) * k);
  if (m.to[0].toFixed(2) !== x.toFixed(2) || m.to[1].toFixed(2) !== y.toFixed(2)) {
    m.from = [m.x, m.y];
    m.to = [x, y];
    m.start = now;
    return false;
  }
  return k >= 1;
}

/** Each outgoing frame settles independently. Re-selecting it continues from its current angle. */
function release() {
  const m = leaning;
  if (!m) return;
  leaning = undefined;
  steer(m, 0, 0, performance.now());
  const { frame, host } = m;
  const settle = () => {
    const now = performance.now();
    if (!steer(m, 0, 0, now) && frame.isConnected) {
      m.returning = requestAnimationFrame(settle);
      return;
    }
    host.style.removeProperty("--lean-x");
    host.style.removeProperty("--lean-y");
    frame.removeAttribute("data-lean");
    if (host !== frame) host.removeAttribute("data-lean-glow");
    motions.delete(frame);
  };
  m.returning = requestAnimationFrame(settle);
}

const eased = (value: number) => {
  const size = Math.abs(value);
  return size < DEAD ? 0 : (size - DEAD) / (1 - DEAD) * Math.sign(value);
};

/** `x` and `y` are the right stick as the pad gives it: right and down are positive. */
export function lean(x: number, y: number, surface: keyof typeof SURFACES | null) {
  const across = eased(x), along = eased(y);
  if (!surface || !across && !along) return release();
  const target = document.querySelector(SURFACES[surface])?.querySelector<HTMLElement>(FOCUSED);
  if (!target || target.closest("[inert], [hidden]")) return release();
  if (target !== leaning?.frame) release();
  const now = performance.now();
  const m = leaning ??= engage(target, now);
  // The input loop samples every frame, also during rapid navigation when CSS transitions are off.
  // Pushing the stick right turns the right edge away; pushing it up tips the top away.
  steer(m, -along * DEGREES, across * DEGREES, now);
}
