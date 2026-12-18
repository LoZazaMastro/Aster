import { createContext, useCallback, useContext, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { patchAster } from "../aster";
import { errorText, t } from "../i18n";
import { Layer, useInput, useInputDevice } from "../input";
import { useRuntimeMode } from "../runtimeMode";
import { toast, useStore } from "../store";
import type { GuideId } from "../types";
import { ConfirmGlyph, HintBar, useHints } from "./Hints";
import { AsterEye, type EyeMood } from "./AsterEye";
import { Glyph, GlyphText } from "./Glyph";
import "./first-visit-guide.css";

export type GuideStep = { target: string; title: string; text: string; above?: boolean; button?: "menu" | "y" | "a" };

const navigationGuide: readonly GuideStep[] = [{
  target: "navigation-brand",
  title: "Move around Aster",
  text: "{button} opens the navigation menu.",
}];

const controlCenterGuide: readonly GuideStep[] = [{
  target: "control-center-hint",
  title: "Control Center",
  text: "{button} opens the Control Center from anywhere in Aster.",
}];

const windowDashboardGuide: readonly GuideStep[] = [{
  target: "window-dashboard-hint",
  title: "Window dashboard",
  text: "Hold the {button} button to open the window dashboard.",
}];
const SHELL_CONFIRM_DELAY = 3000;
const WINDOW_DASHBOARD_KEYBOARD = { text: "Press {button} to open the window dashboard.", keys: ["Ctrl", "Alt", "P"] } as const;

export const ShellGuideContext = createContext(false);

export function useGuidePending(id: GuideId) {
  return useStore(({ settings }) => settings != null && !settings.aster?.completedGuides?.includes(id));
}

export function NavigationFirstVisit() {
  const { finish } = useFirstVisit("navigation");
  return <FirstVisitGuide steps={navigationGuide} index={0} shortcutButton="view" onAdvance={finish} />;
}

export function ControlCenterFirstVisit() {
  const { finish } = useFirstVisit("control-center");
  return <FirstVisitGuide steps={controlCenterGuide} index={0} shortcutButton="home" onAdvance={finish} confirmDelay={SHELL_CONFIRM_DELAY} />;
}

export function WindowDashboardFirstVisit() {
  const { finish } = useFirstVisit("window-dashboard");
  return <FirstVisitGuide steps={windowDashboardGuide} index={0} shortcutButton="home" onAdvance={finish}
    keyboardShortcut={WINDOW_DASHBOARD_KEYBOARD} confirmDelay={SHELL_CONFIRM_DELAY} />;
}

export function useFirstVisit(id: GuideId) {
  const complete = useStore((s) => s.settings?.aster?.completedGuides?.includes(id) ?? false);
  const [index, setIndex] = useState(0);
  // A finished guide starts again from its first step when it is shown again (guides reset in Settings).
  useEffect(() => { if (complete) setIndex(0); }, [complete]);
  const finish = () => {
    const previous = useStore.getState().settings?.aster?.completedGuides ?? [];
    if (previous.includes(id)) return;
    void patchAster({ completedGuides: [...previous, id] }).catch((error) => {
      const { settings } = useStore.getState();
      if (settings) useStore.setState({
        settings: {
          ...settings,
          aster: { ...settings.aster, completedGuides: settings.aster?.completedGuides?.filter((entry) => entry !== id) },
        },
      });
      toast(errorText(error), "warn");
    });
  };
  return { index, setIndex, complete, finish };
}

type Spot = { x: number; y: number; width: number; height: number };

export function FirstVisitGuide({ steps, index, onAdvance, onBack, shortcutButton, keyboardShortcut, confirmDelay, hostDocument = document, priority: inputPriority }: {
  hostDocument?: Document;
  priority?: number;
  steps: readonly GuideStep[];
  index: number;
  onAdvance: () => void;
  onBack?: () => void;
  shortcutButton?: "view" | "home";
  keyboardShortcut?: { text: string; keys: readonly string[] };
  confirmDelay?: number;
}) {
  const host = hostDocument.defaultView ?? window;
  const portal = hostDocument.querySelector(".app");
  const { target, title, text, above, button } = steps[index];
  const device = useInputDevice();
  const windowsKey = useRuntimeMode((state) => target === "control-center-hint" && device === "keys" && state.mode?.active === true);
  const keys = device === "keys" ? keyboardShortcut : undefined;
  const description = t(keys?.text ?? text);
  const shortcutKeys = keys?.keys.map((label) => t(label));
  const shortcut = shortcutKeys ?? shortcutButton ?? button;
  // The window dashboard has no hint in the bar (138): its bubble stands on its own, with the keys in its text.
  const spotlight = target === "control-center-hint" ? "home" as const : undefined;
  const id = useId();
  const reduced = useReducedMotion();
  const callout = useRef<HTMLElement>(null);
  const [bounds, setBounds] = useState<{ spot?: Spot; x: number; y: number; speaker?: { top: number; width: number; room: number } }>();
  const shellGuide = shortcutButton !== undefined;
  const suppressed = useContext(ShellGuideContext) && !shellGuide;
  const priority = inputPriority ?? (shellGuide ? Layer.update - .5 : Layer.update - 1);
  const last = index === steps.length - 1;
  const [waiting, setWaiting] = useState(Boolean(confirmDelay));
  const [counting, setCounting] = useState(false);
  const countdown = useRef<number | null>(null);
  const pointerReady = useRef(false);
  const startCountdown = useCallback(() => {
    if (!confirmDelay || countdown.current !== null) return;
    setCounting(true);
    countdown.current = host.setTimeout(() => setWaiting(false), confirmDelay);
  }, [confirmDelay, host]);
  useEffect(() => () => {
    if (countdown.current !== null) host.clearTimeout(countdown.current);
    countdown.current = null;
  }, [host]);
  const placed = Boolean(bounds);
  useEffect(() => {
    if (reduced && placed) startCountdown();
  }, [placed, reduced, startCountdown]);
  // Fade everything out before handing input back to the screen.
  const [leaving, setLeaving] = useState(false);
  const leaveTimer = useRef<number | null>(null);
  useEffect(() => () => {
    if (leaveTimer.current !== null) host.clearTimeout(leaveTimer.current);
    leaveTimer.current = null;
  }, [host]);
  const leave = (then: () => void) => {
    if (leaveTimer.current !== null) return;
    if (reduced) { leaveTimer.current = 0; then(); return; }
    setLeaving(true);
    leaveTimer.current = host.setTimeout(then, 240);
  };
  const advance = () => {
    if (leaving || waiting) return;
    if (last) leave(onAdvance);
    else onAdvance();
  };
  useInput((action, repeat, phase) => {
    if (leaving || waiting || repeat || phase === "release") return "silent";
    if (action === "a") return advance();
    if (!shellGuide && action === "b" && onBack) return index === 0 ? leave(onBack) : onBack();
    return "silent";
  }, priority, !suppressed);
  useHints([["a", last ? "End of guide" : "Continue"], ["b", "Back"]], priority, !shellGuide && !suppressed);

  useLayoutEffect(() => {
    const panel = callout.current;
    const group = [...hostDocument.querySelectorAll<HTMLElement>(`[data-guide-target="${target}"]`)].find((node) => node.getClientRects().length);
    const subject = group?.querySelector<HTMLElement>("[data-guide-anchor]") ?? group;
    if (!panel) return;
    // Measure the words, not the space assigned to their flex/grid column.
    const label = subject?.querySelector("[data-guide-label]") ??
      (subject?.hasAttribute("data-guide-anchor") ? subject.querySelector("span") : null);
    const words = label && hostDocument.createRange();
    if (label && words) words.selectNodeContents(label);
    panel.focus({ preventScroll: true });
    const scroller = subject?.parentElement?.closest<HTMLElement>(".aster-list, .setup-scroll-viewport");
    if (subject && scroller && scroller !== subject) {
      const view = scroller.getBoundingClientRect();
      const item = subject.getBoundingClientRect();
      if (item.top < view.top || item.bottom > view.bottom) {
        scroller.scrollTop += item.top - view.top - (view.height - item.height) / 2;
      }
    }
    let timer = 0;
    let keepTracking = true;
    const started = host.performance.now();
    const place = () => {
      const box = subject?.getBoundingClientRect();
      const w = host.innerWidth;
      const h = host.innerHeight;
      const edge = 20;
      // The bubble never rises over the tab bar: its top stops under it.
      const ceiling = Math.max(edge, (hostDocument.querySelector('.topbar')?.getBoundingClientRect().bottom ?? 0) + 12);
      const bottom = h - Math.max(48, h * .085);
      const spread = 10;
      const width = panel.offsetWidth;
      const height = panel.offsetHeight;
      const margin = 17;
      const clamp = (value: number, min: number, max: number) => Math.max(min, Math.min(value, max));
      const left = clamp((box?.left ?? 0) - spread, 0, w);
      const top = clamp((box?.top ?? 0) - spread, 0, h);
      const right = clamp((box?.right ?? 0) + spread, 0, w);
      const base = clamp((box?.bottom ?? 0) + spread, 0, h);
      if (!box?.width || !box.height || right <= left || base <= top) {
        const x = (w - width) / 2;
        const y = clamp((h - height) / 2, ceiling, bottom - height);
        setBounds((old) => !old?.spot && old?.x === x && old.y === y ? old : { x, y });
        return;
      }
      const bottomHint = shortcutButton === "home";
      let x = clamp(left + (right - left - width) / 2, edge, w - width - edge);
      let y = base + margin;
      if (above) {
        y = top - height - margin;
      } else if (bottomHint) {
        x = clamp(box.left, edge, w - width - edge);
        y = top - margin - height;
      } else if (right + margin + width <= w - edge || left - margin - width >= edge) {
        x = right + margin + width <= w - edge ? right + margin : left - margin - width;
        y = (top + base - height) / 2;
      } else if (y + height > bottom && top - margin - height >= ceiling) {
        y = top - margin - height;
      } else if (y + height > bottom) {
        y = top > (h - base) ? ceiling : bottom - height;
      }
      // In a demonstration keep the actual choices unobscured, even when
      // the space above them includes the tab bar.
      y = clamp(y, above ? edge : ceiling, bottomHint ? h - height - edge : bottom - height);
      let speaker;
      const text = words?.getBoundingClientRect();
      if (text?.width) {
        const beside = text.right + clamp(box.height * .21, 8, 16);
        const room = w - edge - beside;
        if (room >= 210) {
          // Aster points to the option. Only the bubble needs to move away
          // from the top bar and hints, even when its translation wraps.
          const center = box.top + box.height / 2;
          x = beside;
          y = clamp(box.bottom - height, ceiling, bottom - height);
          speaker = { top: center - y, width: Math.min(box.height * .82, width * .16), room };
        }
      }
      const next = { spot: { x: left, y: top, width: right - left, height: base - top }, x, y, speaker };
      setBounds((old) => old?.spot && Math.abs(old.spot.x - next.spot.x) + Math.abs(old.spot.y - next.spot.y)
        + Math.abs(old.spot.width - next.spot.width) + Math.abs(old.spot.height - next.spot.height)
        + Math.abs(old.x - next.x) + Math.abs(old.y - next.y) < .5 && old.speaker?.top === next.speaker?.top
        && old.speaker?.width === next.speaker?.width && old.speaker?.room === next.speaker?.room ? old : next);
    };
    const track = () => {
      place();
      if (keepTracking && host.performance.now() - started < 1200) timer = host.requestAnimationFrame(track);
    };
    track();
    const observer = new host.ResizeObserver(place);
    if (subject) observer.observe(subject);
    if (label) observer.observe(label);
    observer.observe(panel);
    host.addEventListener("resize", place);
    hostDocument.addEventListener("scroll", place, true);
    return () => {
      keepTracking = false;
      host.cancelAnimationFrame(timer);
      observer.disconnect();
      host.removeEventListener("resize", place);
      hostDocument.removeEventListener("scroll", place, true);
    };
  }, [target, above, suppressed, shortcutButton, portal, hostDocument, host]);

  // Aster beside the bubble, like a desk assistant: it looks at what it's showing, and smiles at each new step.
  const [cheer, setCheer] = useState(false);
  useLayoutEffect(() => {
    if (reduced) return;
    setCheer(true);
    const timer = host.setTimeout(() => setCheer(false), 900);
    return () => host.clearTimeout(timer);
  }, [index, reduced, host]);
  const panelBox = callout.current?.getBoundingClientRect();
  const lookAt = bounds?.spot && panelBox ? {
    x: Math.max(-1, Math.min(1, (bounds.spot.x + bounds.spot.width / 2 - (bounds.x + panelBox.width * .12)) / 260)),
    y: Math.max(-1, Math.min(1, (bounds.spot.y + bounds.spot.height / 2 - (bounds.y + panelBox.height / 2)) / 220)),
  } : undefined;
  const mood: EyeMood = cheer ? "happy" : lookAt ? "look" : "idle";
  if (!portal || suppressed) return null;
  return createPortal(<><motion.div className="first-guide" data-shell-guide={shellGuide || undefined} data-confirm-waiting={waiting || undefined}
    initial={false} animate={{ opacity: leaving ? 0 : 1 }}
    transition={{ duration: reduced ? 0 : .22, ease: "easeIn" }}>
    <motion.svg className="first-guide-shade" width="100%" height="100%" aria-hidden="true"
      initial={reduced ? false : { opacity: 0 }} animate={{ opacity: 1 }} transition={{ duration: .2 }}>
      <defs>
        <filter id={id + "-fade"} x="-35%" y="-80%" width="170%" height="260%"><feGaussianBlur stdDeviation="7" /></filter>
        <mask id={id + "-cut"} maskUnits="userSpaceOnUse" x="0" y="0" width="100%" height="100%">
          <rect width="100%" height="100%" fill="white" />
          <AnimatePresence initial={false}>
            {bounds?.spot && <motion.rect initial={reduced ? false : { opacity: 0 }} animate={{ ...bounds.spot, opacity: 1 }}
              exit={{ opacity: 0 }} transition={{ duration: reduced ? 0 : .24, ease: "easeOut" }}
              fill="black" rx="15" filter={`url(#${id}-fade)`} />}
          </AnimatePresence>
          {/* Andrea, 17 Dec: only the option the guide points at is lit, never a halo around the callout. */}
        </mask>
      </defs>
      <rect width="100%" height="100%" mask={`url(#${id}-cut)`} />
    </motion.svg>
    <motion.section className="first-guide-callout" ref={callout} tabIndex={-1} role="dialog" aria-modal="true"
      aria-labelledby={id + "-title"} aria-describedby={id + "-text"}
      style={{ maxWidth: bounds?.speaker?.room }}
      initial={false} animate={{ left: bounds?.x ?? 0, top: bounds?.y ?? 0, opacity: bounds ? 1 : 0 }}
      transition={{ duration: reduced ? 0 : .3, ease: [.16, 1, .3, 1] }}>
      <motion.div className="first-guide-mascot" aria-hidden="true"
        style={bounds?.speaker ? { width: bounds.speaker.width } : undefined}
        data-anchored={bounds?.speaker ? "" : undefined}
        // Andrea, 18 Dec: «la mascotte a volte… fa un piccolo scatto da sopra a sotto». While the layout settles
        // (the keyboard rising, a translation wrapping) the bubble glides to each new place, but the mascot's
        // height beside the option it points at was set at once. It now glides with the bubble, on its curve.
        initial={reduced ? false : { opacity: 0, scale: .7, y: 10 }}
        animate={{ opacity: 1, scale: 1, y: 0, ...(bounds?.speaker ? { top: bounds.speaker.top } : {}) }}
        transition={{ type: "spring", stiffness: 260, damping: 18, top: { duration: reduced ? 0 : .3, ease: [.16, 1, .3, 1] } }}>
        <AsterEye mood={mood} look={lookAt} />
      </motion.div>
      <AnimatePresence initial={true} mode="wait">
      <motion.div key={index} className="first-guide-bubble" style={{ transformOrigin: "0% 100%" }}
        onPointerDown={confirmDelay ? () => { pointerReady.current = !waiting; } : undefined}
        onClick={(event) => {
          const target = event.target;
          if (event.defaultPrevented || confirmDelay && event.detail > 0 && !pointerReady.current ||
              target instanceof host.Element && target.closest("button, a[href], input, select, textarea, [role=button], [role=link]")) return;
          advance();
        }}
        onAnimationComplete={startCountdown}
        initial={reduced ? false : { opacity: 0, scale: .86, x: -10 }} animate={{ opacity: 1, scale: 1, x: 0 }}
        exit={reduced ? undefined : { opacity: 0, scale: .92, transition: { duration: .12 } }}
        transition={{ type: "spring", stiffness: 420, damping: 30, delay: reduced ? 0 : .12 }}>
        {!shellGuide && <div className="first-guide-steps" aria-hidden="true">{steps.map((step, n) =>
          <span key={step.target} className={n <= index ? "is-lit" : ""} />)}</div>}
        <h2 id={id + "-title"}>{t(title)}</h2>
        <p id={id + "-text"}>{shortcut ? <GlyphText text={description} button={shortcut} windowsKey={windowsKey} /> : description}</p>
        <button type="button" className="first-guide-continue" aria-disabled={waiting || undefined}
          onClick={(event) => { if (!confirmDelay || event.detail === 0 || pointerReady.current) advance(); }}>
          {confirmDelay ? <ConfirmGlyph delay={confirmDelay} waiting={waiting} counting={counting} device={device} size={.8} /> : <Glyph b="a" size={.8} />}
          <span>{t("Continue")}</span>
        </button>
      </motion.div>
      </AnimatePresence>
    </motion.section>
  </motion.div>
  {shellGuide && <HintBar shellShortcuts navigationShortcut controlCenterShortcut
    tutorial={{ spotlight, confirmInCallout: true }} />}
  </>, portal);
}
