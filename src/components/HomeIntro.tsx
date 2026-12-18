import { cubicBezier } from "motion/react";
import { useEffect, useLayoutEffect, useRef } from "react";
import { Layer, useInput } from "../input";
import { gazeAt } from "./AsterEye";
import { endHomeIntro, homeIntroGaze, homeIntroNavigation, homeIntroSmile, useHomeIntro, useHomeIntroPlaying, type IntroOrigin } from "../homeIntro";
import { introSound } from "../sound";
import { closeSetup } from "../store";
import "./home-intro.css";

/**
 * The Home composing itself after the last A of setup (see homeIntro.ts). It animates the real
 * pieces of the Home where they are (logo, section menu, tiles, art, hero, clock, hints): it never draws
 * them again. Until its turn a piece is held out of sight by the stage on `.app[data-home-intro]`;
 * then it comes in with the Web Animations API, which sits above the components' own styles and
 * leaves no trace once cancelled at the end.
 *
 * Timeline (ms from the A), full motion (PACE = 2):
 *   0–1280      the camera dives into the pupil, which fills the screen in its colour
 *   ~1400       setup closes under the colour; 1480–2040 the colour clears: the empty Home
 *   1960        the logo, already in place, fades in (0.5 s); alone on screen for 2.5 s
 *   3160        it smiles, first note; the smile melts back before the rest begins
 *   from 4460   the section icons form, pause and gather into the mascot before the tiles arrive
 */
/** Dec 1: the whole composition at half the speed (twice as long), calmer and more premium. */
const PACE = 2;
const ZOOM_MS = 640 * PACE;
const VEIL_FADE_AT = 740 * PACE;
const VEIL_FADE_MS = 280 * PACE;
const LOGO_AT = 980 * PACE;
/** Only Aster on screen for 2.5 s: it comes in (0.5 s), smiles (it grows, holds and melts back,
 *  ~1.4 s), then the rest of the Home starts composing itself — so nobody misses it. */
const LOGO_IN_MS = 500;
const SMILE_AT = LOGO_AT + 1200;
const SOLO_MS = 2500;
const NAVIGATION_AT = LOGO_AT + SOLO_MS;
const GAMES_SPAN = 680 * PACE;
const SECTION_BEAT = 160;

const EASE_OUT = "cubic-bezier(.16, 1, .3, 1)"; // --ui-ease-out

type Stage = "zoom" | "logo" | "navigation" | "games" | "final";

const onScreen = (rect: DOMRect, bounds: { left: number; right: number }) =>
  rect.width > 0 && rect.right > bounds.left + 1 && rect.left < bounds.right - 1;
const panOf = (element: Element) => {
  const rect = element.getBoundingClientRect();
  return Math.max(-.7, Math.min(.7, ((rect.left + rect.width / 2) / innerWidth * 2 - 1) * .7));
};

/** The same dive at every startup and at the end of setup. The caller decides
 * what the colour reveals. Keep disc and zoom on the same frame clock. */
export function diveIntoEye(surface: HTMLElement | null, disc: HTMLElement | null, origin: IntroOrigin | null, covered: () => void) {
  const box = surface?.getBoundingClientRect();
  const accent = getComputedStyle(document.documentElement).getPropertyValue("--accent").trim() || "#FFCF12";
  const o = origin ?? { x: innerWidth / 2, y: innerHeight / 2, r: 20, color: accent };
  const reach = Math.max(...[[0, 0], [innerWidth, 0], [0, innerHeight], [innerWidth, innerHeight]]
    .map(([x, y]) => Math.hypot(x - o.x, y - o.y))) * 1.04;
  const scale = reach / o.r;
  // Beyond 14× only the inside of the eye remains. Fade out the underlying
  // surface instead of rasterising the entire word at the size of the disc.
  const cap = Math.min(scale, 14);
  if (surface && box) surface.style.transformOrigin = `${o.x - box.left}px ${o.y - box.top}px`;
  if (disc) disc.style.background = o.color || accent;
  const curve = cubicBezier(.6, 0, .35, 1);
  let diveStart = -1;
  let frame = 0;
  const finish = () => {
    cancelAnimationFrame(frame);
    window.clearTimeout(timeout);
    if (disc) disc.style.clipPath = "none";
    covered();
  };
  const step = (now: number) => {
    if (diveStart < 0) diveStart = now;
    const progress = Math.min(1, (now - diveStart) / ZOOM_MS);
    const s = scale ** curve(progress);
    if (surface) {
      surface.style.transform = `scale(${Math.min(s, cap)})`;
      surface.style.opacity = String(Math.max(0, Math.min(1, (1 - Math.log(Math.min(s, cap)) / Math.log(cap)) / .3)));
    }
    if (disc) disc.style.clipPath = `circle(${o.r * s}px at ${o.x}px ${o.y}px)`;
    if (progress < 1) frame = requestAnimationFrame(step);
    else finish();
  };
  frame = requestAnimationFrame(step);
  const timeout = window.setTimeout(finish, ZOOM_MS + 400);
  return () => {
    cancelAnimationFrame(frame);
    window.clearTimeout(timeout);
  };
}

export function HomeIntro() {
  const playing = useHomeIntroPlaying();
  const veil = useRef<HTMLDivElement>(null);

  // Nothing is taken while it plays: no pad, no keys (pointer and wheel: below), no skipping.
  useInput(() => "silent", Layer.update + 100, playing);
  useEffect(() => {
    if (!playing) return;
    const swallow = (event: Event) => {
      event.preventDefault();
      event.stopImmediatePropagation();
    };
    // Releases go through, so nothing held when it started stays held after it.
    const events = ["pointerdown", "mousedown", "click", "dblclick", "auxclick", "contextmenu", "wheel", "touchstart", "touchmove", "keydown"] as const;
    events.forEach((name) => window.addEventListener(name, swallow, { capture: true, passive: false }));
    return () => events.forEach((name) => window.removeEventListener(name, swallow, { capture: true }));
  }, [playing]);

  useLayoutEffect(() => {
    if (!playing) return;
    const { startedAt, origin } = useHomeIntro.getState();
    const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;
    const app = document.querySelector<HTMLElement>(".app");
    const animations: Animation[] = [];
    const timers: number[] = [];
    const elapsed = () => performance.now() - startedAt;
    /** How late the Home is behind the plan (a heavy frame while setup closed): later steps move by as much. */
    let shift = 0;
    /** Runs `run` at `ms` after the A (at once if that's already past). */
    const at = (ms: number, run: () => void) => { timers.push(window.setTimeout(run, Math.max(0, ms + shift - elapsed()))); };
    /** An entry starting at `ms` after the A; held invisible until then. */
    const enter = (element: Element | null | undefined, ms: number, duration: number, from: Keyframe = {}, easing = EASE_OUT) => {
      if (!element) return;
      const opacity = Number(getComputedStyle(element).opacity) || 1;
      animations.push(element.animate([{ transform: "none", opacity: 0, ...from }, { opacity, transform: "none" }], {
        delay: Math.max(0, ms + shift - elapsed()), duration, easing, fill: "both",
      }));
    };
    const stage = (name: Stage) => { if (app) app.dataset.homeIntro = name; };
    const audioAt = (ms: number) => Math.max(0, ms + shift - elapsed()) / 1000;
    /** At `ms`, the eye of the logo turns to `element` (the setup guide's gaze: gazeAt), measured then. */
    const lookAt = (ms: number, element: Element | null | undefined) => {
      if (!element) return;
      at(ms, () => {
        const eye = document.querySelector(".topbar .aster-brand .aster-eye")?.getBoundingClientRect();
        const rect = element.getBoundingClientRect();
        if (!eye || !eye.height || !rect.width) return;
        homeIntroGaze(gazeAt(eye, rect));
      });
    };
    const q = (selector: string) => Array.from(document.querySelectorAll<HTMLElement>(selector));
    stage("zoom");
    let stopDive = () => {};
    // Pieces kept out of sight were never drawn, so their art isn't decoded yet: a tile would come in as an
    // empty frame and its picture pop in after. Decoding now, while the camera dives, has it ready on cue.
    const decode = () => { for (const image of document.querySelectorAll<HTMLImageElement>(".home img, .topbar img, .app > .aster-scene > .bg img")) void image.decode().catch(() => {}); };
    decode();

    const finalPieces = (artAt: number, heroAt: number, restAt: number, duration: number) => {
      stage("final");
      for (const art of q(".app > .aster-scene > .bg > :is(.bg-layer, .bg-trailer-layer)")) enter(art, artAt, duration * 1.5, {}, "ease-out");
      enter(document.querySelector(".home .hero-layer"), heroAt, duration);
      enter(document.querySelector(".home .empty-state"), heroAt, duration);
      for (const piece of q(".home .hero-layer :is(.hero-eyebrow, .hero-stats, .hero-actions)")) enter(piece, restAt, duration);
      enter(document.querySelector(".topbar .aster-main-status"), restAt, duration);
      enter(document.querySelector(".app > .hintbar"), restAt, duration);
    };

    const navigation = (openAt: number, next: (at: number) => void) => {
      at(openAt, () => {
        stage("navigation");
        homeIntroNavigation("icons");
      });
      at(openAt + 68, () => {
        const sections = q("[data-intro-sections] [data-section-id]");
        const start = elapsed() - shift;
        const beat = reduced ? 108 : SECTION_BEAT;
        const revealDuration = reduced ? 120 : 170;
        const hold = reduced ? 130 : 230;
        sections.forEach((section, index) => {
          const cueAt = start + index * beat;
          enter(section, cueAt, revealDuration, reduced ? {} : { transform: "translateY(.2rem) scale(.84)" });
          if (!reduced) lookAt(cueAt, section);
          at(cueAt, () => introSound.section(index, panOf(section)));
        });
        const gatherAt = start + Math.max(0, sections.length - 1) * beat + revealDuration + hold;
        at(gatherAt, () => {
          const brand = document.querySelector(".topbar .aster-brand");
          const eye = brand?.querySelector(".aster-eye") ?? brand;
          const target = eye?.getBoundingClientRect();
          const flight = reduced ? 130 : 410;
          const stagger = reduced ? 0 : 14;
          if (!reduced) homeIntroGaze({ x: -.18, y: 0 });
          sections.forEach((section, index) => {
            const rect = section.getBoundingClientRect();
            const dx = target ? target.left + target.width / 2 - rect.left - rect.width / 2 : 0;
            const dy = target ? target.top + target.height / 2 - rect.top - rect.height / 2 : 0;
            const toward = (part: number, scale: number) => `translate(${dx * part}px, ${dy * part}px) scale(${scale})`;
            const frames: Keyframe[] = reduced ? [{ opacity: 1 }, { opacity: 0 }] : [
              { opacity: 1, transform: "none", offset: 0 },
              { opacity: 1, transform: toward(.58, .93), offset: .61 },
              { opacity: .66, transform: toward(.87, .72), offset: .82 },
              { opacity: 0, transform: toward(1, .45), offset: 1 },
            ];
            animations.push(section.animate(frames, { delay: Math.min(index, 6) * stagger, duration: flight,
              easing: reduced ? "ease-out" : "cubic-bezier(.48, .04, .78, .53)", fill: "forwards" }));
          });
          const impactAt = elapsed() - shift + flight + Math.max(0, Math.min(sections.length - 1, 6)) * stagger;
          at(impactAt, () => {
            const recoil = reduced ? 110 : 290;
            homeIntroNavigation("impact");
            if (brand && !reduced) animations.push(brand.animate([
              { transform: "none", offset: 0 },
              { transform: "translateX(-.54rem) scale(.94, 1.04)", offset: .22 },
              { transform: "translateX(.12rem) scale(1.02, .99)", offset: .56 },
              { transform: "none", offset: 1 },
            ], { duration: recoil, easing: EASE_OUT }));
            introSound.impact(brand ? panOf(brand) : 0);
            for (const piece of q(".topbar :is(.active-section, .active-section-divider)")) enter(piece, impactAt, reduced ? 105 : 180);
            at(impactAt + recoil, () => {
              homeIntroNavigation(null);
              next(impactAt + recoil);
            });
          });
        });
      });
    };

    if (reduced) {
      // The same composition with plain fades and a steady mascot.
      closeSetup();
      at(120, decode);
      at(280, () => {
        stage("logo");
        enter(document.querySelector(".topbar .aster-brand"), 300, 200);
        introSound.wink(audioAt(300));
      });
      navigation(450, (now) => {
        stage("games");
        for (const piece of q(".home :is(.shelf-slot > *, .shelf-glow)")) enter(piece, now + 20, 220);
        at(now + 140, () => {
          finalPieces(now + 140, now + 140, now + 140, 195);
          introSound.chord(0);
        });
        at(now + 440, endHomeIntro);
      });
    } else {
      const disc = veil.current;
      // Setup closes under the colour once the dive has really ended; the colour clears once the Home
      // has been drawn behind it. If that took longer than planned, everything after moves with it.
      const close = () => {
        closeSetup();
        requestAnimationFrame(() => requestAnimationFrame(() => {
          decode();
          shift = Math.max(0, elapsed() - VEIL_FADE_AT);
          if (disc) animations.push(disc.animate([{ opacity: 1 }, { opacity: 0 }], { duration: VEIL_FADE_MS, easing: "ease-in-out", fill: "both" }));
          composeHome();
        }));
      };
      stopDive = diveIntoEye(document.querySelector(".setup"), disc, origin, close);
    }
    function composeHome() {
      // ---- The logo, already in place: in, then a smile with the first note.
      at(LOGO_AT - 40, () => {
        stage("logo");
        const brand = document.querySelector(".topbar .aster-brand");
        enter(brand, LOGO_AT, LOGO_IN_MS, { transform: "scale(.86)" });
        if (brand) introSound.wink(audioAt(SMILE_AT));
      });
      at(SMILE_AT, homeIntroSmile);

      navigation(NAVIGATION_AT, composeAfterNavigation);
    }

    function composeAfterNavigation(now: number) {
      const gamesAt = now + 40;
      const finalAt = gamesAt + 850 * PACE;
      const heroAt = finalAt + 150 * PACE;
      const restAt = finalAt + 300 * PACE;

      // ---- The tiles on screen, left to right; the rest are already there, out of sight.
      at(now, () => {
        const bounds = { left: 0, right: innerWidth };
        const tiles = q(".home .shelf-slot").filter((slot) => Number(getComputedStyle(slot).opacity) > .05 && onScreen(slot.getBoundingClientRect(), bounds))
          .sort((a, b) => a.getBoundingClientRect().left - b.getBoundingClientRect().left);
        const gap = tiles.length > 1 ? Math.min(115 * PACE, GAMES_SPAN / (tiles.length - 1)) : 0;
        const notes: { at: number; pan: number }[] = [];
        stage("games");
        tiles.forEach((slot, i) => {
          const time = gamesAt + i * gap;
          enter(slot.firstElementChild, time, 380 * PACE, { transform: "translateY(1.1rem) scale(.97)" });
          lookAt(time, slot);
          if (i === 0) enter(document.querySelector(".home .shelf-glow"), time, 520 * PACE);
          notes.push({ at: audioAt(time), pan: panOf(slot) });
        });
        introSound.covers(notes);
      });

      // ---- The game's art, its logo, then everything else; the chord settles it.
      at(finalAt - 40, () => {
        finalPieces(finalAt, heroAt, restAt, 520 * PACE);
        // The art fills the screen: the eye looks into it; then the game's logo, the clock, the hints.
        lookAt(finalAt, document.querySelector(".app > .aster-scene > .bg"));
        lookAt(heroAt, document.querySelector(".home .hero-layer .hero-logo") ?? document.querySelector(".home :is(.hero-layer, .empty-state)"));
        lookAt(restAt, document.querySelector(".topbar .aster-main-status"));
        lookAt(restAt + 450, document.querySelector('.app > .hintbar [data-hint-group="end"]') ?? document.querySelector(".app > .hintbar"));
        at(restAt + 1050, () => homeIntroGaze(null));
        introSound.chord(audioAt(finalAt));
      });
      at(restAt + 1500, endHomeIntro);
    }

    return () => {
      stopDive();
      timers.forEach((timer) => window.clearTimeout(timer));
      animations.forEach((animation) => animation.cancel());
      if (app) delete app.dataset.homeIntro;
      const setup = document.querySelector<HTMLElement>(".setup");
      if (setup) Object.assign(setup.style, { transformOrigin: "", transform: "", opacity: "" });
    };
  }, [playing]);

  if (!playing) return null;
  return <>
    <div ref={veil} className="home-intro-veil" aria-hidden="true" />
    <div className="home-intro-shield" aria-hidden="true" />
  </>;
}
