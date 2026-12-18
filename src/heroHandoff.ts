/**
 * Home → game page: the hero's store line, logo and stats don't fade out and in again, they move
 * from where they are on the Home to where the page has them (and back on B). The page's copies are
 * moved with a FLIP: each starts drawn where the Home's was, then glides to its own place; the Home's
 * are hidden meanwhile, so the two are never seen at once.
 */

import { unseen } from "./layoutChanges";
import { animateFromTimeline } from "./motion";

/** A busy first render of the page can take a while; a mark older than this is stale. */
const SHARE_WINDOW = 2000;
export const GLIDE = 640;
export const GLIDE_EASE = "cubic-bezier(.2,.8,.2,1)";
/** Between the eyebrow's tags that only the page has. */
export const TAG_STAGGER = 150;

// Transfer the visible picture back to the departing Home hero. Its parent
// already owns the normal horizontal slide and fade for a change of game.
const departing = new WeakMap<HTMLElement, () => void>();
export function releaseDepartingHero(hero: HTMLElement) { departing.get(hero)?.(); }

let marked: { id: string; at: number } | null = null;

const reducedMotion = () => matchMedia("(prefers-reduced-motion: reduce)").matches;

/** The Home is opening this game's page from its hero. */
export function markHomeHandoff(id: string) {
  marked = reducedMotion() ? null : { id, at: performance.now() };
}

export interface HomeParts {
  hero: HTMLElement;
  /** The store's mark and name, and the tags after them (not "Running"). */
  eyebrow: (HTMLElement | SVGElement)[];
  logo: HTMLElement | null;
  stats: Map<string, HTMLElement>;
}

const labelOf = (stat: Element) => stat.querySelector(".stat-label")?.textContent ?? "";

export function homeParts(id: string): HomeParts | null {
  const heroes = [...document.querySelectorAll<HTMLElement>(".home .hero[data-hero-game]")].filter((hero) => hero.dataset.heroGame === id);
  const hero = heroes[heroes.length - 1];
  const eyebrow = hero?.querySelector<HTMLElement>(".hero-eyebrow");
  if (!hero || !eyebrow) return null;
  const image = hero.querySelector<HTMLElement>(".hero-title > .hero-logo.is-loaded");
  const name = hero.querySelector<HTMLElement>(".hero-title > .hero-name");
  const stats = new Map<string, HTMLElement>();
  for (const stat of hero.querySelectorAll<HTMLElement>(".hero-stats > .stat")) stats.set(labelOf(stat), stat);
  return {
    hero,
    eyebrow: [...eyebrow.children].filter((el): el is HTMLElement | SVGElement => (el instanceof HTMLElement || el instanceof SVGElement) && !el.classList.contains("live")),
    logo: image ?? name,
    stats,
  };
}

/** Whether the page being opened now for this game takes the Home's hero over. */
export function takesHomeHandoff(id: string): { logo: "image" | "name" | null } | null {
  if (!marked || marked.id !== id || performance.now() - marked.at > SHARE_WINDOW || reducedMotion()) return null;
  const parts = homeParts(id);
  if (!parts) return null;
  return { logo: parts.logo ? (parts.logo.tagName === "IMG" ? "image" : "name") : null };
}

export function clearHomeHandoff() {
  marked = null;
}

/**
 * Where an element of the Home will be once its view has settled: the view is scaled up while a
 * page covers it, and comes back to its size as it fades back in.
 */
function settledRect(el: HTMLElement): DOMRect {
  const rect = el.getBoundingClientRect();
  const view = el.closest<HTMLElement>(".view");
  if (!view || !view.offsetWidth) return rect;
  const box = view.getBoundingClientRect();
  const scale = box.width / view.offsetWidth;
  if (Math.abs(scale - 1) < 0.0005) return rect;
  const cx = box.left + box.width / 2, cy = box.top + box.height / 2;
  return new DOMRect(cx + (rect.left - cx) / scale, cy + (rect.top - cy) / scale, rect.width / scale, rect.height / scale);
}

function fly(el: HTMLElement, from: DOMRect, to: DOMRect, { scale = false, back = false } = {}) {
  const sx = scale && to.width ? from.width / to.width : 1;
  const sy = scale && to.height ? from.height / to.height : 1;
  const offset = `translate(${from.left - to.left}px, ${from.top - to.top}px) scale(${sx}, ${sy})`;
  const frames = [{ transform: offset, transformOrigin: "0 0" }, { transform: "translate(0px, 0px) scale(1, 1)", transformOrigin: "0 0" }];
  return animateFromTimeline(el, back ? frames.reverse() : frames, { duration: GLIDE, easing: GLIDE_EASE, fill: back ? "forwards" : "none" });
}

/** The size `.details-logo` gives this picture: its cropped size, within its max-width and max-height, at least its min-height. */
function sizeLikePage(copy: HTMLImageElement, source: HTMLImageElement, title: HTMLElement) {
  const inset = /inset\(([^)]*)\)/.exec(source.style.getPropertyValue("object-view-box"))?.[1].trim().split(/\s+/).map((v) => parseFloat(v) / 100);
  const [top, right = top, bottom = top, left = right] = inset ?? [0];
  let w = source.naturalWidth * (1 - left - right), h = source.naturalHeight * (1 - top - bottom);
  if (!(w > 0 && h > 0)) return;
  const style = getComputedStyle(copy);
  const px = (value: string, of: number) => value.endsWith("%") ? parseFloat(value) / 100 * of : parseFloat(value);
  const maxW = px(style.maxWidth, title.clientWidth) || Infinity, maxH = px(style.maxHeight, title.clientHeight) || Infinity;
  const minH = px(style.minHeight, title.clientHeight) || 0;
  const ratio = w / h;
  const fit = Math.min(1, maxW / w, maxH / h);
  w *= fit; h *= fit;
  if (h < minH) { h = minH; w = Math.min(maxW, minH * ratio); }
  copy.style.width = `${w}px`;
  copy.style.height = `${h}px`;
}

/** A stat after another draws a separator line on its left (`.stat + .stat`); the first one doesn't. */
const separator = (stat: HTMLElement) => {
  const shadow = getComputedStyle(stat).boxShadow;
  return shadow && shadow !== "none" ? shadow : null;
};

const valueRect = (stat: HTMLElement) => (stat.querySelector<HTMLElement>(".stat-value") ?? stat).getBoundingClientRect();

export interface Handoff {
  /** Milliseconds until the store line is in place on the page. */
  remaining(): number;
  /** Glides back to the Home; resolves once there (the Home's own are shown again). Null when it can't. */
  back(): Promise<void> | null;
  /** The page was opened again while leaving: undoes what `back()` moved or faded. */
  stay(): void;
  /** The Home's elements shown again (the page left another way, or unmounted). */
  release(): void;
  /** Undone entirely: what it started stops, the Home's elements show again. */
  dispose(): void;
}

/**
 * Started in the page's first layout, before it paints. `body` is the page's .details-body.
 */
export function startHandoff(id: string, body: HTMLElement): Handoff | null {
  const home = homeParts(id);
  const eyebrow = body.querySelector<HTMLElement>(":scope > .details-eyebrow");
  if (!home || !eyebrow) return null;
  clearHomeHandoff();
  const made: Animation[] = [];
  const hidden = new Set<HTMLElement | SVGElement>();
  const hide = (el: HTMLElement | SVGElement) => { el.style.visibility = "hidden"; hidden.add(el); };
  // A Home stat whose separator the page's copy doesn't draw (a stat before it only the Home shows,
  // like "Played —") keeps its line: only its contents are hidden, and the line fades with the Home.
  // A line only the page's copy draws fades in (and out on the way back) instead of appearing at once.
  const hideStat = (homeStat: HTMLElement, pageStat: HTMLElement, back = false) => {
    const homeLine = separator(homeStat), pageLine = separator(pageStat);
    if (homeLine && !pageLine) for (const child of homeStat.children) hide(child as HTMLElement);
    else hide(homeStat);
    if (pageLine && !homeLine) {
      const frames = [{ boxShadow: unseen(pageLine) }, { boxShadow: pageLine }];
      made.push(pageStat.animate(back ? frames.reverse() : frames, { duration: back ? 260 : 600, delay: back ? 0 : 160, easing: "ease-out", fill: back ? "forwards" : "backwards" }));
    }
  };
  const release = () => {
    for (const el of hidden) el.style.visibility = "";
    hidden.clear();
  };
  const track = (animation: Animation) => (made.push(animation), animation);

  // The store line: the whole line moves with its first word; tags the Home didn't show come after.
  const homeEyebrowSpans = home.eyebrow.filter((el): el is HTMLElement => el.tagName === "SPAN");
  const anchorFrom = homeEyebrowSpans[0]?.getBoundingClientRect();
  const pageSpans = [...eyebrow.children].filter((el): el is HTMLElement => el.tagName === "SPAN");
  const anchorTo = pageSpans[0]?.getBoundingClientRect();
  let lineMove: Animation | null = null;
  if (anchorFrom && anchorTo) {
    const to = eyebrow.getBoundingClientRect();
    lineMove = track(fly(eyebrow, new DOMRect(to.left + anchorFrom.left - anchorTo.left, to.top + anchorFrom.top - anchorTo.top, to.width, to.height), to));
  }
  const homeTags = new Set(homeEyebrowSpans.map((el) => el.textContent));
  let late = 0;
  for (const span of pageSpans.slice(1)) {
    if (homeTags.has(span.textContent)) continue;
    track(span.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 380, delay: GLIDE + late++ * TAG_STAGGER, easing: "ease-out", fill: "backwards" }));
  }
  home.eyebrow.forEach(hide);

  // The logo: a copy of the Home's decoded picture stands in until the page's own has loaded.
  const title = body.querySelector<HTMLElement>(":scope > .details-title");
  let logoCopy: HTMLElement | null = null;
  let swap = 0;
  if (home.logo && title) {
    const from = home.logo.getBoundingClientRect();
    if (home.logo.tagName === "IMG") {
      logoCopy = home.logo.cloneNode(false) as HTMLElement;
      logoCopy.className = "details-logo is-loaded";
      logoCopy.setAttribute("data-logo-copy", "");
      logoCopy.style.transition = "none";
      title.setAttribute("data-logo-handoff", "");
      title.append(logoCopy);
      // Its pixels are decoded, but a new <img> learns its size only once loaded: it gets the size
      // the page's own logo will have, worked out from the picture's (cropped) size.
      sizeLikePage(logoCopy as HTMLImageElement, home.logo as HTMLImageElement, title);
      track(fly(logoCopy, from, logoCopy.getBoundingClientRect(), { scale: true }));
      const until = performance.now() + 5000;
      const check = () => {
        const real = title.querySelector<HTMLElement>(":scope > .details-logo.is-loaded:not([data-logo-copy])");
        const ready = real && getComputedStyle(real).opacity === "1";
        const moving = logoCopy?.getAnimations().length;
        if (ready && !moving) {
          logoCopy?.remove();
          logoCopy = null;
          title.removeAttribute("data-logo-handoff");
          return;
        }
        // Its own never came: the copy simply stays.
        if (performance.now() < until || moving) swap = requestAnimationFrame(check);
      };
      swap = requestAnimationFrame(check);
    } else {
      const own = title.querySelector<HTMLElement>(":scope > .hero-name");
      if (own) track(fly(own, from, own.getBoundingClientRect(), { scale: true }));
    }
    hide(home.logo);
  }

  // The stats: each one by its label, so a stat only one side shows doesn't throw the others off.
  const rows = [...body.querySelectorAll<HTMLElement>(":scope > .hero-stats")];
  for (const row of rows) {
    for (const stat of row.querySelectorAll<HTMLElement>(":scope > .stat")) {
      const match = home.stats.get(labelOf(stat));
      if (!match) {
        track(stat.animate([{ opacity: 0, filter: "blur(6px)", transform: "translateY(22px)" }, { opacity: 1, filter: "blur(0px)", transform: "translateY(0px)" }],
          { duration: 600, delay: 160, easing: GLIDE_EASE, fill: "backwards" }));
        continue;
      }
      const from = valueRect(match), to = valueRect(stat);
      const box = stat.getBoundingClientRect();
      track(fly(stat, new DOMRect(box.left + from.left - to.left, box.top + from.top - to.top, box.width, box.height), box));
      hideStat(match, stat);
    }
  }

  let leaving: Animation[] = [];
  let generation = 0;
  let returning: HTMLElement[] = [];
  let detach = () => {};
  const frame = (r: DOMRect, base: DOMRect) => ({
    transformOrigin: "0 0",
    transform: `translate(${r.left - base.left}px, ${r.top - base.top}px) scale(${base.width ? r.width / base.width : 1}, ${base.height ? r.height / base.height : 1})`,
  });

  return {
    remaining() {
      if (!lineMove || lineMove.playState === "finished" || lineMove.playState === "idle") return 0;
      return Math.max(0, GLIDE - Number(lineMove.currentTime ?? 0));
    },
    release() {
      cancelAnimationFrame(swap);
      release();
    },
    dispose() {
      generation++;
      detach();
      for (const animation of leaving) animation.cancel();
      cancelAnimationFrame(swap);
      for (const animation of made) animation.cancel();
      logoCopy?.remove();
      logoCopy = null;
      title?.removeAttribute("data-logo-handoff");
      release();
    },
    /** Andrea, 14 Dec: opening and closing the same game quickly left «solo logo e statistiche». The page was
     * opened again while it was leaving: what `back()` had faded out or sent home stayed that way, because
     * those animations hold their last frame. The page that stays takes them all back. */
    stay() {
      if (!leaving.length) return;
      generation++;
      detach();
      const poses = returning.map(el => [el, el.getBoundingClientRect()] as const);
      const fades = leaving.flatMap(a => {
        const effect = a.effect as KeyframeEffect | null;
        const el = effect?.target;
        return el instanceof HTMLElement && effect?.getKeyframes().some(k => k.opacity != null)
          ? [{ el, opacity: getComputedStyle(el).opacity }] : [];
      });
      for (const animation of leaving) animation.cancel();
      leaving = [];
      returning = [];
      for (const [el, rect] of poses) {
        const motion = track(fly(el, rect, el.getBoundingClientRect(), { scale: true }));
        if (el === eyebrow) lineMove = motion;
      }
      for (const { el, opacity } of fades) {
        track(animateFromTimeline(el, [{ opacity }, { opacity: getComputedStyle(el).opacity }], { duration: 180, easing: GLIDE_EASE }));
      }
    },
    back() {
      cancelAnimationFrame(swap);
      const now = homeParts(id);
      if (!now) return null;
      release();
      const turn = ++generation;
      returning = [];
      const moves: Animation[] = [];
      leaving = moves;
      const backTo = (el: HTMLElement, target: DOMRect, from: DOMRect, scale = false) => {
        el.getAnimations().forEach((animation) => animation.cancel());
        const base = el.getBoundingClientRect();
        const end = scale ? target : new DOMRect(target.left, target.top, base.width, base.height);
        returning.push(el);
        moves.push(animateFromTimeline(el, [frame(from, base), frame(end, base)], { duration: GLIDE, easing: GLIDE_EASE, fill: "forwards" }));
      };
      const gone: Animation[] = [];
      // Everything measured before anything moves.
      const spans = now.eyebrow.filter((el): el is HTMLElement => el.tagName === "SPAN");
      const homeAnchor = spans[0] && settledRect(spans[0]);
      const pageSpansNow = [...eyebrow.children].filter((el): el is HTMLElement => el.tagName === "SPAN");
      const pageAnchor = pageSpansNow[0]?.getBoundingClientRect();
      const eyebrowRect = eyebrow.getBoundingClientRect();
      const logo = logoCopy ?? title?.querySelector<HTMLElement>(":scope > .details-logo.is-loaded, :scope > .hero-name") ?? null;
      const logoPair = logo && now.logo && (now.logo.tagName === logo.tagName || logoCopy) ? [settledRect(now.logo), logo.getBoundingClientRect()] as const : null;
      const statPairs = rows.flatMap((row) => [...row.querySelectorAll<HTMLElement>(":scope > .stat")].map((stat) => {
        const match = now.stats.get(labelOf(stat));
        if (!match) return null;
        const from = settledRect(match.querySelector<HTMLElement>(".stat-value") ?? match), to = valueRect(stat);
        return { stat, match, from, to, box: stat.getBoundingClientRect() };
      }).filter((pair) => pair !== null));

      if (homeAnchor && pageAnchor) {
        backTo(eyebrow, new DOMRect(eyebrowRect.left + homeAnchor.left - pageAnchor.left, eyebrowRect.top + homeAnchor.top - pageAnchor.top, eyebrowRect.width, eyebrowRect.height), eyebrowRect);
        now.eyebrow.forEach(hide);
        // Tags only the page has go before the line leaves.
        const homeTagsNow = new Set(spans.map((el) => el.textContent));
        for (const span of pageSpansNow.slice(1)) {
          if (!homeTagsNow.has(span.textContent)) gone.push(span.animate([{ opacity: 1 }, { opacity: 0 }], { duration: 200, easing: "ease-in", fill: "forwards" }));
        }
      }
      if (logo && logoPair && now.logo) {
        backTo(logo, logoPair[0], logoPair[1], true);
        hide(now.logo);
        const original = now.logo;
        const transfer = () => {
          if (turn !== generation) return;
          detach();
          const pose = frame(logo.getBoundingClientRect(), original.getBoundingClientRect());
          // The hero unmounts after its own exit. Hold only the child's
          // current pose so the parent can animate it without snapping.
          original.animate([pose, pose], { duration: 1, fill: "both" });
          original.style.visibility = "";
          hidden.delete(original);
          leaving.push(logo.animate([{ visibility: "hidden" }, { visibility: "hidden" }], { duration: 1, fill: "both" }));
        };
        departing.set(now.hero, transfer);
        detach = () => { if (departing.get(now.hero) === transfer) departing.delete(now.hero); };
      }
      const moved = new Set<HTMLElement>();
      for (const { stat, match, from, to, box } of statPairs) {
        backTo(stat, new DOMRect(box.left + from.left - to.left, box.top + from.top - to.top, box.width, box.height), box);
        hideStat(match, stat, true);
        moved.add(stat);
      }
      // What isn't going back to the Home fades out as the page does today.
      const fading: HTMLElement[] = [];
      const page = body.parentElement;
      for (const child of body.children) {
        if (child === eyebrow || child === title || (child.classList.contains("hero-stats") && child.querySelector(".stat") && [...child.querySelectorAll(":scope > .stat")].some((s) => moved.has(s as HTMLElement)))) continue;
        fading.push(child as HTMLElement);
      }
      if (logoPair === null && title) fading.push(title);
      if (!homeAnchor || !pageAnchor) fading.push(eyebrow);
      for (const row of rows) for (const stat of row.querySelectorAll<HTMLElement>(":scope > .stat")) if (!moved.has(stat) && !fading.includes(row)) fading.push(stat);
      if (page) for (const child of page.children) if (child !== body) fading.push(child as HTMLElement);
      const root = page?.parentElement;
      if (root) for (const child of root.children) if (child !== page) fading.push(child as HTMLElement);
      for (const el of fading) gone.push(el.animate([{ opacity: getComputedStyle(el).opacity }, { opacity: 0 }], { duration: 260, easing: "cubic-bezier(.4,0,1,1)", fill: "forwards" }));
      const glides = Promise.all(moves.map((move) => move.finished.catch(() => {}))).then(() => { if (turn === generation) { detach(); release(); } });
      leaving = [...moves, ...gone];
      return glides;
    },
  };
}
