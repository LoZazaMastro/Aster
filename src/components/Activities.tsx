import { AnimatePresence, motion, useIsPresent, useReducedMotion, useSpring, useTransform } from "motion/react";
import { memo, useEffect, useId, useLayoutEffect, useRef, useState, useSyncExternalStore, type RefObject } from "react";
import { createPortal } from "react-dom";
import { activityOriginVersion, subscribeActivityOrigins, takeActivityOrigin, type ActivityOrigin } from "../activityFlights";
import { useActivityRows, type ActivityRow } from "../activityRows";
import { usePortableEmulatorDownload } from "../emulator";
import { useScrollFocus } from "../hooks";
import { errorText, language, t } from "../i18n";
import { Layer, useInput } from "../input";
import { sound } from "../sound";
import { gameById, startSteamUpdates, startStoreUpdate, toast, useStore } from "../store";
import { useStoreUpdates, type StoreUpdate } from "../storeUpdates";
import { SOURCE_NAME, speedText } from "../util";
import { ActionConfirmation } from "./ActionConfirmation";
import { AsterIcon } from "./AsterIcon";
import { AsterProgress } from "./AsterProgress";
import { CoverPlaceholder } from "./Cover";
import { EmulatorMark } from "./EmulatorMark";
import { Glyph, SourceIcon } from "./Glyph";
import { useHints, type Hint } from "./Hints";
import { Img } from "./Img";
import { SettingsShortcutIcon } from "./SettingsShortcutIcon";
import { SetupScroll } from "./SetupScroll";
import { useSteamInstallCancel } from "./SteamInstallCancel";
import "./activities.css";

const priority = Layer.overlay + 2;
const duration = 0.24;
const ease = [0.2, 0.78, 0.26, 1] as const;
const MORPH_SECONDS = .285;
const stateLabels = {
  queued: "Queued", running: "In progress", processing: "In progress", paused: "Paused", stopping: "Canceling…",
};

type PanelControl = { kind: "activity"; id: string; row: ActivityRow }
  | { kind: "update"; id: string; game: StoreUpdate }
  | { kind: "update-all"; id: string; games: StoreUpdate[] };
type PanelEntry = PanelControl | { kind: "heading"; id: string; title: string };

const ActivityArt = memo(function ActivityArt({ item }: { item: ActivityRow }) {
  const game = useStore((state) => item.gameId ? state.games.find(game => game.id === item.gameId) : undefined);
  const images = game ? [...(game.art.squareCover ?? []), ...game.art.cover] : item.image ? [item.image] : [];
  const fallback = game ? <CoverPlaceholder game={game} />
    // An emulator being installed or updated shows its own logo, the one Settings lists it with.
    : item.emulator ? <EmulatorMark preset={item.emulator} />
    : <SettingsShortcutIcon id={item.icon ?? "download"} fallback={<AsterIcon name="download" />} />;
  return <span className="activity-art" aria-hidden="true">
    {images.length ? <Img className="activity-art-image" srcs={images} fallback={fallback} edge={160} cacheLocalCover decodeBeforeReveal /> : fallback}
  </span>;
});

const ActivityTitle = memo(function ActivityTitle({ title }: { title: string }) {
  const clip = useRef<HTMLSpanElement>(null);
  const line = useRef<HTMLSpanElement>(null);
  const reduced = useReducedMotion();
  useLayoutEffect(() => {
    const viewport = clip.current;
    const text = line.current;
    if (!viewport || !text || reduced) return;
    let animation: Animation | undefined;
    let edgeAnimation: Animation | undefined;
    const position = () => {
      animation?.cancel();
      edgeAnimation?.cancel();
      const pixels = text.offsetWidth - viewport.clientWidth;
      const trimmed = pixels > 1;
      viewport.toggleAttribute("data-overflow", trimmed);
      if (!trimmed) return;
      // The right mask opens on arrival, so the last letter can stop at the edge.
      const distance = pixels;
      const travel = Math.max(850, distance / 0.052);
      const startHold = 1000;
      const arrival = startHold + travel;
      const fadeStart = arrival + 1500;
      const reset = fadeStart + 160;
      const total = reset + 180;
      const end = `translateX(${-distance}px)`;
      animation = text.animate([
        { transform: "translateX(0)", opacity: 1, offset: 0 },
        { transform: "translateX(0)", opacity: 1, offset: startHold / total },
        { transform: end, opacity: 1, offset: arrival / total },
        { transform: end, opacity: 1, offset: fadeStart / total },
        { transform: end, opacity: 0, offset: reset / total - 0.0001 },
        { transform: "translateX(0)", opacity: 0, offset: reset / total },
        { transform: "translateX(0)", opacity: 1, offset: 1 },
      ], { duration: total, iterations: Infinity });
      edgeAnimation = viewport.animate([
        { "--activity-left-edge": 1, "--activity-right-edge": 0, offset: 0 },
        { "--activity-left-edge": 1, "--activity-right-edge": 0, offset: startHold / total },
        { "--activity-left-edge": 0, "--activity-right-edge": 0, offset: (startHold + 180) / total },
        { "--activity-left-edge": 0, "--activity-right-edge": 0, offset: (arrival - 140) / total },
        { "--activity-left-edge": 0, "--activity-right-edge": 1, offset: arrival / total },
        { "--activity-left-edge": 0, "--activity-right-edge": 1, offset: reset / total - .0001 },
        { "--activity-left-edge": 1, "--activity-right-edge": 0, offset: reset / total },
        { "--activity-left-edge": 1, "--activity-right-edge": 0, offset: 1 },
      ], { duration: total, iterations: Infinity });
    };
    position();
    const resize = new ResizeObserver(position);
    resize.observe(viewport);
    resize.observe(text);
    return () => { resize.disconnect(); animation?.cancel(); edgeAnimation?.cancel(); viewport.removeAttribute("data-overflow"); };
  }, [title, reduced]);
  return <span ref={clip} className="activity-title" title={title}><span ref={line}>{title}</span></span>;
});

type Flight = { key: number; item: ActivityRow; from: ActivityOrigin; to: { x: number; y: number } };

/** Where to update a game Aster can only report: its store's own program. */
const LAUNCHER_HINT: Partial<Record<StoreUpdate["source"], string>> = {
  battlenet: "Update it in Battle.net",
  gog: "Update it in GOG Galaxy",
  epic: "Update it in the Epic Games Launcher",
  ea: "Update it in the EA app",
};

function ActivityRowContents({ entry }: { entry: PanelControl }) {
  if (entry.kind === "update-all") return <>
    <span className="activity-art" aria-hidden="true"><AsterIcon name="libraryRefresh" /></span>
    <span className="activity-row-information"><ActivityTitle title={t("Update all")} /></span>
    <Glyph b="a" size={.86} />
  </>;
  if (entry.kind === "update") {
    const { game } = entry;
    const storeIcon = <SourceIcon source={game.source} />;
    return <>
      <span className="activity-art" aria-hidden="true">{game.coverUrl
        ? <Img className="activity-art-image" srcs={[game.coverUrl]} fallback={storeIcon} edge={160} cacheLocalCover decodeBeforeReveal /> : storeIcon}
      </span>
      <span className="activity-row-information">
        <ActivityTitle title={game.title} />
        <span className="activity-row-detail">{SOURCE_NAME[game.source]}{game.scheduledAt
          ? ` · ${t("Steam scheduled it for {date}", { date: new Intl.DateTimeFormat(language(), { weekday: "short", day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" }).format(game.scheduledAt * 1000) })}` : ""}</span>
      </span>
      {game.actionable ? <span className="activity-update-action" aria-hidden="true">
        <Glyph b="a" size={.86} />{t("Update")}
      </span> : LAUNCHER_HINT[game.source] ? <span className="activity-speed">{t(LAUNCHER_HINT[game.source]!)}</span> : null}
    </>;
  }
  const { row } = entry;
  return <>
    <ActivityArt item={row} />
    <span className="activity-row-information">
      <span className="activity-row-heading"><ActivityTitle title={row.title} />
        {!!row.speed && <span className="activity-speed">{speedText(row.speed)}</span>}
      </span>
      {row.download ? <span className="activity-row-heading activity-row-detail">
        <ActivityTitle title={row.download.title} />
        {!!row.download.speed && <span className="activity-speed">{speedText(row.download.speed)}</span>}
      </span> : <span className="activity-row-detail">{row.secondary ?? t(stateLabels[row.state])}</span>}
      {(row.state === "queued" || row.state === "paused" || row.idle) && !row.progress
        ? <span className="activity-no-progress" aria-hidden="true" />
        : <AsterProgress label={row.title} value={row.progress?.done} total={row.progress?.total} />}
    </span>
  </>;
}

function ActivityPanelSurface({ summary, reduced }: { summary: RefObject<HTMLButtonElement | null>; reduced: boolean }) {
  const ref = useRef<HTMLSpanElement>(null);
  const animation = useRef<Animation | undefined>(undefined);
  const present = useIsPresent();
  useLayoutEffect(() => {
    const surface = ref.current;
    const panel = surface?.parentElement;
    const source = summary.current;
    if (!surface || !panel || !source) return;
    panel.toggleAttribute("data-collapsing", !present);
    if (reduced) return;
    const to = panel.getBoundingClientRect();
    const from = source.getBoundingClientRect();
    if (!to.width || !to.height || !from.width || !from.height) return;
    const compact = `translate(${from.left + from.width / 2 - to.left - to.width / 2}px, ${from.top - to.top}px)`
      + ` scale(${from.width / to.width}, ${from.height / to.height})`;
    const current = animation.current && animation.current.playState !== "idle"
      ? getComputedStyle(surface).transform : present ? compact : "none";
    animation.current?.cancel();
    animation.current = surface.animate([{ transform: current }, { transform: present ? "none" : compact }], {
      duration: MORPH_SECONDS * 1000, easing: "cubic-bezier(.2,.78,.26,1)", fill: "both",
    });
  }, [present, reduced, summary]);
  useEffect(() => () => {
    animation.current?.cancel();
    animation.current = undefined;
  }, []);
  return <span ref={ref} className="activity-panel-surface" aria-hidden="true" />;
}

function FlyingActivity({ flight, onLand }: { flight: Flight; onLand: () => void }) {
  const { from, to } = flight;
  const dx = to.x - from.x;
  const dy = to.y - from.y;
  const time = Array.from({ length: 13 }, (_, index) => index / 12);
  const movement = { duration: .66, ease: "linear" as const };
  const lift = Math.min(150, Math.max(38, Math.hypot(dx, dy) * .16), Math.max(22, (from.y + to.y) / 2 - 28));
  return <motion.div className="activity-flight" aria-hidden="true" style={{ left: from.x, top: from.y }}
    initial={{ x: 0, y: 0, opacity: .45, scale: .68 }}
    animate={{ x: time.map(t => dx * t), y: time.map(t => dy * t - 4 * lift * t * (1 - t)),
      opacity: [from.modal ? .2 : .45, 1, 1, 0], scale: [.68, 1, .92, .23] }}
    transition={{ x: { ...movement, times: time }, y: { ...movement, times: time },
      opacity: { ...movement, times: [0, .15, .78, 1] }, scale: { ...movement, times: [0, .24, .73, 1] } }} onAnimationComplete={onLand}>
    <ActivityArt item={flight.item} />
  </motion.div>;
}

// One interpolated value drives the arc and its tip. Never round the geometry
// to the label or restart an easing curve for every incoming byte count.
function ActivityRing({ percent }: { percent: number }) {
  const reduced = useReducedMotion();
  const shown = useSpring(percent, { stiffness: 225, damping: 31, restDelta: .0005, restSpeed: .005 });
  useLayoutEffect(() => {
    if (reduced) shown.jump(percent);
    else shown.set(percent);
  }, [percent, reduced, shown]);
  const circumference = 19 * Math.PI;
  const offset = useTransform(shown, (p) => circumference * (1 - p / 100));
  const x = useTransform(shown, (p) => 12 + 9.5 * Math.cos(p / 50 * Math.PI));
  const y = useTransform(shown, (p) => 12 + 9.5 * Math.sin(p / 50 * Math.PI));
  return <svg className="install-ring activity-ring" viewBox="0 0 24 24">
    <circle cx="12" cy="12" r="9.5" />
    <motion.circle cx="12" cy="12" r="9.5" strokeDasharray={circumference} strokeDashoffset={offset} />
    {percent > 0 && <motion.circle cx={x} cy={y} r="2.7" style={{ fill: "var(--accent)", stroke: "none" }} />}
  </svg>;
}

export function Activities({ active }: { active: boolean }) {
  const rows = useActivityRows();
  const portableDownload = usePortableEmulatorDownload();
  const view = useStore(state => state.view);
  const updates = useStoreUpdates(active);
  const installs = useStore(state => state.installs);
  const version = useSyncExternalStore(subscribeActivityOrigins, activityOriginVersion);
  const [opened, setOpened] = useState(false);
  const [openedOverEmulator, setOpenedOverEmulator] = useState(false);
  const [focused, setFocused] = useState<string>();
  const [confirmation, setConfirmation] = useState<string>();
  const [flights, setFlights] = useState<Flight[]>([]);
  const [landed, setLanded] = useState(0);
  const [featured, setFeatured] = useState<string>();
  const reduced = useReducedMotion();
  const pressable = useRef<HTMLButtonElement>(null);
  const landingBounce = useRef<Animation | undefined>(undefined);
  const panel = useRef<HTMLElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const previousIndex = useRef(0);
  const sequence = useRef(0);
  const id = useId();
  const updateRows = rows.filter(row => {
    if (row.kind !== "install" || !row.gameId) return false;
    const game = gameById(row.gameId);
    return !!installs[row.gameId]?.update || !!game?.installed && (game.source === "steam" || game.source === "xbox");
  });
  const updating = new Set(updateRows.map(row => row.gameId));
  const availableUpdates = updates.filter(game => !updating.has(game.id));
  const actionableUpdates = availableUpdates.filter(game => game.actionable);
  const asterRows = rows.filter(row => row.kind !== "stremio" && !(row.kind === "install" && updating.has(row.gameId)));
  const stremioRows = rows.filter(row => row.kind === "stremio");
  const panelEntries: PanelEntry[] = [];
  if (availableUpdates.length || updateRows.length) {
    panelEntries.push({ kind: "heading", id: "heading:updates", title: "Your game updates" });
    if (actionableUpdates.length > 1) panelEntries.push({ kind: "update-all", id: "updates:all", games: actionableUpdates });
    for (const row of updateRows) panelEntries.push({ kind: "activity", id: `update:game:${row.gameId}`, row });
    for (const game of availableUpdates) panelEntries.push({ kind: "update", id: `update:game:${game.id}`, game });
  }
  if (asterRows.length) {
    panelEntries.push({ kind: "heading", id: "heading:aster", title: "Aster activities" });
    for (const row of asterRows) panelEntries.push({ kind: "activity", id: row.id, row });
  }
  if (stremioRows.length) {
    panelEntries.push({ kind: "heading", id: "heading:stremio", title: "Stremio downloads" });
    for (const row of stremioRows) panelEntries.push({ kind: "activity", id: row.id, row });
  }
  const controls = panelEntries.filter((entry): entry is PanelControl => entry.kind !== "heading");
  const currentIndex = controls.findIndex(control => control.id === focused);
  const selectedIndex = currentIndex < 0 ? Math.min(previousIndex.current, controls.length - 1) : currentIndex;
  const selected = controls[selectedIndex];
  const selectedActivity = selected?.kind === "activity" ? selected.row : undefined;
  const steamId = opened && active && selectedActivity?.kind === "install" ? selectedActivity.gameId : undefined;
  const steamCancel = useSteamInstallCancel(steamId ? gameById(steamId) : undefined, steamId ? installs[steamId] : undefined);
  const confirming = !!confirmation || !!steamCancel.dialog;
  const startingUpdate = (entry: PanelControl) => entry.kind === "activity"
    && entry.id.startsWith("update:game:") && entry.row.state === "queued";
  const pending = rows.find(row => row.id === confirmation);
  const canCancel = selectedActivity?.action?.kind === "cancel";
  const latest = rows.at(-1);
  const arrived = rows.filter(row => !flights.some(flight => flight.item.id === row.id));
  const summary = arrived.find(row => row.id === "cache:library")
    ?? arrived.find(row => row.id === featured) ?? arrived.at(-1) ?? latest;
  const progress = summary?.progress;
  const percent = progress && progress.total > 0 ? Math.min(100, Math.max(0, 100 * progress.done / progress.total)) : undefined;
  const percentLabel = percent == null ? "" : `${Math.floor(percent)}%`;
  const countLabel = arrived.length > 1 ? `+${arrived.length - 1}` : "";
  const label = t("Activities");
  const hasItems = controls.length > 0;
  const canOpen = active && hasItems;
  const installingEmulator = portableDownload && view === "settings";
  const inputPriority = openedOverEmulator ? Layer.modal - .25 : priority;
  const updatesOnly = !latest && updates.length > 0;
  const summaryId = summary?.id ?? (updatesOnly ? "updates" : undefined);
  const summaryTitle = summary?.title ?? (updatesOnly ? t("Your game updates") : undefined);
  const close = () => {
    if (opened) sound.activitiesClose();
    setOpened(false);
    setConfirmation(undefined);
  };
  const toggle = () => {
    if (opened) { close(); pressable.current?.focus({ preventScroll: true }); }
    else if (canOpen) { sound.activitiesOpen(); setOpenedOverEmulator(installingEmulator); setOpened(true); }
  };

  useLayoutEffect(() => {
    const button = pressable.current;
    const cluster = button?.parentElement;
    const bar = cluster?.closest<HTMLElement>(".topbar");
    if (!button || !cluster || !bar) return;
    const fit = () => {
      const pill = button.getBoundingClientRect();
      const bounds = bar.getBoundingClientRect();
      const center = (pill.left + pill.right) / 2;
      cluster.style.setProperty("--activity-panel-fit", `${Math.max(0, 2 * Math.min(center - bounds.left, bounds.right - center))}px`);
    };
    const observer = new ResizeObserver(fit);
    fit();
    observer.observe(button);
    observer.observe(bar);
    if (cluster.parentElement) observer.observe(cluster.parentElement);
    return () => observer.disconnect();
  }, [hasItems, opened]);

  // Andrea, 14 Dec: the chip is as wide as the name it shows (up to its limit, past which the name scrolls),
  // and it never changes size with a jump: it glides from the width it had to the new one.
  const pillWidth = useRef<number | undefined>(undefined);
  const pillResize = useRef<Animation | undefined>(undefined);
  useLayoutEffect(() => {
    const button = pressable.current;
    if (!button) { pillWidth.current = undefined; return; }
    const shown = pillResize.current?.playState === "running" ? button.offsetWidth : pillWidth.current;
    pillResize.current?.cancel();
    const width = button.offsetWidth;
    pillWidth.current = width;
    if (reduced || shown === undefined || !width || Math.abs(shown - width) < 1) return;
    pillResize.current = button.animate([{ width: `${shown}px` }, { width: `${width}px` }],
      { duration: 240, easing: "cubic-bezier(.2,.78,.26,1)" });
  }, [summaryId, summaryTitle, percentLabel.length, countLabel.length, hasItems, reduced]);
  useEffect(() => () => pillResize.current?.cancel(), []);

  useLayoutEffect(() => {
    const end = pressable.current?.getBoundingClientRect();
    if (!end?.width) return;
    const incoming = rows.flatMap(item => {
      const from = takeActivityOrigin(item.id);
      if (!from || reduced) return [];
      return [{ key: ++sequence.current, item, from, to: { x: end.left + end.width / 2, y: end.top + end.height / 2 } }];
    });
    if (incoming.length) setFlights(current => [...current, ...incoming]);
  }, [rows, reduced, version]);

  const finishFlight = (flight: Flight) => {
    setFlights(current => current.filter(item => item.key !== flight.key));
    setFeatured(flight.item.id);
    setLanded(flight.key);
    landingBounce.current?.cancel();
    landingBounce.current = pressable.current?.animate([
      { transform: "none" },
      { transform: "scale(.985, 1.035)", offset: .28 },
      { transform: "scale(1.013, .99)", offset: .61 },
      { transform: "none" },
    ], { duration: 270, easing: "cubic-bezier(.2,.78,.26,1)" });
  };

  useEffect(() => {
    if ((!active || openedOverEmulator && !installingEmulator) && opened) {
      setOpened(false);
      setConfirmation(undefined);
    }
  }, [active, installingEmulator, opened, openedOverEmulator]);
  useEffect(() => {
    if (confirmation && !pending) setConfirmation(undefined);
  }, [confirmation, pending]);

  useEffect(() => {
    if (!active || !opened || confirming) return;
    const dismiss = (event: MouseEvent) => {
      if (!event.detail || !(event.target instanceof Node)) return;
      if (panel.current?.contains(event.target) || pressable.current?.contains(event.target)) return;
      if (event.target instanceof Element && event.target.closest(".hintbar [data-hint-action]")) return;
      event.preventDefault();
      event.stopPropagation();
      sound.activitiesClose();
      setOpened(false);
      pressable.current?.focus({ preventScroll: true });
    };
    document.addEventListener("click", dismiss, true);
    return () => document.removeEventListener("click", dismiss, true);
  }, [active, confirming, opened]);

  useLayoutEffect(() => {
    if (!opened || !selected || confirming) return;
    previousIndex.current = selectedIndex;
    panel.current?.querySelector<HTMLButtonElement>(`.activity-row[data-id="${CSS.escape(selected.id)}"]`)?.focus({ preventScroll: true });
  }, [opened, selected?.id, selectedIndex, confirming]);
  useScrollFocus(list, selected?.id, { enabled: opened });

  const run = (action: NonNullable<ActivityRow["action"]>["run"]) => {
    void Promise.resolve().then(action).catch(error => toast(errorText(error), "warn"));
  };
  const activate = (entry: PanelControl) => {
    if (startingUpdate(entry)) return "silent" as const;
    if (entry.kind === "update-all") {
      void startSteamUpdates(entry.games.filter(game => game.source === "steam"));
      entry.games.filter(game => game.source !== "steam").forEach(startStoreUpdate);
      return "silent" as const;
    }
    if (entry.kind === "update") {
      if (entry.game.actionable) startStoreUpdate(entry.game);
      return "silent" as const;
    }
    if (entry.row.resume) {
      entry.row.resume();
      return "silent" as const;
    }
    close();
    entry.row.open();
  };
  // R3 is a shortcut over every screen, not a screen: it lets every other press through, so the
  // page underneath keeps the pad (held repeats, the right stick that leans its cover).
  useInput((action, repeat) => {
    if (action !== "r3") return false;
    if (!repeat) toggle();
    return "silent";
  }, installingEmulator ? Layer.modal - .25 : Layer.overlay - 1, canOpen && !opened, undefined, undefined, true);
  useInput((action, repeat) => {
    if (confirming) return false;
    if (!repeat && (action === "r3" || action === "b" || action === "view")) { toggle(); return "silent"; }
    if (action === "up" || action === "down") {
      const next = controls[selectedIndex + (action === "up" ? -1 : 1)];
      if (!next) return "edge";
      setFocused(next.id);
      return;
    }
    if (action === "a" && !repeat && selected) return activate(selected);
    if (action === "x" && !repeat && selectedActivity?.action?.kind === "pause") {
      run(selectedActivity.action.run);
      return;
    }
    if (action === "x" && !repeat && canCancel) { setConfirmation(selectedActivity.id); return; }
    if (action === "y" && !repeat && steamCancel.ask) { steamCancel.ask(); return; }
    return "silent";
  }, inputPriority, opened && active);
  const hints: Hint[] = [["b", "Back"], ["r3", "Close"]];
  if (steamCancel.ask) hints.unshift(["y", "Cancel download"]);
  if (canCancel) hints.unshift(["x", "Cancel activity"]);
  else if (selectedActivity?.action?.kind === "pause") hints.unshift(["x", "Pause"]);
  if (selectedActivity?.resume) hints.unshift(["a", "Resume"]);
  else if (selectedActivity && !startingUpdate(selected!)) hints.unshift(["a", "Open"]);
  else if (selected?.kind === "update" && selected.game.actionable) hints.unshift(["a", "Update"]);
  else if (selected?.kind === "update-all") hints.unshift(["a", "Update all"]);
  useHints(hints, inputPriority, opened && active && !confirming);

  const host = document.querySelector(".app");
  return <>
    <AnimatePresence>{opened && active && <motion.div className="section-navigation-scrim activity-scrim" aria-hidden="true"
      initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
      transition={{ duration: reduced ? .16 : .23, ease }} />}</AnimatePresence>
    <AnimatePresence>{(hasItems || opened) && <motion.div className="activity-cluster" initial={{ opacity: 0 }} animate={{ opacity: 1 }}
      exit={{ opacity: 0 }} transition={{ duration: reduced ? 0 : .18 }}>
      <button ref={pressable} type="button" className="running-pill install-pill activity-summary" aria-label={label}
        aria-controls={id} aria-expanded={opened} data-arriving={flights.length > 0 && !arrived.length || undefined}
        disabled={!canOpen} onClick={toggle}>
        <span className="activity-shortcut" aria-hidden="true"><Glyph b="r3" size={.86} /></span>
        <span className="activity-landing" aria-hidden="true">
          <motion.span key={landed} initial={landed && !reduced ? { scale: .82 } : false} animate={{ scale: 1 }}
            transition={{ type: "spring", stiffness: 430, damping: 14 }}>
            {updatesOnly ? <AsterIcon name="libraryRefresh" /> : percent == null ? <span className="spinner" /> : <ActivityRing key={summary?.id} percent={percent} />}
          </motion.span>
        </span>
        <span className="activity-summary-body">
          {summaryTitle && <span className="activity-summary-copy activity-summary-measure" aria-hidden="true">
            <span className="activity-title">{summaryTitle}</span>
            {percentLabel && <span className="running-time activity-summary-percent">{percentLabel}</span>}
          </span>}
          <AnimatePresence mode="popLayout" initial={false}>{summaryTitle && <motion.span key={summaryId} className="activity-summary-copy"
            initial={{ opacity: 0, x: reduced ? 0 : -5 }} animate={{ opacity: 1, x: 0 }} exit={{ opacity: 0 }} transition={{ duration }}>
            <ActivityTitle title={summaryTitle} />
            {percentLabel && <span className="running-time activity-summary-percent">{percentLabel}</span>}
          </motion.span>}</AnimatePresence>
        </span>
        <span className="running-time activity-summary-count">{countLabel}</span>
      </button>
      <AnimatePresence>{opened && active && <motion.section id={id} ref={panel} className="activity-panel" role="dialog" aria-label={label}
        initial={{ opacity: 0 }} animate={{ opacity: 1, transition: { duration: .16, ease } }}
        exit={{ opacity: 0, transition: { duration: reduced ? .16 : MORPH_SECONDS, ease: "easeIn" } }}>
        <ActivityPanelSurface summary={pressable} reduced={!!reduced} />
        <motion.header initial={{ opacity: 0 }} animate={{ opacity: 1 }}
          transition={{ delay: reduced ? .055 : MORPH_SECONDS, duration: .15 }}><h2>{label}</h2></motion.header>
        <SetupScroll viewportRef={list} label={label} className="activity-list" frameClassName="is-panel-list">
          <AnimatePresence onExitComplete={() => { if (!hasItems) close(); }}>
            {panelEntries.map((entry, index) => <motion.div key={entry.id}
              className={entry.kind === "heading" ? "activity-group-heading" : "activity-row-frame"} layout={reduced ? false : "position"}
              initial={reduced ? { opacity: 0 } : { opacity: 0, scale: .94, y: 6 }}
              animate={{ opacity: 1, ...(reduced ? {} : { scale: 1, y: 0 }), transition: {
                delay: (reduced ? .055 : MORPH_SECONDS + .02) + Math.min(index, 7) * (reduced ? .028 : .055), duration: .22, ease,
              } }}
              exit={{ opacity: 0, transition: { duration: .14, ease } }}>
              {entry.kind === "heading" ? <h3>{t(entry.title)}</h3> : <button type="button" data-id={entry.id}
                className={`activity-row aster-row${selected?.id === entry.id ? " is-focused" : ""}`}
                aria-label={entry.kind === "update-all" ? t("Update all") : entry.kind === "activity" ? entry.row.title
                  : entry.game.actionable ? t("Update {name}", { name: entry.game.title }) : undefined}
                aria-disabled={entry.kind === "update" && !entry.game.actionable || undefined}
                onFocus={() => setFocused(entry.id)} onClick={() => activate(entry)}>
                <ActivityRowContents entry={entry} />
              </button>}
            </motion.div>)}
          </AnimatePresence>
        </SetupScroll>
      </motion.section>}</AnimatePresence>
    </motion.div>}</AnimatePresence>
    {host && flights.length > 0 && createPortal(flights.map(flight => <FlyingActivity key={flight.key} flight={flight} onLand={() => finishFlight(flight)} />), host)}
    <AnimatePresence>{steamCancel.dialog}</AnimatePresence>
    <AnimatePresence>{opened && pending?.action?.kind === "cancel" && <ActionConfirmation key={pending.id} showCancel cancelLabel={t("No")}
      title={pending.action.confirmation?.title ?? t("Cancel this activity?")}
      description={pending.action.confirmation?.description ?? pending.title} confirmLabel={t("Yes")} priority={Layer.modal + 1}
      close={() => setConfirmation(undefined)} confirm={() => { setConfirmation(undefined); run(pending.action!.run); }} />}</AnimatePresence>
  </>;
}
