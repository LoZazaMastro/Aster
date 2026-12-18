import { useEffect, useState } from "react";
import { motion } from "motion/react";
import { eyeSound } from "../../sound";
import { useDirect, type SceneProps } from "./director";
import { Sunglasses } from "./Sunglasses";

/**
 * Theme, played like a theatre.
 * Dark: the house lights go down first, the whole stage dims; a beat later the follow spot comes on
 * with its clunk ringing in the hall, a soft round light on Aster, and the house stays dim around it.
 * Light: everything is lit, the house lights are up and Aster puts its sunglasses on.
 * The app starts dark, so entering the step plays the dark cue once.
 *
 * The house and the light are layers centred on the eye and far larger than the screen, so they
 * reach every edge whatever the eye's place.
 */
/** Aster arrives and settles first; then the house goes down; then the spot. */
const ARRIVE_MS = 900;
const OFF_MS = 900;

export function ThemeScene({ reduced, theme }: SceneProps & { theme: "dark" | "light" | string }) {
  const light = theme === "light";
  // dark: "off" (house down) → "spot" (follow spot on); light: "lit".
  const [cue, setCue] = useState<"lit" | "wait" | "off" | "spot">(light ? "lit" : reduced ? "spot" : "wait");
  const [first, setFirst] = useState(true);
  useEffect(() => {
    if (light) { setCue("lit"); setFirst(false); return; }
    if (reduced) { setCue("spot"); return; }
    // Coming from Light the house goes down at once; on arrival it waits for Aster to settle.
    const wait = first ? ARRIVE_MS : 0;
    setFirst(false);
    setCue(wait ? "wait" : "off");
    const down = window.setTimeout(() => setCue("off"), wait);
    const spot = window.setTimeout(() => { setCue("spot"); eyeSound.spotlight(); }, wait + OFF_MS);
    return () => { window.clearTimeout(down); window.clearTimeout(spot); };
  }, [light, reduced]); // eslint-disable-line react-hooks/exhaustive-deps

  useDirect(cue === "lit" ? { mood: "happy" }
    : cue === "wait" ? { mood: "idle" }
    : cue === "off" ? { mood: "look", look: { x: -.5, y: -.2 } }
    : { mood: "look", look: { x: 0, y: -.8 } });

  const slow = { duration: reduced ? .2 : .55, ease: [.4, 0, .2, 1] as const };
  return <>
    {/* House lights down: a uniform dimming of the whole stage. */}
    <motion.div className="scene-house" aria-hidden="true" initial={{ opacity: 0 }}
      animate={{ opacity: cue === "off" ? 1 : 0 }} transition={cue === "spot" ? { duration: .12 } : slow} />
    {/* The follow spot: the stage stays dim around a soft round of light on Aster. */}
    <motion.div className="scene-house is-spot" aria-hidden="true" initial={{ opacity: 0 }}
      animate={{ opacity: cue === "spot" ? 1 : 0 }} transition={cue === "spot" ? { duration: .08 } : slow} />
    {/* The beam: a cone of light falling from the rig above onto Aster, brightest where it lands. */}
    <motion.div className="scene-spot-beam" aria-hidden="true" initial={{ opacity: 0 }}
      animate={cue === "spot" ? { opacity: reduced ? 1 : [0, 1, .8, 1] } : { opacity: 0 }}
      transition={cue === "spot" ? { duration: reduced ? .2 : .5, times: reduced ? undefined : [0, .12, .3, 1] } : slow} />
    <motion.div className="scene-spot" aria-hidden="true" initial={{ opacity: 0, scale: .9 }}
      animate={cue === "spot" ? { opacity: reduced ? 1 : [0, 1, .82, 1], scale: 1 } : { opacity: 0, scale: .96 }}
      transition={cue === "spot" ? { duration: reduced ? .2 : .5, times: reduced ? undefined : [0, .12, .3, 1] } : slow} />
    <motion.div className="scene-spot-floor" aria-hidden="true" initial={{ opacity: 0 }}
      animate={{ opacity: cue === "spot" ? 1 : 0 }} transition={cue === "spot" ? { duration: .3, delay: .04 } : slow} />
    <Sunglasses on={light} reduced={reduced} delay={.2} />
  </>;
}
