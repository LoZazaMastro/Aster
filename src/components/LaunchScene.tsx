import { LaunchFlight } from "./LaunchFlight";
import type { LaunchTransition } from "../launchTransition";
import type { Device } from "../input";
import { Glyph } from "./Glyph";
import { AnimatePresence, motion, useReducedMotion, type TargetAndTransition } from "motion/react";
import { useLayoutEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { curtainLogoPlacement, type CurtainSettings } from "../gameMedia";
import { t } from "../i18n";
import { ease, screenEntryDuration, screenEntryScale } from "../motion";
import { sourceLabel } from "../store";
import type { Game } from "../types";
import { GameName } from "./GameName";
import { Img } from "./Img";
import "../game-media.css";

export const HIDE_HOLD_MS = 2000;
// Same critically damped curve as the native launch timer.
export const HIDE_RETURN_MS = 320;
export function hideResidual(ms: number) {
  if (ms >= HIDE_RETURN_MS) return 0;
  const t = Math.max(0, ms) * .026;
  return (1 + t) * Math.exp(-t);
}
const retract = (progress: number) => 1 - hideResidual(progress * HIDE_RETURN_MS);
export type HideHold = { device: Device; started: number };

function HoldHint({ hold }: { hold: HideHold }) {
  const reduced = useReducedMotion();
  const keys = hold.device === "keys";
  const offset = useMemo(() => Math.min(1, (performance.now() - hold.started) / HIDE_HOLD_MS), [hold.started]);
  const trace = {
    pathLength: 1, strokeDasharray: "1 1", initial: { strokeDashoffset: 1 - offset },
    animate: { strokeDashoffset: 0 }, transition: { duration: (1 - offset) * HIDE_HOLD_MS / 1000, ease: "linear" as const },
    exit: { strokeDashoffset: 1, transition: { duration: HIDE_RETURN_MS / 1000, ease: retract } },
  };
  return <motion.div className="launch-title launch-hide" role="status"
    initial={{ opacity: 0, y: reduced ? 0 : 4 }} animate={{ opacity: 1, y: 0 }} transition={{ duration: .12 }}
    exit={{ opacity: 0, y: reduced ? 0 : 3, transition: { duration: .28, delay: .12 } }}>
    <span className="launch-hide-key" data-keyboard={keys || undefined}>
      <Glyph b="b" device={hold.device} size={1.2} />
      <svg key={hold.started} className="launch-hide-ring" viewBox={keys ? "0 0 64 40" : "0 0 40 40"} aria-hidden="true">
        {keys ? <motion.rect x="2" y="2" width="60" height="36" rx="9" {...trace} />
          : <motion.circle cx="20" cy="20" r="18" transform="rotate(-90 20 20)" {...trace} />}
      </svg>
    </span>
    {t("Hold to hide")}
  </motion.div>;
}

const TEXT = {
  starting: () => [t("Starting"), ""],
  started: () => [t("Starting"), ""],
  timeout: (src: string) => [t("Handed off to {store}", { store: src }), t("If the game opened, you’re all set")],
  error: () => [t("Couldn’t launch"), ""],
};

export function LaunchScene({ game, settings, phase = "starting", message, transition, hold, preview = false, interactive = false, covered = false }: {
  game: Game;
  settings?: CurtainSettings;
  phase?: keyof typeof TEXT;
  message?: string;
  transition?: LaunchTransition;
  hold?: HideHold;
  preview?: boolean;
  interactive?: boolean;
  covered?: boolean;
}) {
  const [title, sub] = TEXT[phase](sourceLabel(game));
  const reduced = useReducedMotion();
  const background = settings?.background || game.art.launchBackground;
  const automatic = !settings?.background && !!game.art.launchBackground;
  const art = background ? [background, ...game.art.hero] : game.art.hero;
  const placement = curtainLogoPlacement(settings, automatic);
  const zoom = (settings?.zoom ?? 100) / 100;
  const [offset] = useState(() => transition ? Math.max(0, performance.now() - transition.started) : 0);
  const delay = transition ? (transition.flightMs - offset) / 1000 : 0;
  const style = {
    "--flight": transition && transition.flightMs + "ms",
    "--release": transition && transition.releaseMs + "ms",
    "--elapsed": -offset + "ms",
    "--launch-background-x": settings?.backgroundX ?? 50,
    "--launch-background-y": settings?.backgroundY ?? 50,
    "--launch-backdrop-zoom": zoom,
    "--launch-logo-x": placement.x,
    "--launch-logo-y": placement.y,
    "--launch-logo-scale": placement.size / 100,
    "--launch-logo-shadow": placement.shadow / 100,
    "--launch-logo-blur": `${placement.blur / 20}rem`,
  } as CSSProperties;
  const starting = phase === "starting";
  const backdrop = { "--launch-drift": zoom, opacity: (settings?.brightness ?? 100) / 100 };
  const detail = phase === "error" || starting ? message : sub;
  const notice = phase === "error" || phase === "timeout";
  const foregroundStart: false | TargetAndTransition = preview ? false : reduced ? { opacity: .55 }
    : { opacity: .55, "--launch-entry-y": ".3rem", "--launch-entry-scale": screenEntryScale };
  const foreground: TargetAndTransition = preview || reduced ? { opacity: 1 }
    : { opacity: 1, "--launch-entry-y": "0rem", "--launch-entry-scale": 1 };
  const foregroundEntry = { delay, duration: reduced ? .12 : screenEntryDuration, ease };

  return <div className={`launch phase-${phase}${transition ? " launch-onda" : ""}${transition?.from ? " launch-with-flight" : ""}${preview ? " launch-preview-scene" : ""}`}
    data-interactive={interactive || undefined} data-covered={covered || undefined} style={style}>
    <motion.div className="launch-art" initial={preview || reduced ? false : { "--launch-drift": zoom * 1.06, opacity: 0 }}
      animate={backdrop} transition={{ opacity: { delay, duration: interactive || reduced ? 0 : transition ? transition.releaseMs / 1000 : .55, ease: transition ? "easeOut" : ease },
        "--launch-drift": { delay, duration: interactive || reduced ? 0 : preview ? .2 : 12, ease: "easeOut" } }}>
      <Img srcs={art} className="launch-art-img" hero />
    </motion.div>

    {transition?.from ? <LaunchFlight transition={transition} scale={placement.size / 100} /> : settings?.showLogo !== false && (!automatic || game.art.logo.length > 0) && <motion.div className="launch-center" initial={transition ? { opacity: 0 } : foregroundStart}
      animate={foreground} transition={foregroundEntry}>
      <div className="launch-logo"><Img srcs={game.art.logo} trim fallback={automatic ? undefined : <GameName name={game.name} />} /></div>
    </motion.div>}
    {!preview && <div className="launch-status">
      {(notice || detail) && <motion.div initial={{ opacity: 0, y: reduced ? 0 : "0.7rem" }} animate={{ opacity: 1, y: 0 }}
        transition={{ duration: reduced ? .12 : .42, ease }}>
        {notice && <div className="launch-title">{title}</div>}
        {detail && <div className="launch-sub" role="status">{detail}</div>}
      </motion.div>}
      <AnimatePresence>{hold && <HoldHint hold={hold} />}</AnimatePresence>
    </div>}
  </div>;
}

export function LaunchPreview({ game, settings, interactive }: { game: Game; settings?: CurtainSettings; interactive?: boolean }) {
  const monitor = useRef<HTMLDivElement>(null);
  const [scale, setScale] = useState(0);
  useLayoutEffect(() => {
    const node = monitor.current;
    if (!node) return;
    const fit = () => setScale(node.clientWidth / Math.max(1, window.innerWidth));
    const observer = new ResizeObserver(fit);
    observer.observe(node);
    window.addEventListener("resize", fit);
    fit();
    return () => { observer.disconnect(); window.removeEventListener("resize", fit); };
  }, []);
  return <figure className={`game-launch-preview${settings?.hidden ? " is-off" : ""}`} aria-label={t("Preview")}>
    <div className="game-launch-monitor" ref={monitor}>
      <div className="game-launch-canvas" aria-hidden="true" style={{ "--launch-preview-scale": scale } as CSSProperties}>
        <LaunchScene game={game} settings={settings} preview interactive={interactive} />
      </div>
      {settings?.hidden && <span className="game-launch-preview-off">{t("Off")}</span>}
    </div>
  </figure>;
}
