import { useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import type { LaunchTransition } from "../launchTransition";
import { LaunchWave, prepareLaunchWave } from "./LaunchWave";

const smooth = (t: number) => t * t * (3 - 2 * t);

// Generate one compositor animation. No layout reads, store updates or
// interpolation on the main thread while the game is starting.
function flightFrames(source: DOMRect, goal: DOMRect, scale: number) {
  const x = source.left + source.width / 2 - (goal.left + goal.width / 2);
  const y = source.bottom - source.height / 2 - (goal.top + goal.height / 2);
  const ratio = Math.min(source.width / goal.width, source.height / goal.height);
  return Array.from({ length: 81 }, (_, i) => {
    const p = i / 80, u = Math.max(0, (p - .215) / .785);
    const f = smooth(u), pull = smooth(Math.min(1, p / .215)) * (1 - f);
    const arc = 16 * u * u * (1 - u) * (1 - u), speed = 4 * u * (1 - u);
    const tx = x * (1 - f + .064 * pull);
    const ty = y * (1 - u * u * (2 - u) + .064 * pull) - innerHeight * .065 * arc;
    const k = (ratio + (1 - ratio) * f) * (1 - .052 * pull + .118 * arc + .012 * speed);
    return { transform: `translate3d(${tx / scale}px,${ty / scale}px,0) scale(${k * (1 + .024 * speed)},${k * (1 - .021 * speed)})` };
  });
}

function landingFrames(scale: number) {
  return Array.from({ length: 61 }, (_, i) => {
    const s = i / 60;
    const pressure = Math.sin(s * 33) * Math.exp(-s * 12.7);
    const bob = .004 * innerHeight * Math.sin(s * 26) * Math.exp(-s * 10.3);
    return { transform: `translateY(${bob / scale}px) scale(${1 + .028 * pressure},${1 - .067 * pressure})` };
  });
}

export function LaunchFlight({ transition, scale }: { transition: LaunchTransition; scale: number }) {
  const { from, flightMs, releaseMs, started } = transition;
  const logo = useRef<HTMLImageElement>(null);
  const [landed, setLanded] = useState<HTMLImageElement | null>(null);
  useLayoutEffect(() => {
    const image = logo.current;
    if (!from || !image || !scale) return;
    let flight: Animation | undefined, bounce: Animation | undefined;
    let drop = 0, warm: (() => void) | undefined;
    const fly = () => {
      const goal = image.getBoundingClientRect();
      if (!goal.width || !goal.height) return;
      image.style.visibility = "";
      const left = started + flightMs - performance.now();
      if (left <= -releaseMs) return;
      warm = prepareLaunchWave(image);
      if (left > 0) flight = image.animate(flightFrames(from.box, goal, scale), { duration: flightMs, delay: left - flightMs });
      drop = window.setTimeout(() => {
        flight?.cancel();
        setLanded(image);
        bounce = image.animate(landingFrames(scale), { duration: releaseMs });
      }, Math.max(0, left));
    };
    if (image.complete && image.naturalWidth) fly();
    else {
      image.style.visibility = "hidden";
      image.addEventListener("load", fly, { once: true });
    }
    return () => {
      image.removeEventListener("load", fly);
      window.clearTimeout(drop);
      flight?.cancel();
      bounce?.cancel();
      warm?.();
    };
  }, [from, flightMs, releaseMs, scale, started]);
  if (!from) return null;
  return <>
    <div className="launch-center">
      <div className="launch-logo">
        <img ref={logo} className="is-loaded" src={from.src} alt="" draggable={false}
          style={{ objectViewBox: from.crop || undefined } as CSSProperties} />
      </div>
    </div>
    {landed && <LaunchWave logo={landed} durationMs={releaseMs} />}
  </>;
}
