import { SuspendedSurface } from "../surface";
import { AnimatePresence, motion, useIsPresent, useReducedMotion } from "motion/react";
import { Channel } from "@tauri-apps/api/core";
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode, type WheelEvent as ReactWheelEvent } from "react";
import { api, isTauri } from "../api";
import { invoke, restoreGuide } from "../asterApi";
import { errorText, t } from "../i18n";
import { useInput } from "../input";
import { closeYouTubeSite, openGameDetails, openGameMenu, toast, useStore } from "../store";
import { placeholderHue } from "../util";
import { retroArchWindowLabel } from "../emulatorLabel";
import { ScrollingText } from "./ScrollingText";
import { useInterfaceAccent } from "../artworkAccent";
import { CENTER_PRIORITY } from "./ControlCenterWidgets";
import { useHints, type Hint } from "./Hints";
import { AccentedAsterLogo } from "./AccentedAsterLogo";
import { Img } from "./Img";
import { PanelRowButton } from "./PanelList";
import { SettingsShortcutIcon } from "./SettingsShortcutIcon";
import { ActionConfirmation } from "./ActionConfirmation";
import { ShellPowerConfirmation, SYSTEM_POWER_ACTIONS, type SystemPowerAction } from "./ShellPowerConfirmation";
import { canQuitAster, useRuntimeMode } from "../runtimeMode";
import { SystemMonitor } from "./SystemMonitor";
import "./window-dashboard.css";

/** One card: a game or an app, with every window it has open (see window_dashboard.rs). The first
    card is Aster itself: the way back to it, with nothing to close and no options. */
type WindowEntry = { handle: number; ownerHandle?: number; pid: number; created?: string; title: string; gameId?: string | null; minimized?: boolean; current?: boolean; windows?: number; home?: boolean; youtube?: boolean;
  /** The card's other windows that can come to the front on their own; Down unfolds them under the card. */
  linked?: LinkedWindow[];
  /** Set on a linked window: the key of the card it belongs to. */
  linkedTo?: string };
type LinkedWindow = { handle: number; pid: number; created?: string; title: string; minimized?: boolean };
type Box = { x: number; y: number; w: number; h: number };
type CardMove = { to: Box; from?: Box; startedMs?: number; animation?: Animation };
type Option = { id: string; label: string; leading?: ReactNode; run: () => void | Promise<void> };
// The active modal may come and go while the dashboard is open. Keep the card and the pad's
// selection in place, while previews, activation and release always use its live handle.
const keyOf = (w: WindowEntry) => w.home ? "aster" : w.youtube ? "youtube" : w.linkedTo ? `linked-${w.pid}-${w.handle}-${w.created ?? ""}`
  : `${w.pid}-${w.ownerHandle ?? w.handle}-${w.created ?? ""}`;
const HOME: WindowEntry = { handle: 0, pid: 0, title: "Aster", home: true };
const YOUTUBE: WindowEntry = { handle: 0, pid: 0, title: "YouTube", youtube: true };

export type DashboardTrace = { id: number; started: number };
export type AsterDashboardFrame = { left: number; top: number; width: number; height: number; visible: boolean };

export function logDashboard(trace: DashboardTrace | undefined, phase: string, extra = "") {
  if (!trace || !isTauri) return;
  api.log("info", `dashboard trace id=${trace.id} ${phase} elapsed_ms=${Math.round(performance.now() - trace.started)} epoch_ms=${Date.now()}${extra ? " " + extra : ""}`);
}

/** Match --ui-dur-move / --ui-ease-standard and window_previews.rs. */
const MOVE_MS = 320;
const EXIT_FADE_MS = 112;
const MOVE_EASING = "cubic-bezier(.2,.8,.2,1)";
/** Cards on each side of the selected one that keep a live preview. */
const LIVE_REACH = 2;

// Outside Aster for Windows (the browser preview) there are no windows: a sample list lays the screen out.
const sample: WindowEntry[] = import.meta.env.DEV ? [
  { handle: 1, pid: 1, title: "Forza Horizon 5", current: true, windows: 3, linked: [
    { handle: 11, pid: 1, title: "Forza Horizon 5 - Settings" },
    { handle: 12, pid: 5, title: "Publisher launcher", minimized: true },
  ] },
  { handle: 2, pid: 2, title: "Steam", windows: 1 },
  { handle: 3, pid: 3, title: "Discord", minimized: true, windows: 1 },
  { handle: 4, pid: 4, title: "Spotify", windows: 1 },
] : [];
function call<T>(command: string, args: Record<string, unknown>, fallback: T): Promise<T> {
  return isTauri ? invoke<T>(command, args) : Promise.resolve(fallback);
}

// A card can lose its DWM preview after the first frame. The channel belongs to
// this layout only. A failure may arrive before the first reply.
function showPreviews(targets: (Box & { handle: number })[], durationMs: number, traceId: number | undefined,
  publish: (live: ReadonlySet<number>) => void) {
  let initial: number[] | undefined;
  const lost = new Set<number>();
  const update = () => { if (initial) publish(new Set(initial.filter(handle => !lost.has(handle)))); };
  const onLost = isTauri && targets.length ? new Channel<number[]>(handles => {
    for (const handle of handles) lost.add(handle);
    update();
  }) : undefined;
  return call<number[]>("dashboard_previews", { targets, durationMs, traceId, onLost }, [])
    .catch(() => [] as number[]).then(handles => { initial = handles; update(); return handles.length; });
}

// The inline Center covers the entire WebView. DWM composes above it, so
// mirror the opacity of the wrapper, not the small lift of its contents.
function followCenterOpacity(center: HTMLElement) {
  let stopped = false, pending = false, frame = 0, last = -1;
  let until = performance.now() + 480, lastSent = -Infinity;
  const schedule = () => {
    if (!stopped && !pending && !frame) frame = requestAnimationFrame(sample);
  };
  const sample = () => {
    frame = 0;
    if (stopped || !center.isConnected) return;
    const now = performance.now();
    if (now < until && now - lastSent < 14) { schedule(); return; }
    const alpha = Number(getComputedStyle(center).opacity);
    const opacity = Number.isFinite(alpha) ? Math.round(255 * (1 - Math.min(1, Math.max(0, alpha)))) : 0;
    if (last === opacity) {
      if (now < until) schedule();
      return;
    }
    last = opacity;
    lastSent = now;
    pending = true;
    void call("dashboard_previews_clear", { suspend: true, opacity }, null).then(() => {
      pending = false;
      // Even if IPC took longer than the fade, deliver its final value.
      schedule();
    }, () => {
      pending = false;
      last = -1;
      if (performance.now() < until) schedule();
    });
  };
  // AnimatePresence toggles inert on exit and on interrupted re-entry.
  // Never poll while the menu sits open, or enqueue IPC behind a slow reply.
  const observer = new MutationObserver(() => {
    until = performance.now() + 480;
    schedule();
  });
  observer.observe(center, { attributes: true, attributeFilter: ["inert", "data-covers-background"] });
  sample();
  return () => { stopped = true; observer.disconnect(); cancelAnimationFrame(frame); };
}

/** The selected card is centred, with smaller cards to either side. */
function layout(width: number, height: number, items: readonly WindowEntry[], index: number, menu: boolean): Box[] {
  if (!width || !height) return [];
  const large = Math.min(width * (menu ? .34 : .5), (height * (menu ? .3 : .52)) * width / height);
  const gap = Math.max(18, width * .022);
  const middle = height * (menu ? .26 : .45);
  const sizes = items.map((_, i) => {
    const h = (i === index ? large : large * .8) * height / width;
    return { w: h * width / height, h };
  });
  const boxes: Box[] = sizes.map(({ w, h }) => ({ x: 0, y: middle - h / 2, w, h }));
  return centreRow(boxes, index, width, gap);
}

function centreRow(boxes: Box[], index: number, width: number, gap: number) {
  if (!boxes[index]) return boxes;
  boxes[index].x = width / 2 - boxes[index].w / 2;
  for (let i = index + 1; i < boxes.length; i++) boxes[i].x = boxes[i - 1].x + boxes[i - 1].w + gap;
  for (let i = index - 1; i >= 0; i--) boxes[i].x = boxes[i + 1].x - gap - boxes[i].w;
  return boxes;
}

/** The linked windows, unfolded under their card (which moves up, as for its options): a second,
    smaller row of the same cards, centred on the chosen one. */
function linkedLayout(width: number, height: number, count: number, index: number): Box[] {
  if (!width || !height || !count) return [];
  const tall = height * .22;
  const middle = height * .655;
  const boxes = Array.from({ length: count }, (_, i) => {
    const h = i === index ? tall : tall * .8;
    return { x: 0, y: middle - h / 2, w: h * width / height, h };
  });
  return centreRow(boxes, index, width, Math.max(18, width * .022));
}

/** Where linked windows come from and go back to: the middle of their card. */
function foldInto(card: Box): Box {
  return { x: card.x + card.w * .3, y: card.y + card.h * .3, w: card.w * .4, h: card.h * .4 };
}

/** Where an interrupted card move is at this frame. */
function framed(move: CardMove | undefined): Box | undefined {
  const progress = move?.animation?.effect?.getComputedTiming().progress;
  if (!move?.from || typeof progress !== "number") return move?.to;
  const { from, to } = move;
  return { x: from.x + (to.x - from.x) * progress, y: from.y + (to.y - from.y) * progress,
    w: from.w + (to.w - from.w) * progress, h: from.h + (to.h - from.h) * progress };
}

/** A program's icon, read once for as long as the screen is used. */
const icons = new Map<string, Promise<string | null>>();
function useWindowIcon(entry: WindowEntry | undefined, wanted: boolean) {
  const [icon, setIcon] = useState<{ key: string; image: string | null }>();
  const key = entry && !entry.home && !entry.youtube ? keyOf(entry) : "";
  useEffect(() => {
    if (!wanted || !key || !entry || !isTauri) return;
    let live = true;
    let request = icons.get(key);
    if (!request) {
      request = invoke<string | null>("dashboard_window_icon", { handle: entry.handle, pid: entry.pid }).catch(() => null);
      icons.set(key, request);
    }
    void request.then(image => { if (live) setIcon({ key, image }); });
    return () => { live = false; };
    // The entry is named by its key.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, wanted]);
  return icon?.key === key ? icon.image : null;
}

function WindowArt({ entry, near }: { entry: WindowEntry; near: boolean }) {
  const art = useStore(s => entry.youtube ? s.games.find(g => g.site === "youtube.com")?.art :
    entry.gameId ? s.games.find(g => g.id === entry.gameId)?.art : undefined);
  const icon = useWindowIcon(entry, near);
  const fallback = icon ? <img src={icon} alt="" className="window-card-icon" /> :
    <span aria-hidden="true" className="window-card-monogram">{Array.from(entry.title.trim())[0]?.toLocaleUpperCase() || "◻"}</span>;
  return <span className="window-card-art" style={{"--window-hue":placeholderHue(entry.title)} as CSSProperties}>
    {art && near ? <Img srcs={[...art.hero,...art.cover,...art.icon]} className="window-card-image" fallback={fallback} /> : fallback}
  </span>;
}

/* The window manager (Home held). Every game and app that is open is a card with its live
   picture; the pictures are drawn by Windows above this screen (window_previews.rs), so nothing
   of the interface may sit on a card's area: focus, title and options are drawn around it.
   `ready` turns true once Aster is in front: from then on the previews are laid out, starting
   from the picture of what was in front, which shrinks into its card. */
type DashboardProps = { dismiss: (toAster?: boolean) => void; ready?: boolean; image?: string; fromAster?: boolean; trace?: DashboardTrace; covered?: boolean;
    panelClosing?: boolean; returnAfterPanel?: boolean; onPanelReturnDone?: () => void;
    onAsterPreview?: (frame: AsterDashboardFrame | null) => void;
    onYouTubePreview?: (frame: AsterDashboardFrame | null) => void };

export function WindowDashboard(props: DashboardProps) {
  // AnimatePresence can re-use the outer component during its exit. A new
  // opening must never inherit the old handles, selection or exit flag.
  return <DashboardVisit key={props.trace?.id} {...props} />;
}

function DashboardVisit({ dismiss, ready = true, image, fromAster = false, trace, onAsterPreview, onYouTubePreview, covered = false,
  panelClosing = false, returnAfterPanel = false, onPanelReturnDone }: DashboardProps) {
  const youtubeOpen = useStore(state => state.youtubeSiteOpen);
  const youtubeBackground = useStore(state => state.youtubeSiteBackground);
  const [items, setItems] = useState<WindowEntry[]>();
  const [selection, select] = useState(() => fromAster && youtubeOpen && !youtubeBackground
    ? { key: keyOf(YOUTUBE), index: 1 } : { key: "", index: 0 });
  const [error, setError] = useState("");
  const [revision, refresh] = useState(0);
  const [size, setSize] = useState({ width: 0, height: 0, scale: window.devicePixelRatio || 1 });
  const [menu, setMenu] = useState<{ row: number } | null>(null);
  // Andrea, 21 Dec: Down on a card with more windows unfolds them under it; Up folds them back.
  // `folding` keeps them drawn while they shrink back into their card.
  const [unfold, setUnfold] = useState<{ key: string; row: number; folding?: boolean } | null>(null);
  const [monitorOpen, setMonitor] = useState(false);
  // The Control Center opened over this screen (Home) hides it as the system monitor does: Windows draws
  // the live previews above every page, so they leave while it is on top, and its input is the center's.
  const present = useIsPresent();
  const monitor = monitorOpen || covered;
  const [powerAction, setPowerAction] = useState<SystemPowerAction>();
  const [powerShowing, setPowerShowing] = useState(false);
  // Andrea, 14 Dec: Back (or the touchpad) asks whether to turn the controller off.
  const [padOff, setPadOff] = useState<number | null>(null);
  const [canPadOff, setCanPadOff] = useState<number | null>(null);
  useEffect(() => {
    // Freeze the identity while the confirmation is open. The native side
    // verifies that exact physical instance again before acting.
    if (!isTauri || padOff || monitor || !present) return;
    let live = true;
    let timer: number | undefined;
    const refresh = async () => {
      const current = await invoke<number | null>("pad_can_power_off").catch(() => null);
      if (!live) return;
      setCanPadOff(current);
      timer = window.setTimeout(refresh, 800);
    };
    void refresh();
    return () => { live = false; window.clearTimeout(timer); };
  }, [padOff, monitor, present]);
  const canQuit = useRuntimeMode((state) => canQuitAster(state.mode));
  const activePowerAction = powerAction === "quit" && !canQuit ? undefined : powerAction;
  useEffect(() => {
    if (powerAction && !activePowerAction) setPowerAction(undefined);
  }, [powerAction, activePowerAction]);
  const [live, setLive] = useState<ReadonlySet<number>>(new Set());
  const stage = useRef<HTMLElement>(null);
  const busy = useRef(false);
  const leaving = useRef(false);
  const resizedOnExit = useRef<typeof size | null>(null);
  const [expanding, setExpanding] = useState(false);
  const [picking, setPicking] = useState("");
  const recordedList = useRef(false);
  const recordedFrame = useRef(false);
  const reduced = useReducedMotion();
  const hasAsterPreview = !!onAsterPreview;
  const previewCallback = useRef(onAsterPreview);
  previewCallback.current = onAsterPreview;
  const [asterFull, setAsterFull] = useState(Boolean(fromAster && selection.key !== "youtube" && (image || hasAsterPreview) && !reduced));
  const [opening, setOpening] = useState(!reduced);
  const [firstLayout, setFirstLayout] = useState(fromAster);
  const visible = useMemo(() => [HOME, ...(youtubeOpen ? [YOUTUBE] : []), ...(items ?? [])], [items, youtubeOpen]);
  // The very first layout must already be centred on the foreground window.
  // A provisional layout centred on Home would send every thumbnail flying.
  const awaitingList = !fromAster && !items && !error;
  const found = !fromAster && !selection.key ? visible.findIndex(w => w.current) : visible.findIndex(w => keyOf(w) === selection.key);
  const index = found >= 0 ? found : Math.max(0, Math.min(selection.index, visible.length - 1));
  const current = visible[index];
  const currentKey = keyOf(current);
  const game = useStore(s => current.gameId ? s.games.find(g => g.id === current.gameId) : undefined);
  const profiles = useStore(s => game?.emulationProfileId ? s.settings?.aster?.emulatorProfiles : undefined);
  const retroArch = retroArchWindowLabel(current, game, profiles);
  const icon = useWindowIcon(current, true);
  const accent = useInterfaceAccent();
  const parentIndex = unfold ? visible.findIndex(w => keyOf(w) === unfold.key) : -1;
  const parent = parentIndex >= 0 ? visible[parentIndex] : undefined;
  const linkedRow = useMemo<WindowEntry[]>(() => parent?.linked?.map(w => ({ ...w, gameId: parent.gameId, linkedTo: keyOf(parent) })) ?? [],
    [parent]);
  // The row is chosen from only while its card is the selected one and it is not folding away.
  const unfolded = !!unfold && !unfold.folding && parentIndex === index && linkedRow.length > 0;
  const linkedIndex = unfolded ? Math.min(unfold.row, linkedRow.length - 1) : -1;
  const chosenLinked = unfolded ? linkedRow[linkedIndex] : undefined;
  const boxes = useMemo(() => awaitingList ? [] : layout(size.width, size.height, visible, index, !!menu || unfolded),
    [awaitingList, size.width, size.height, visible, index, menu, unfolded]);
  const parentBox = boxes[parentIndex];
  const linkedBoxes = useMemo(() => !parentBox ? [] : unfolded
    ? linkedLayout(size.width, size.height, linkedRow.length, linkedIndex)
    : linkedRow.map(() => foldInto(parentBox)), [parentBox, unfolded, size.width, size.height, linkedRow, linkedIndex]);
  // Windows draws DWM previews above the WebView, independent of CSS stacking.
  // Submit only the shrinking preview first. Selecting a neighbour or opening
  // options immediately restores the ordinary interactive layout.
  const entering = opening && !reduced && !menu && !monitor && !powerShowing &&
    (fromAster ? current.home && Boolean(image || hasAsterPreview) : current.current === true);
  const home = asterFull ? { x: 0, y: 0, w: size.width, h: size.height } : boxes[0];
  // Keep the live scene moving with its card when the carousel takes it offscreen or covers it.
  const previewFrame = hasAsterPreview && ready && home && home.w > 0 && home.h > 0 ? home : undefined;
  // The options open under the card, as for every other window, so Aster's own picture stays
  // (Andrea, 9 Dec: Start must not swap it for the logo).
  // Home is a DOM layer below the Center, unlike native thumbnails.
  const showAsterPreview = !!(previewFrame && !monitorOpen && !powerShowing && (!entering || current.home || asterFull)
    && (!expanding || asterFull) && (!picking || picking === keyOf(HOME)));
  const previewX = previewFrame?.x ?? 0;
  const previewY = previewFrame?.y ?? 0;
  const previewW = previewFrame?.w ?? 0;
  const previewH = previewFrame?.h ?? 0;
  const youtubeIndex = visible.findIndex(entry => entry.youtube);
  const youtubeFrame = ready && present && !expanding && !monitor && !menu && !powerShowing && (!entering || current.youtube) && youtubeIndex >= 0 &&
    Math.abs(youtubeIndex - index) <= LIVE_REACH ? boxes[youtubeIndex] : undefined;

  useLayoutEffect(() => {
    if (!hasAsterPreview) return;
    const bounds = stage.current?.getBoundingClientRect();
    previewCallback.current?.(previewW > 0 && previewH > 0 && bounds ? {
      left: bounds.left + previewX, top: bounds.top + previewY, width: previewW, height: previewH, visible: showAsterPreview,
    } : null);
  }, [hasAsterPreview, showAsterPreview, previewX, previewY, previewW, previewH]);
  useLayoutEffect(() => () => previewCallback.current?.(null), []);
  useLayoutEffect(() => {
    if (!onYouTubePreview) return;
    const bounds = stage.current?.getBoundingClientRect();
    const frame = youtubeFrame;
    if (!bounds || !frame || frame.w <= 0 || frame.h <= 0 || frame.x + frame.w <= 0 || frame.x >= size.width) {
      onYouTubePreview(null);
      return;
    }
    onYouTubePreview({ left: bounds.left + frame.x, top: bounds.top + frame.y, width: frame.w, height: frame.h, visible: true });
  }, [onYouTubePreview, youtubeFrame, size.width]);
  useLayoutEffect(() => () => onYouTubePreview?.(null), [onYouTubePreview]);

  useEffect(() => {
    let alive = true;
    let timer: number;
    async function poll() {
      try {
        const windows = await call<WindowEntry[]>("dashboard_windows", { traceId: recordedList.current ? undefined : trace?.id }, sample);
        if (!alive) return;
        if (!recordedList.current) {
          recordedList.current = true;
          logDashboard(trace, "windows-received", `count=${windows.length}`);
        }
        setItems(previous => {
          const remaining = new Map(windows.map(w => [keyOf(w),w]));
          const stable: WindowEntry[] = [];
          for (const old of previous ?? []) {
            const match = remaining.get(keyOf(old));
            if (match) { stable.push(match); remaining.delete(keyOf(old)); }
          }
          return [...stable,...remaining.values()];
        });
      } catch (cause) { if (alive) setError(errorText(cause)); }
      if (alive) timer = window.setTimeout(poll, 1200);
    }
    void poll();
    return () => { alive = false; window.clearTimeout(timer); };
  }, [revision, trace]);

  // Start counting after the first native placement, or the frame where the
  // Aster scene starts shrinking. The timer never gates input or dismissal.
  useEffect(() => {
    if (!opening || awaitingList || !ready || !present || !size.width) return;
    if (!entering) return setOpening(false);
    if (!firstLayout || asterFull) return;
    const timer = window.setTimeout(() => setOpening(false), MOVE_MS);
    return () => window.clearTimeout(timer);
  }, [opening, awaitingList, ready, present, size.width, entering, firstLayout, asterFull]);

  useLayoutEffect(() => {
    const node = stage.current;
    if (!node) return;
    let measured: typeof size | undefined;
    const measure = () => {
      const next = { width: node.clientWidth, height: node.clientHeight, scale: window.devicePixelRatio || 1 };
      if (measured && measured.width === next.width && measured.height === next.height && measured.scale === next.scale) return;
      // While expanding, no new layout is requested. Cancel the old destination
      // immediately if the display changes so returning to the game never waits for it.
      if (measured && leaving.current) {
        resizedOnExit.current = next;
        setLive(new Set());
        void call("dashboard_previews_clear", {}, null).catch(() => {});
      }
      measured = next;
      setSize(next);
    };
    // At 1080p and 4K the zoomed page may be the same CSS size, so ResizeObserver
    // alone misses changes to the physical rectangles used by DWM.
    let ratio: MediaQueryList;
    const watchScale = () => {
      measure();
      ratio = window.matchMedia(`(resolution: ${window.devicePixelRatio || 1}dppx)`);
      ratio.addEventListener("change", watchScale, { once: true });
    };
    watchScale();
    const resize = new ResizeObserver(measure);
    resize.observe(node);
    return () => { resize.disconnect(); ratio.removeEventListener("change", watchScale); };
  }, []);

  useEffect(() => {
    if (!asterFull || !ready || !size.width || expanding) return;
    let second = 0;
    const first = requestAnimationFrame(() => { second = requestAnimationFrame(() => setAsterFull(false)); });
    return () => { cancelAnimationFrame(first); cancelAnimationFrame(second); };
  }, [asterFull, ready, size.width, expanding]);

  useEffect(() => {
    if (!ready || !present || !size.width || asterFull || recordedFrame.current) return;
    let second = 0;
    const first = requestAnimationFrame(() => { second = requestAnimationFrame(() => {
      recordedFrame.current = true;
      logDashboard(trace, "visible-frame");
    }); });
    return () => { cancelAnimationFrame(first); cancelAnimationFrame(second); };
  }, [ready, present, size.width, asterFull, trace]);

  useLayoutEffect(() => {
    if (awaitingList || !boxes.length) return;
    if (selection.key !== currentKey || selection.index !== index) select({ key: currentKey, index });
    if (menu || monitor || powerShowing || covered) return;
    const focusKey = chosenLinked ? keyOf(chosenLinked) : currentKey;
    stage.current?.querySelector<HTMLButtonElement>('[data-window-key="' + focusKey + '"]')?.focus({preventScroll:true});
  }, [awaitingList, Boolean(boxes.length), currentKey, index, selection.key, selection.index, menu, monitor, powerShowing, covered,
    chosenLinked && keyOf(chosenLinked)]);

  // A linked row whose card is no longer the selected one, or whose windows have all closed, folds
  // back; once folded it is gone.
  useEffect(() => {
    if (!unfold) return;
    if (!unfold.folding) {
      if (parentIndex !== index || !linkedRow.length) setUnfold({ ...unfold, folding: true });
      return;
    }
    const timer = window.setTimeout(() => setUnfold(now => now === unfold ? null : now), reduced || !linkedRow.length ? 0 : MOVE_MS);
    return () => window.clearTimeout(timer);
  }, [unfold, parentIndex, index, linkedRow.length, reduced]);
  const fold = () => {
    setMenu(null);
    setUnfold(now => now && !now.folding ? { ...now, folding: true } : now);
  };

  // CSS shortens reversed transitions per property. Instead use one transform
  // per card, starting from the actual interrupted picture at this frame.
  const moves = useRef(new Map<string, CardMove>());
  const sceneMove = useRef<Animation | undefined>(undefined);
  const viewport = useRef("");
  const geometry = [...boxes.map((box, i) => [keyOf(visible[i]), box.x, box.y, box.w, box.h].join(":")),
    ...linkedBoxes.map((box, i) => [keyOf(linkedRow[i]), box.x, box.y, box.w, box.h].join(":"))].join("|");
  useLayoutEffect(() => {
    const node = stage.current;
    if (!node || !ready || !present || !boxes.length) return;
    const origin = node.getBoundingClientRect();
    const screen = [size.width, size.height, size.scale].join(":");
    const resized = !!viewport.current && viewport.current !== screen;
    viewport.current = screen;
    const tick = document.timeline.currentTime;
    // DWM compares the timestamp with the Windows wall clock. Re-anchor
    // this frame after sleep or clock corrections instead of using page load.
    const now = performance.now();
    const originMs = performance.timeOrigin;
    // Compare whole milliseconds so Date.now() cannot discard the frame fraction.
    const drift = Date.now() - Math.floor(originMs + now);
    const startedMs = originMs + (typeof tick === "number" ? tick : now) + (Math.abs(drift) > 4 ? drift : 0);
    const cards = new Map(Array.from(node.querySelectorAll<HTMLElement>("[data-window-key]"),
      el => [el.dataset.windowKey, el] as const));
    const next = new Map<string, CardMove>();
    for (const [i, entry] of visible.entries()) {
      const key = keyOf(entry), card = cards.get(key);
      if (!card) continue;
      const to = entry.home && home ? home : boxes[i];
      // React has already applied the new layout. Read the old animation timeline
      // instead of combining its transform with the new left, top and size.
      const from = framed(moves.current.get(key)) ?? (!fromAster && entering && entry.current && !entry.minimized
        ? { x: 0, y: 0, w: size.width, h: size.height } : undefined);
      next.set(key, { to, from: !reduced && !resized ? from : undefined });
    }
    // Linked windows grow out of the middle of their card the first time they are drawn.
    for (const [i, entry] of linkedRow.entries()) {
      const key = keyOf(entry), to = linkedBoxes[i];
      if (!cards.get(key) || !to) continue;
      const from = framed(moves.current.get(key)) ?? (parentBox && foldInto(parentBox));
      next.set(key, { to, from: !reduced && !resized ? from : undefined });
    }
    // Sample every interrupted timeline before changing any animation.
    for (const move of moves.current.values()) move.animation?.cancel();
    sceneMove.current?.cancel();
    for (const [key, move] of next) {
      const { from, to } = move;
      if (!from || (from.x === to.x && from.y === to.y && from.w === to.w && from.h === to.h) ||
        (from.x >= size.width && to.x >= size.width) || (from.x + from.w <= 0 && to.x + to.w <= 0)) continue;
      const animate = (element: HTMLElement, start: string, end: string) => {
        const animation = element.animate([{ transform: start }, { transform: end }], { duration: MOVE_MS, easing: MOVE_EASING });
        if (typeof tick === "number") animation.startTime = tick;
        return animation;
      };
      move.startedMs = startedMs;
      move.animation = animate(cards.get(key)!, `translate(${from.x - to.x}px,${from.y - to.y}px) scale(${from.w / to.w},${from.h / to.h})`, "none");
      if (key === "aster" && hasAsterPreview) {
        const scene = node.closest(".app")?.querySelector<HTMLElement>(".aster-scene");
        const transform = (box: Box) => `translate(${origin.left + box.x}px,${origin.top + box.y}px) scale(${box.w / window.innerWidth},${box.h / window.innerHeight})`;
        if (scene) sceneMove.current = animate(scene, transform(from), transform(to));
      }
    }
    moves.current = next;
    // geometry includes card order, options, selection and the stage dimensions.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [geometry, ready, present, asterFull, reduced, size.scale, hasAsterPreview]);
  useLayoutEffect(() => () => { sceneMove.current?.cancel(); }, []);

  // The live previews follow the cards: same places, same duration, same curve. Nothing of the
  // interface can be drawn above them, so they leave while the system monitor is shown.
  const obscured = monitor || powerShowing;
  const placed = obscured ? "" : visible.map((w, i) => !w.home && !w.youtube && (!entering || i === index) && Math.abs(i - index) <= LIVE_REACH && !w.minimized && boxes[i]
    ? [w.handle, ...Object.values(boxes[i])].join(":") : "")
    // Folding linked windows fade out on their way back into the card.
    .concat(linkedRow.map((w, i) => !w.minimized && linkedBoxes[i] ? [w.handle, ...Object.values(linkedBoxes[i]), unfolded ? 1 : 0].join(":") : ""))
    .filter(Boolean).join("|");
  const request = useRef(0);
  const previewReply = useRef<Promise<void> | null>(null);
  const panelResume = useRef(false);
  const [openingRetry, setOpeningRetry] = useState<WindowEntry>();
  const retryCenter = useRef<WindowEntry | undefined>(undefined);
  useLayoutEffect(() => {
    retryCenter.current = entering && !fromAster && present && ready && current.gameId && current.created
      ? current : undefined;
  });
  useLayoutEffect(() => {
    if (obscured) {
      request.current++;
      panelResume.current = covered && !monitorOpen && !powerShowing && present && ready;
      const suspend = panelResume.current && !busy.current && !leaving.current && !clicked.current && !picking && !expanding;
      if (!panelResume.current) setLive(new Set());
      const center = suspend && stage.current?.ownerDocument?.querySelector<HTMLElement>(".cc-wrap.cc-fullscreen.is-open");
      if (center && isTauri) return followCenterOpacity(center);
      void call("dashboard_previews_clear", suspend ? { suspend: true } : {}, null).catch(() => {});
      return;
    }
    if (!ready || !items || !boxes.length || !present || leaving.current) return;
    const origin = stage.current?.getBoundingClientRect();
    const scale = size.scale;
    const physical = ({ x, y, w, h }: Box) => ({ x: (x + (origin?.left ?? 0)) * scale, y: (y + (origin?.top ?? 0)) * scale, w: w * scale, h: h * scale });
    const targets = placed ? placed.split("|").map(entry => {
      const [handle, x, y, w, h, opacity] = entry.split(":").map(Number);
      const card = visible.find(item => item.handle === handle) ?? linkedRow.find(item => item.handle === handle);
      const move = card && moves.current.get(keyOf(card));
      return { handle, ...physical({ x, y, w, h }), ...(opacity === 0 ? { opacity } : {}),
        ...(move?.from && move.startedMs && move.animation?.playState === "running" ? { from: physical(move.from), startedMs: move.startedMs } : {}) };
    }) : [];
    const version = ++request.current;
    const sameCenter = (entry?: WindowEntry) => !!entry && entry.handle === current.handle && entry.pid === current.pid
      && entry.created === current.created && entry.gameId === current.gameId && entry.current === true;
    const retry = version === 2 && sameCenter(openingRetry) && entering && targets.length === 1 && targets[0].handle === current.handle;
    const valid = () => version === request.current && !leaving.current && !busy.current && stage.current?.isConnected
      && sameCenter(retryCenter.current);
    const duration = reduced || panelResume.current || (retry && !targets[0].from) ? 0 : MOVE_MS;
    previewReply.current = showPreviews(targets, duration, version === 1 ? trace?.id : undefined, handles => {
      if (version === request.current) {
        panelResume.current = false;
        setLive(handles);
      }
    }).then(async count => {
      if (version === 1) logDashboard(trace, "previews-registered", `count=${count} targets=${targets.length} minimized=${!!current.minimized}`);
      if (retry && valid()) logDashboard(trace, "preview-retry", `count=${count}`);
      // The list can predate the asynchronous restore behind the dashboard.
      // Recheck only the original game. Reuse the normal layout and its animation
      // clock, never replay the move or replace a newer selection with this list.
      if (version === 1 && !count && valid()) {
        await new Promise<void>(resolve => window.setTimeout(resolve, 64));
        if (valid()) {
          const windows = await call<WindowEntry[]>("dashboard_windows", {}, []).catch((): WindowEntry[] => []);
          if (valid() && windows.some(w => sameCenter(w) && !w.minimized)) {
            setItems(items => items?.map(w => sameCenter(w) && w.minimized ? { ...w, minimized: false } : w));
            setOpeningRetry(current);
            return;
          }
        }
      }
      if (version === request.current && !fromAster) {
        setFirstLayout(true);
        if (!count) setOpening(false);
      }
    });
    // `current` is named by `placed` (the cards move when it changes).
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [placed, ready, present, reduced, Boolean(items), Boolean(boxes.length), trace, size.scale, obscured, revision, fromAster, openingRetry,
    covered, monitorOpen, powerShowing, obscured && !!picking, obscured && expanding]);
  // Leaving without choosing a window: the previews fade with the screen.
  useEffect(() => {
    if (present) return;
    request.current++;
    if (!leaving.current) void call("dashboard_previews", { targets: [], durationMs: reduced ? 0 : 200 }, []).catch(() => {});
  }, [present, reduced]);
  useLayoutEffect(() => () => { request.current++; void call("dashboard_previews_clear", {}, null).catch(() => {}); }, []);

  function move(step: number) {
    const to = visible[index + step];
    if (!to) return "edge" as const;
    select({key:keyOf(to), index:index + step});
  }

  async function guarded(work: () => Promise<void>) {
    if (busy.current) return;
    busy.current = true;
    setError("");
    try { await work(); }
    catch (cause) {
      if (leaving.current) refresh(current => current + 1);
      leaving.current = false; setPicking(""); setExpanding(false); setAsterFull(false); setError(errorText(cause));
    }
    finally { busy.current = false; refresh(n => n + 1); }
  }
  const action = (entry: WindowEntry, name: "focus" | "close" | "close-window", hold = false) =>
    call<boolean>("dashboard_action", { handle: entry.handle, pid: entry.pid, created: entry.created ?? "", action: name, hold }, true);

  // Windows places live thumbnails above the page. Fade them in their own
  // slots first, together with the surrounding controls, before growing a card.
  function fadeNeighbours(entry?: WindowEntry) {
    resizedOnExit.current = null;
    leaving.current = true;
    const version = ++request.current;
    setPicking(entry ? keyOf(entry) : "none");
    const durationMs = reduced ? 0 : EXIT_FADE_MS;
    const target = entry && !entry.minimized ? previewTarget(entry) : undefined;
    // The game can minimize when it loses focus while the side cards are
    // fading. Don't wait for a failed expansion to reveal the backup artwork.
    const lost = new Set<number>();
    const onLost = isTauri && target ? new Channel<number[]>(handles => {
      if (request.current !== version || !leaving.current) return;
      for (const handle of handles) lost.add(handle);
      if (lost.has(target.handle)) setLive(new Set());
    }) : undefined;
    const fade = call<number[]>("dashboard_previews", {
      targets: target ? [target] : [], durationMs, fadeNeighbours: true, onLost,
    }, []).catch((): number[] => []).then(handles => {
      if (target && request.current === version && !handles.includes(target.handle)) setLive(new Set());
      return handles;
    });
    // The animation runs in parallel with focus acquisition. No delay is
    // added after the window has been restored by Windows.
    return Promise.all([fade, durationMs ? new Promise(resolve => window.setTimeout(resolve, durationMs)) : undefined])
      .then(([handles]) => [handles.filter(handle => !lost.has(handle))]);
  }

  function previewTarget(entry: WindowEntry) {
    const box = entry.linkedTo ? linkedBoxes[linkedRow.findIndex(w => keyOf(w) === keyOf(entry))]
      : boxes[visible.findIndex(w => keyOf(w) === keyOf(entry))];
    const origin = stage.current?.getBoundingClientRect();
    if (!origin || !box || entry.home || entry.youtube || box.x + box.w <= 0 || box.x >= size.width) return;
    const physical = (at: Box) => ({ x: (origin.left + at.x) * size.scale, y: (origin.top + at.y) * size.scale,
      w: at.w * size.scale, h: at.h * size.scale });
    const move = moves.current.get(keyOf(entry));
    return { handle: entry.handle, ...physical(box),
      ...(move?.from && move.startedMs && move.animation?.playState === "running" ? { from: physical(move.from), startedMs: move.startedMs } : {}) };
  }

  // A display switch during the neighbour fade invalidates the old physical
  // coordinates. Only the original, centred window can use the new layout.
  const returnTarget = useRef<(entry: WindowEntry) => (Box & { handle: number }) | undefined>(() => undefined);
  useLayoutEffect(() => {
    returnTarget.current = entry => {
      const node = stage.current;
      if (!node?.isConnected || !present || !ready || obscured || !leaving.current ||
        resizedOnExit.current !== size || node.clientWidth !== size.width || node.clientHeight !== size.height ||
        (window.devicePixelRatio || 1) !== size.scale || !size.width || !size.height ||
        !entry.current || !current?.current || !entry.created || currentKey !== keyOf(entry) ||
        current.handle !== entry.handle || current.pid !== entry.pid || current.created !== entry.created) return;
      const target = previewTarget(current);
      if (!target) return;
      const { handle, x, y, w, h } = target;
      return { handle, x, y, w, h };
    };
  });

  function startExit() {
    setPicking("");
    setAsterFull(false);
    setExpanding(true);
  }

  async function expandAster() {
    await fadeNeighbours(HOME);
    if (!stage.current?.isConnected) return;
    // A native thumbnail cannot be occluded by Aster's expanding DOM card.
    void call("dashboard_previews_clear", {}, null).catch(() => {});
    if (!image && !hasAsterPreview) return;
    startExit();
    setAsterFull(true);
    if (!reduced) await new Promise(resolve => window.setTimeout(resolve, MOVE_MS));
  }

  /** Back to Aster itself, leaving every window open behind it. */
  const toAster = (after?: () => void, showYouTube = false) => guarded(async () => {
    await expandAster();
    if (!stage.current?.isConnected) return;
    await restoreGuide(false);
    if (!stage.current?.isConnected) return;
    if (useStore.getState().youtubeSiteOpen) useStore.setState({ youtubeSiteBackground: !showYouTube });
    dismiss(true);
    after?.();
  });

  // The list is polled. A window can minimize or lose its thumbnail at
  // any point after the poll. Use the actual layout reply and at most one
  // fresh registration, after Windows has restored and identified it.
  async function expandWindow(entry: WindowEntry, focused: boolean, handles: number[]) {
    const expand = () => call("dashboard_preview_expand", { handle: entry.handle, durationMs: reduced ? 0 : MOVE_MS }, false).catch(() => false);
    const liveNow = !resizedOnExit.current && handles.includes(entry.handle);
    let expanded = false;
    // The chosen card stays underneath the native thumbnail during the
    // hand-off. A rejected expansion must not uncover an empty stage.
    if (liveNow) expanded = await expand();
    if (!expanded && stage.current?.isConnected) {
      setLive(previous => {
        if (!previous.has(entry.handle)) return previous;
        const remaining = new Set(previous);
        remaining.delete(entry.handle);
        return remaining;
      });
    }
    // Only recover a resize observed before the first expansion. A resize
    // during an expansion cancels it, including while awaiting native IPC.
    const resized = resizedOnExit.current;
    const target = expanded || !stage.current?.isConnected ? undefined
      : !resized ? previewTarget(entry)
      : !focused && !liveNow ? returnTarget.current(entry) : undefined;
    const validLayout = () => {
      if (!stage.current?.isConnected || resizedOnExit.current !== resized) return false;
      if (!resized) return true;
      const latest = returnTarget.current(entry);
      return !!target && !!latest && latest.x === target.x && latest.y === target.y &&
        latest.w === target.w && latest.h === target.h;
    };
    if (target) {
      // An exclusive game may have minimised itself during the lateral fade.
      // A previous focus success alone cannot establish that it is still visible.
      const restored = await call<boolean>("dashboard_action", { handle: entry.handle, pid: entry.pid, created: entry.created ?? "",
        action: "focus", hold: true, onlyIfMinimized: focused }, true).catch(() => false);
      if (restored && validLayout()) {
        const retry = await call<number[]>("dashboard_previews", { targets: [target], durationMs: 0 }, []).catch((): number[] => []);
        if (retry.includes(entry.handle) && validLayout()) expanded = await expand();
      }
    }
    if (expanded && stage.current?.isConnected) startExit();
    logDashboard(trace, "expand", "source=" + (focused ? "selection" : "return") + " minimized=" + !!entry.minimized +
      " live=" + liveNow + " retry=" + !!target + " completed=" + expanded);
  }

  /** The card's picture grows until it fills the screen, then the real window takes its place. */
  const switchTo = (entry: WindowEntry) => entry.home || entry.youtube ? toAster(undefined, !!entry.youtube) : guarded(async () => {
    // Andrea, 14 Dec: a window Windows will not bring forward must not grow as if it were opening. The window
    // is asked for first, with Aster still above it; only an accepted one grows to fill the screen.
    const [accepted, [handles]] = await Promise.all([action(entry, "focus", true), fadeNeighbours(entry)]);
    if (!accepted) {
      leaving.current = false;
      setPicking("");
      setError(t("Window unavailable"));
      return;
    }
    if (!stage.current?.isConnected) return;
    await expandWindow(entry, true, handles);
    // The chosen window can close or lose focus while its preview expands. Keep
    // the original guide session for B and let guarded refresh the cards.
    if (!stage.current?.isConnected) return;
    const released = await call<boolean>("dashboard_release",
      { handle: entry.handle, pid: entry.pid, created: entry.created ?? "" }, true).catch(() => false);
    if (!stage.current?.isConnected) return;
    if (!released) {
      leaving.current = false;
      setExpanding(false);
      setAsterFull(false);
      setError(t("Window unavailable"));
      if (stage.current?.isConnected) await call("guide_show_main", {}, null).catch(() => {});
      return;
    }
    await restoreGuide(false);
    if (!stage.current?.isConnected) return;
    if (useStore.getState().youtubeSiteOpen) useStore.setState({ youtubeSiteBackground: true });
    dismiss();
  });

  /** Closing ends the program at once, as a console closes a game. */
  const close = (entry: WindowEntry) => guarded(async () => {
    setMenu(null);
    if (entry.youtube) return closeYouTubeSite();
    if (!await action(entry, "close")) setError(t("Window unavailable"));
  });

  /** A linked window is only asked to close, as its own close button would: the program stays. */
  const closeWindow = (entry: WindowEntry) => guarded(async () => {
    setMenu(null);
    if (!await action(entry, "close-window")) setError(t("Window unavailable"));
  });

  /** B, or Home held again: back to what was in front when the screen opened. */
  const leave = () => guarded(async () => {
    const origin = fromAster ? undefined : visible.find(w => w.current);
    if (fromAster) await expandAster();
    else {
      const [handles] = await fadeNeighbours(origin);
      if (!stage.current?.isConnected) return;
      if (origin) await expandWindow(origin, false, handles);
    }
    if (!stage.current?.isConnected) return;
    const restored = await restoreGuide().catch(cause => {
      if (cause === "dashboard-recalled") return null;
      throw cause;
    });
    if (!stage.current?.isConnected) return;
    if (restored) return dismiss(fromAster);
    leaving.current = false;
    setPicking("");
    setExpanding(false);
    setAsterFull(false);
    refresh(current => current + 1);
    if (restored === false) setError(t("Could not return to the game"));
  });
  const leaveNow = useRef(leave);
  leaveNow.current = leave;
  // A press on the way out belongs to the dashboard. Remember only the
  // first explicit choice, never apply it to a replacement card.
  const pendingChoice = useRef<{ key: string } | "back" | null>(null);
  const switchNow = useRef(switchTo);
  switchNow.current = switchTo;
  // The left button chooses a window in one click. Keep the existing carousel
  // and its DWM clock in charge until the chosen card has reached the centre.
  const clicked = useRef<WindowEntry | null>(null);
  const pressedCard = useRef<WindowEntry | null>(null);
  function chooseCard(entry: WindowEntry, position: number, pointer: boolean) {
    const pressed = pressedCard.current;
    pressedCard.current = null;
    if (pointer && pressed && (keyOf(pressed) !== keyOf(entry) || pressed.handle !== entry.handle)) return;
    if (!present || !ready || obscured || panelClosing || returnAfterPanel || busy.current || leaving.current) return;
    if (position === index && !menu && moves.current.get(keyOf(entry))?.animation?.playState !== "running") {
      clicked.current = null;
      void switchTo(entry);
      return;
    }
    clicked.current = entry;
    setMenu(null);
    setOpening(false);
    select({ key: keyOf(entry), index: position });
  }
  useLayoutEffect(() => {
    const choice = clicked.current;
    if (!choice) return;
    // A poll can replace a modal by another HWND under the same owner key.
    // Never use a fallback index, even if it is still under the pointer.
    if (!present || !ready || obscured || menu || panelClosing || returnAfterPanel || busy.current || leaving.current ||
        keyOf(choice) !== currentKey || choice.handle !== current.handle || choice.pid !== current.pid ||
        choice.created !== current.created || !boxes[index]) {
      clicked.current = null;
      return;
    }
    const animation = moves.current.get(currentKey)?.animation;
    const version = request.current;
    let cancelled = false;
    void Promise.all([animation?.finished, previewReply.current]).then(() => {
      if (cancelled || clicked.current !== choice) return;
      clicked.current = null;
      if (version === request.current && stage.current?.isConnected && !busy.current && !leaving.current) {
        void switchNow.current(current);
      }
    }, () => {
      if (!cancelled && clicked.current === choice) clicked.current = null;
    });
    // Retarget a move on resize, or abandon it if another choice takes over.
    return () => { cancelled = true; };
  });
  useInput((action, repeat) => {
    if (!repeat && !pendingChoice.current && !busy.current && !menu) {
      if (action === "a") pendingChoice.current = { key: currentKey };
      if (action === "b") pendingChoice.current = "back";
    }
    return "silent";
  }, CENTER_PRIORITY + 4, present && panelClosing);
  useLayoutEffect(() => {
    if (covered && !panelClosing) pendingChoice.current = null;
  }, [covered, panelClosing]);
  // A long Home over the Center returns to the original screen even if a
  // monitor or confirmation was open. Dismiss it without executing its action.
  useLayoutEffect(() => {
    if (!returnAfterPanel) return;
    setMonitor(false);
    setMenu(null);
    setPowerAction(undefined);
    setPadOff(null);
  }, [returnAfterPanel]);
  const returning = useRef(false);
  const returnDone = useRef(onPanelReturnDone);
  returnDone.current = onPanelReturnDone;
  useEffect(() => {
    const choice = pendingChoice.current;
    if (!returnAfterPanel && !choice) { returning.current = false; return; }
    if (!ready || !present || obscured || awaitingList || !boxes.length || (!items && !error) || returning.current) return;
    let cancelled = false;
    // Wait for the new native layout requested once the panel is gone. A
    // missing preview or failed IPC also settles the promise and allows B.
    void Promise.resolve(previewReply.current).then(() => {
      if (cancelled || returning.current || busy.current || leaving.current) return;
      pendingChoice.current = null;
      if (!returnAfterPanel && choice && choice !== "back") {
        if (choice.key === currentKey) void switchNow.current(current);
        return;
      }
      returning.current = true;
      void leaveNow.current().finally(() => returnDone.current?.());
    });
    return () => { cancelled = true; };
  }, [returnAfterPanel, currentKey, current, ready, present, obscured, awaitingList, boxes.length, items, error, placed, revision, size.scale]);
  useEffect(() => {
    const again = () => {
      if (panelClosing) pendingChoice.current = "back";
      else if (!covered) void leaveNow.current();
    };
    window.addEventListener("aster-dashboard-leave", again);
    return () => window.removeEventListener("aster-dashboard-leave", again);
  }, [covered, panelClosing]);

  const hasLinked = !!current?.linked?.length && !current.home && !current.youtube;
  const options: Option[] = chosenLinked ? [
    { id: "close-window", label: t("Close window"), run: () => closeWindow(chosenLinked) },
  ] : current.home ? (["quit", "sleep", "restart", "shutdown"] as const)
    .filter((action) => action !== "quit" || canQuit).map((action) => {
    const copy = SYSTEM_POWER_ACTIONS[action];
    const label = action === "restart" ? "Restart PC" : action === "shutdown" ? "Power down the system" : copy.label;
    return { id: copy.id, label: t(label), leading: <SettingsShortcutIcon id={copy.id} />,
      run: () => { setPowerShowing(true); setPowerAction(action); } };
  }) : [
    { id: "close", label: t("Close"), run: () => close(current) },
    ...(game ? [
      { id: "details", label: t("Game details"), run: () => toAster(() => openGameDetails(game)) },
      { id: "options", label: t("Game options"), run: () => toAster(() => openGameMenu(game)) },
    ] : []),
  ];
  const row = menu ? Math.min(menu.row, options.length - 1) : 0;

  const active = present && !monitor && !powerShowing && !returnAfterPanel;
  const viewRequest = useRef(0);
  useLayoutEffect(() => () => { viewRequest.current++; }, [active, menu]);
  useInput((a, repeat, _phase, _origin, _key, viewPadId) => {
    const request = ++viewRequest.current;
    // Until the native handoff and the first window list arrive, Home may
    // be a placeholder. Consume selections but keep B and Escape available.
    if (busy.current || (a !== "b" && (!ready || awaitingList))) return "silent";
    if (!repeat) clicked.current = null;
    if (menu) {
      if (a === "up" || a === "down") {
        const next = row + (a === "up" ? -1 : 1);
        if (!options[next]) return "edge";
        setMenu({ row: next });
        return;
      }
      if (repeat) return "silent";
      if (a === "b" || a === "menu") { setMenu(null); return; }
      if (a === "a" && options[row]) { void options[row].run(); return; }
      return a === "left" || a === "right" ? "edge" : "silent";
    }
    if (chosenLinked && unfold) {
      if (a === "left" || a === "right") {
        const next = linkedIndex + (a === "left" ? -1 : 1);
        if (!linkedRow[next]) return "edge";
        setUnfold({ key: unfold.key, row: next });
        return;
      }
      if (a === "down") return "edge";
      if (a === "up") { fold(); return; }
      if (repeat) return "silent";
      if (a === "b") { fold(); return; }
      if (a === "a") { void switchTo(chosenLinked); return; }
      if (a === "menu") { setMenu({ row: 0 }); return; }
    }
    if (a === "left" || a === "right") return move(a === "left" ? -1 : 1);
    if (repeat) return "silent";
    if (a === "down") return unfoldLinked() ? undefined : "silent";
    if (a === "b") { void leave(); return; }
    if (a === "a") { void switchTo(current); return; }
    if (a === "menu") { if (!options.length) return "edge"; setMenu({ row: 0 }); return; }
    if (a === "x") { setMenu(null); setMonitor(true); return; }
    if (a === "view") {
      if (!isTauri || !viewPadId) return "silent";
      // The polled capability is just a hint. Never substitute another pad for this gesture.
      void invoke<number | null>("pad_can_power_off").catch(() => null).then(current => {
        if (request !== viewRequest.current || busy.current || leaving.current || current !== viewPadId) return;
        setPowerShowing(true);
        setPadOff(viewPadId);
      });
      return;
    }
    return "silent";
  },CENTER_PRIORITY, active);
  // B closes the Options menu on every card, so the hint is there on every card.
  const hints: Hint[] = menu ? [["a", "Select"], ["b", "Back"]]
    : chosenLinked ? [["a", "Switch to window"], ["menu", "Options"], ["b", "Back"], ["x", "System monitor"]]
    : [["a", current.home ? "Select" : "Switch to window"], ...(options.length ? [["menu","Options"] as Hint] : []),
      ...(hasLinked ? [["dpaddown", "Linked windows"] as Hint] : []), ["x","System monitor"],
      // Andrea, 14 Dec: offered only for a pad the PC can really turn off.
      ...(canPadOff ? [["view", "Turn off controller"] as Hint] : [])];
  useHints(hints,CENTER_PRIORITY, active);

  // E25: Andrea saw the options (and the title) under a window vanish now and then. Once the move has
  // ended, write where they are and what is drawn on their spot, so the next time is in the log.
  const menuOpen = !!menu;
  useEffect(() => {
    if (!menuOpen) return;
    const timer = window.setTimeout(() => {
      const options = stage.current?.querySelector<HTMLElement>(".window-dashboard-options");
      const bounds = stage.current?.getBoundingClientRect();
      if (!options || !bounds) { logDashboard(trace, "options-missing", `key=${currentKey}`); return; }
      const at = options.getBoundingClientRect();
      const top = document.elementFromPoint(at.left + at.width / 2, at.top + Math.min(at.height, 24) / 2);
      const covered = top && !options.contains(top) ? (top.className || top.tagName).toString().slice(0, 60) : "none";
      logDashboard(trace, "options-shown", `key=${currentKey} x=${Math.round(at.left)} y=${Math.round(at.top)} w=${Math.round(at.width)}` +
        ` h=${Math.round(at.height)} stage=${Math.round(bounds.width)}x${Math.round(bounds.height)} opacity=${getComputedStyle(options).opacity}` +
        ` covered=${covered} live=${[...live].length}`);
    }, MOVE_MS + 120);
    return () => window.clearTimeout(timer);
    // One record per opening and per window.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [menuOpen, currentKey]);

  // Andrea, 16 Dec: the mouse wheel runs through the windows, one notch one window, as on the Home shelf.
  const wheel = useRef({ delta: 0, at: 0 });
  const onWheel = (event: ReactWheelEvent) => {
    if (!active || menu || busy.current || event.ctrlKey) return;
    const horizontal = Math.abs(event.deltaX) > Math.abs(event.deltaY);
    const delta = horizontal ? event.deltaX : event.deltaY;
    if (!delta) return;
    const now = performance.now();
    if (now - wheel.current.at > 160 || Math.sign(wheel.current.delta) !== Math.sign(delta)) wheel.current.delta = 0;
    wheel.current.at = now;
    wheel.current.delta += delta * (event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? event.currentTarget.clientWidth : 1);
    if (Math.abs(wheel.current.delta) < 48) return;
    // With the linked windows unfolded, the wheel runs through them instead.
    const next = linkedIndex + Math.sign(wheel.current.delta);
    if (!unfold || !chosenLinked) move(Math.sign(wheel.current.delta));
    else if (linkedRow[next]) setUnfold({ key: unfold.key, row: next });
    wheel.current.delta = 0;
  };

  const focusBox = boxes[index];
  const count = current.windows ?? 1;
  const optionsMenu = <div className="window-dashboard-options" role="menu" aria-label={t("Options")} inert={powerShowing}>
    {options.map((option, n) => <PanelRowButton key={option.id} role="menuitem" focused={n === row} tabIndex={n === row ? 0 : -1}
      ref={n === row && !powerShowing ? (node) => node?.focus({ preventScroll: true }) : undefined}
      row={{ label: option.label, leading: option.leading }}
      onFocus={() => { if (n !== row) setMenu({ row: n }); }} onClick={() => { if (n === row) void option.run(); else setMenu({ row: n }); }} />)}
  </div>;

  function unfoldLinked() {
    if (!hasLinked || busy.current) return false;
    setOpening(false);
    setUnfold({ key: currentKey, row: 0 });
    logDashboard(trace, "linked-unfold", `key=${currentKey} count=${current.linked?.length}`);
    return true;
  }
  /** A click on a linked window shows it; on another one of the row, it chooses that one first. */
  function chooseLinked(position: number) {
    if (!unfold || !unfolded || !present || !ready || obscured || busy.current || leaving.current) return;
    if (position === linkedIndex && !menu) { void switchTo(linkedRow[position]); return; }
    setMenu(null);
    setUnfold({ key: unfold.key, row: position });
  }
  // Home drops below this layer on the very render that dismisses the dashboard.
  // Once a picture has filled the screen, never paint the old canvas over it.
  const handoff = !present && expanding;
  return <motion.section ref={stage} className={"window-dashboard" + (menu ? " has-options" : "")} inert={!present || covered} onWheel={onWheel}
    initial={fromAster && (image || hasAsterPreview) ? false : { opacity: 0 }} animate={{ opacity: 1 }}
    exit={{ opacity: 0, transition: { duration: reduced || expanding ? 0 : .22 } }} transition={{ duration: reduced ? 0 : .22 }}
    style={{ "--dashboard-exit": EXIT_FADE_MS + "ms", visibility: handoff ? "hidden" : undefined } as CSSProperties}
    data-picking={picking || undefined} data-entering={entering || undefined} data-leaving={expanding || !present || undefined} role="dialog" aria-modal="true" aria-label={t("Window dashboard")}>
    {error && <p role="alert">{error}</p>}
    {visible.map((w,i) => boxes[i] && <button key={keyOf(w)} type="button" tabIndex={index === i && !menu && !monitor && !powerShowing && !chosenLinked ? 0 : -1}
      data-window-key={keyOf(w)} data-chosen={picking === keyOf(w) || undefined} aria-label={w.title} aria-current={index === i ? "true" : undefined}
      className={"window-card" + (i === index ? chosenLinked ? " is-parent" : " is-focused" : "") + (live.has(w.handle) ? " is-live" : "") +
        (w.home && asterFull ? " is-aster-full" : "") + (w.home && showAsterPreview ? " has-live-aster" : "")}
      style={w.home && asterFull ? { left: 0, top: 0, width: "100%", height: "100%" } :
        { left: boxes[i].x, top: boxes[i].y, width: boxes[i].w, height: boxes[i].h }}
      onFocus={() => { if (i !== index && !menu && !busy.current) select({key:keyOf(w),index:i}); }}
      onMouseDown={event => {
        // Native mousedown focus would move the button away before mouseup.
        if (event.button !== 0) return;
        pressedCard.current = w;
        if (i !== index) event.preventDefault();
      }}
      onClick={event => chooseCard(w, i, event.detail > 0)}
      // Andrea, 10 Dec (E25): the right button opens the options of the window it is on, as Menu does.
      data-ui-context={monitor || powerShowing ? undefined : ""}
      onContextMenu={(event) => {
        event.preventDefault();
        if (monitor || powerShowing || busy.current) return;
        if (i !== index) select({ key: keyOf(w), index: i });
        // The card's own options: its linked windows fold away first.
        else if (chosenLinked) { fold(); setMenu({ row: 0 }); return; }
        setMenu(i === index && menu ? null : { row: 0 });
      }}>
      {w.home ? <span className="window-card-art window-aster-art">
        {image ? <img className="window-aster-image" src={image} alt="" /> :
          <AccentedAsterLogo className="window-card-icon" accent={accent} alt="" />}
      </span>
        : <WindowArt entry={w} near={Math.abs(i-index) <= 3} />}
    </button>)}
    {parent && linkedRow.map((w, i) => linkedBoxes[i] && <button key={keyOf(w)} type="button"
      tabIndex={i === linkedIndex && !menu && !monitor && !powerShowing ? 0 : -1}
      data-window-key={keyOf(w)} data-chosen={picking === keyOf(w) || undefined} aria-label={w.title || parent.title}
      aria-current={i === linkedIndex ? "true" : undefined}
      className={"window-card is-linked" + (i === linkedIndex ? " is-focused" : "") + (live.has(w.handle) ? " is-live" : "") +
        (unfolded ? "" : " is-folding")}
      style={{ left: linkedBoxes[i].x, top: linkedBoxes[i].y, width: linkedBoxes[i].w, height: linkedBoxes[i].h }}
      onMouseDown={event => { if (event.button === 0 && i !== linkedIndex) event.preventDefault(); }}
      onClick={() => chooseLinked(i)}
      data-ui-context={monitor || powerShowing ? undefined : ""}
      onContextMenu={(event) => {
        event.preventDefault();
        if (!unfolded || monitor || powerShowing || busy.current) return;
        if (i !== linkedIndex) { setUnfold({ key: keyOf(parent), row: i }); setMenu({ row: 0 }); return; }
        setMenu(menu ? null : { row: 0 });
      }}>
      <WindowArt entry={parent} near />
    </button>)}
    {focusBox && <div className="window-dashboard-caption" style={{ left: focusBox.x, top: focusBox.y + focusBox.h, width: focusBox.w }}>
      <span key={currentKey} className="window-dashboard-title">
        {current.home ? <AccentedAsterLogo accent={accent} alt="" /> : icon && <img src={icon} alt="" />}
        <strong>{retroArch && game ? game.name : current.title}</strong>
      </span>
      {retroArch && <small><ScrollingText text={retroArch} /></small>}
      {count > 1 && <small>{t("{n} windows", { n: count })}</small>}
      {menu && !chosenLinked && optionsMenu}
      {/* Andrea, 21 Dec: while its linked windows are folded, a small arrow says Down shows them. */}
      {hasLinked && !menu && !unfold && <button key={"more-" + currentKey} type="button" className="window-dashboard-more" tabIndex={-1}
        aria-label={t("Linked windows")} onMouseDown={event => event.preventDefault()} onClick={() => { unfoldLinked(); }}>
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="M6 9l6 6l6 -6" /></svg>
      </button>}
    </div>}
    {chosenLinked && linkedBoxes[linkedIndex] && <div className="window-dashboard-caption is-linked" style={{ left: linkedBoxes[linkedIndex].x,
      top: linkedBoxes[linkedIndex].y + linkedBoxes[linkedIndex].h, width: linkedBoxes[linkedIndex].w }}>
      <span key={keyOf(chosenLinked)} className="window-dashboard-title">
        <strong>{chosenLinked.title || current.title}</strong>
      </span>
      {menu && optionsMenu}
    </div>}
    <SuspendedSurface.Provider value={covered || !present}>
    {monitorOpen && <div className="window-dashboard-monitor">
      <SystemMonitor back={() => setMonitor(false)} priority={CENTER_PRIORITY + 1} />
    </div>}
    <AnimatePresence onExitComplete={() => setPowerShowing(false)}>
      {activePowerAction && <ShellPowerConfirmation key={activePowerAction} action={activePowerAction} priority={CENTER_PRIORITY + 2}
        close={() => setPowerAction(undefined)} onConfirm={() => setMenu(null)} />}
      {padOff && <ActionConfirmation key="pad-off" title={t("Turn off the controller?")}
        description={t("The controller turns off; press its main button to turn it back on.")}
        confirmLabel={t("Power off")} danger showCancel priority={CENTER_PRIORITY + 2} close={() => setPadOff(null)}
        confirm={() => {
          setPadOff(null);
          if (isTauri) void invoke<number | null>("pad_can_power_off")
            .then(current => current === padOff && invoke<boolean>("pad_power_off", { id: padOff }))
            .catch(() => false).then(sent => {
            if (!sent) toast(t("This controller cannot be turned off from the PC. Hold its main button to turn it off."), "warn");
          });
          void leave();
        }} />}
    </AnimatePresence>
    </SuspendedSurface.Provider>
  </motion.section>;
}
