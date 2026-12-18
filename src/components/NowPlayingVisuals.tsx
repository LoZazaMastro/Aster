import { lazy, Suspense, useEffect, useRef } from "react";
import { toSrc } from "../api";
import { OceanLayer, ParticleVisualizerLayer } from "./NowPlayingCanvasEffects";
import type { ParticleMode } from "./NowPlayingParticles";
import { readVisualLevels, visualResponse, type VisualInput } from "./nowPlayingVisualInput";
import "./now-playing-effects.css";

export type { VisualLevels } from "./nowPlayingVisualInput";

const ReactiveParticles = lazy(() => import("./NowPlayingParticles").then((module) => ({ default: module.ReactiveParticlesLayer })));

export const stageEffects = [
  ["lyrics", "Lyrics"], ["particleField", "Particle field"], ["particleTunnel", "Particle tunnel"], ["particleSphere", "Particle sphere"],
  ["particleWave", "Particle wave"], ["particleRing", "Particle ring"], ["particleKnot", "Particle knot"],
  ["particleCone", "Particle cone"], ["flower", "Flower"], ["circle", "Circle"], ["coverBlur", "Cover blur"],
  ["glow", "Glow"], ["ocean", "Ocean"], ["energySaver", "Energy saver"],
] as const;

export type StageEffect = typeof stageEffects[number][0];

function Atmosphere({ mode, coverUrl, playing, readLevels }: Pick<VisualInput, "playing" | "readLevels"> & {
  mode: "coverBlur" | "glow"; coverUrl?: string;
}) {
  const host = useRef<HTMLDivElement>(null);
  const input = useRef({ playing, readLevels });
  input.current = { playing, readLevels };
  useEffect(() => {
    const element = host.current;
    if (!element) return;
    const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)");
    let frame = 0;
    let energy = 0;
    let last = performance.now();
    let applied = "";
    const draw = (now: number) => {
      const delta = Math.min(.05, Math.max(0, (now - last) / 1000));
      last = now;
      if (!document.hidden) {
        const next = readVisualLevels(input.current, reducedMotion.matches);
        energy += (next.energy - energy) * visualResponse(.3, delta);
        const value = energy < .001 ? "" : energy.toFixed(4);
        if (value !== applied) {
          applied = value;
          if (value) element.style.setProperty("--np-live", value);
          else element.style.removeProperty("--np-live");
        }
      }
      frame = requestAnimationFrame(draw);
    };
    frame = requestAnimationFrame(draw);
    return () => cancelAnimationFrame(frame);
  }, []);
  return <div className={"np-effect np-effect-" + mode} aria-hidden="true" ref={host}>
    {mode === "glow" ? <><span className="np-original-glow" /><span className="np-original-glow" /></>
      : coverUrl ? <img src={coverUrl} className="np-original-cover-blur" alt="" /> : null}
  </div>;
}

export function NowPlayingVisuals({ mode, cover, tint, playing, camera, readLevels }: VisualInput & {
  mode: StageEffect; cover?: string | null; tint: string;
}) {
  // Lyrics draw their own tinted backdrop in NowPlayingLyrics.
  if (mode === "energySaver" || mode === "lyrics") return null;
  const coverUrl = cover ? toSrc(cover) : undefined;
  if (mode === "coverBlur" || mode === "glow") return <Atmosphere mode={mode} coverUrl={coverUrl} playing={playing} readLevels={readLevels} />;
  const particle = mode.startsWith("particle") ? mode.slice(8).toLowerCase() as ParticleMode : null;
  return <div className={"np-effect np-effect-" + mode} aria-hidden="true">
    {particle ? <Suspense fallback={null}><ReactiveParticles mode={particle} coverUrl={coverUrl}
        accent={tint} playing={playing} camera={camera} readLevels={readLevels} /></Suspense>
      : mode === "flower" || mode === "circle" ? <ParticleVisualizerLayer mode={mode} tint={tint} coverUrl={coverUrl} playing={playing} readLevels={readLevels} />
      : <OceanLayer playing={playing} readLevels={readLevels} />}
  </div>;
}
