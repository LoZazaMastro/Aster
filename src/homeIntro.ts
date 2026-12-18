import { create } from "zustand";
import type { EyeLook } from "./components/AsterEye";

/**
 * The Home composing itself after the last A of setup: the camera dives into Aster's pupil,
 * then the Home comes in piece by piece, one note each. It plays once, right after setup, never
 * at a normal start: nothing about it is saved, so a reload never sees it again.
 *
 * While it plays, no music starts (neither the interface soundtrack nor a game's theme) and no
 * input is taken; when it ends, the music comes in with a fade.
 */
export type IntroOrigin = { x: number; y: number; r: number; color: string };

/** Use the resting centre as the eye turns to look ahead, even after a long wait. */
export function introPupil(pupil: SVGCircleElement | null): IntroOrigin | null {
  const frame = pupil?.parentElement as SVGGraphicsElement | null | undefined;
  const matrix = frame?.getScreenCTM?.();
  if (!pupil || !matrix) return null;
  const centre = new DOMPoint(pupil.cx.baseVal.value, pupil.cy.baseVal.value).matrixTransform(matrix);
  const r = pupil.r.baseVal.value * Math.hypot(matrix.a, matrix.b);
  if (!Number.isFinite(centre.x) || !Number.isFinite(centre.y) || !Number.isFinite(r) || r <= 0) return null;
  return { x: centre.x, y: centre.y, r, color: getComputedStyle(pupil).fill };
}

type HomeIntroState = {
  /** From the last A of setup to the end of the composition. */
  playing: boolean;
  /** performance.now() at the A. */
  startedAt: number;
  /** The pupil on screen when A was pressed; null without one (the zoom then becomes a fade). */
  origin: IntroOrigin | null;
  /** Bumped to make the logo of the top bar smile once. */
  smile: number;
  /** Where the logo's eye looks while the Home composes itself: at the piece coming in; null, ahead. */
  gaze: EyeLook | null;
  /** The decorative icon sequence before interactive navigation becomes available. */
  navigationStage: "icons" | "impact" | null;
  /** Fade (ms) for the music that starts first after the composition; 0 otherwise. */
  musicFade: number;
};

export const useHomeIntro = create<HomeIntroState>()(() => ({
  playing: false, startedAt: 0, origin: null, smile: 0, gaze: null,
  navigationStage: null, musicFade: 0,
}));

export const useHomeIntroPlaying = () => useHomeIntro((state) => state.playing);
export const homeIntroPlaying = () => useHomeIntro.getState().playing;

/** How long the first music after it takes to come in. */
export const HOME_INTRO_MUSIC_FADE_MS = 1800;

/** Called by setup on its last A. */
export function beginHomeIntro(origin: IntroOrigin | null) {
  if (homeIntroPlaying()) return;
  useHomeIntro.setState({ playing: true, startedAt: performance.now(), origin, gaze: null,
    navigationStage: null, musicFade: 0 });
}

let fadeReset = 0;
export function endHomeIntro() {
  if (!homeIntroPlaying()) return;
  window.clearTimeout(fadeReset);
  useHomeIntro.setState({ playing: false, origin: null, gaze: null, navigationStage: null, musicFade: HOME_INTRO_MUSIC_FADE_MS });
  // Only the music that starts now fades in this slowly; later starts keep their own fade.
  fadeReset = window.setTimeout(() => useHomeIntro.setState({ musicFade: 0 }), HOME_INTRO_MUSIC_FADE_MS + 1500);
}

export const homeIntroSmile = () => useHomeIntro.setState((state) => ({ smile: state.smile + 1 }));
export const homeIntroGaze = (gaze: EyeLook | null) => useHomeIntro.setState({ gaze });
export const homeIntroNavigation = (navigationStage: HomeIntroState["navigationStage"]) => useHomeIntro.setState({ navigationStage });
