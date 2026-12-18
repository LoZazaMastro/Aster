import { createContext, useContext, useEffect, useRef, useState } from "react";
import type { EyeLook, EyeMood } from "../AsterEye";

/**
 * Scenes of Aster: small looping cartoons where the eye of the «a» plays with a monochrome object
 * (umbrella, gamepad, newspaper…). The eye itself belongs to whoever hosts the scene, so it can
 * travel from one scene to the next; a scene only tells it where to look and how to feel.
 *
 * Every scene draws in the monogram's own coordinates (viewBox 0 0 104 107.6), on layers laid
 * exactly over the eye: `is-back` under it, `is-front` over it. Ink is currentColor, light is the accent.
 */
export type EyePose = { mood: EyeMood; look?: EyeLook; dot?: string };
export type SceneProps = { reduced: boolean };

export const EyeDirector = createContext<(pose: EyePose) => void>(() => {});

/** Tells the host's eye what to do whenever the pose changes. */
export function useDirect(pose: EyePose) {
  const direct = useContext(EyeDirector);
  const key = JSON.stringify(pose);
  useEffect(() => { direct(pose); }, [key]); // eslint-disable-line react-hooks/exhaustive-deps
}

/**
 * Walks a list of phase lengths (ms) in a loop and returns the current phase.
 * With reduced motion the scene holds one still pose: `still`.
 */
export function useLoop(durations: readonly number[], reduced: boolean, still = 0) {
  const [phase, setPhase] = useState(reduced ? still : 0);
  const lengths = useRef(durations);
  lengths.current = durations;
  useEffect(() => {
    if (reduced) { setPhase(still); return; }
    let current = 0;
    setPhase(0);
    let timer = 0;
    const next = () => {
      current = (current + 1) % lengths.current.length;
      setPhase(current);
      timer = window.setTimeout(next, lengths.current[current]);
    };
    timer = window.setTimeout(next, lengths.current[0]);
    return () => window.clearTimeout(timer);
  }, [reduced, still]);
  return phase;
}

/** A value that runs from 0 to 1 every `period` ms, sampled every `every` ms (0 when reduced). */
export function useSweep(period: number, reduced: boolean, every = 160) {
  const [value, setValue] = useState(0);
  useEffect(() => {
    if (reduced) { setValue(0); return; }
    const start = performance.now();
    const id = window.setInterval(() => setValue(((performance.now() - start) % period) / period), every);
    return () => window.clearInterval(id);
  }, [period, reduced, every]);
  return value;
}

/** The monogram's coordinate box: scenes draw in it and may spill outside (overflow visible). */
export const BOX = "0 0 104 107.6";
