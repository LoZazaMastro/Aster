import { useWidgetAvailability } from "../widgetAvailability";
import { ease, screenEntryDuration } from "../motion";
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode, type WheelEvent } from "react";
import { AnimatePresence, motion, useIsPresent, useReducedMotion, type Variants } from "motion/react";
import { createPortal } from "react-dom";
import { beginGuideExit } from "../asterApi";
import { closePanelOverlay, completeControlCenterWindowClose, requestControlCenterWindowClose, trackControlCenterSurface } from "../controlCenterWindow";
import { traceControlCenterFrames } from "../controlCenterTrace";
import { api } from "../api";
import { requestShellPowerAction } from "../shellPower";
import { canQuitAster, useRuntimeMode } from "../runtimeMode";
import { closeMusicStage } from "../music";
import { patchAster, visibleWidgets } from "../aster";
import { chooseActiveSession } from "./ControlCenterSession";
import { DiscordScenePrimer, CENTER_PRIORITY, WidgetPageContent, WidgetPreview, WIDGET_TITLES } from "./ControlCenterWidgets";
import { nextMusicControl } from "./ControlCenterMusic";
import "../control-center.css";
import { errorText, t } from "../i18n";
import { FirstVisitGuide, useFirstVisit, useGuidePending, type GuideStep } from "./FirstVisitGuide";
import { useInput, useInputDevice, useRightStick, type Action } from "../input";
import { closeRunning, closeYouTubeSite, gameById, isGame, resumeGameWindow, toast, useStore } from "../store";
import { installLabel } from "../util";
import { useCountdown } from "../countdown";
import { DOWNLOAD, GEAR } from "./Glyph";
import type { Power, Quick, WidgetId } from "../types";
import { pollDeviceStatus, useDeviceControls } from "../useDeviceControls";
import { HintBar, useHints, type Hint } from "./Hints";
import { SetupScroll } from "./SetupScroll";
import { ModeIcon } from "./AsterIcon";
import { ShellHeaderStatus, useClock } from "./TopBar";
import { ControllerBatteries } from "./ControllerBatteries";
import { useShellWeather } from "./TopBarWeather";
import type { Headline } from "./controlCenterNews";
import { QuickSettingsPrimer, type QuickPage } from "./QuickSettingsControls";

interface Item {
  id: string;
  label: string;
  icon?: string;
  mode?: "desktop" | "gaming";
  danger?: boolean;
  confirm?: boolean;
  run: () => void;
}

const ICONS: Record<string, React.ReactNode> = {
  resume: <path d="m8 5 11 7-11 7z" fill="currentColor" stroke="none" />,
  close: <path d="M6 6l12 12M18 6 6 18" />,
  install: DOWNLOAD,
  settings: GEAR,
  // Tabler's moon, the icon Sleep has in Settings and on the Home tile.
  sleep: <path d="M12 3c.132 0 .263 0 .393 0a7.5 7.5 0 0 0 7.92 12.446a9 9 0 1 1 -8.313 -12.454l0 .008" />,
  restart: <path d="M4 12a8 8 0 1 0 2.3-5.7M4 4v5h5" />,
  shutdown: <path d="M12 3v8M6.3 6.3a8 8 0 1 0 11.4 0" />,
  quit: <path d="M15 4h4v16h-4M10 8l-4 4 4 4M6 12h10" />,
  volume: <><path d="M4 9.5h3.5L12 5.5v13l-4.5-4H4z" /><path d="M15.5 9a4 4 0 0 1 0 6M18 6.5a7.5 7.5 0 0 1 0 11" /></>,
  muted: <><path d="M4 9.5h3.5L12 5.5v13l-4.5-4H4z" /><path d="m16 9.5 5 5M21 9.5l-5 5" /></>,
  brightness: <><circle cx="12" cy="12" r="3.6" /><path d="M12 3v2M12 19v2M3 12h2M19 12h2M5.6 5.6 7 7M17 17l1.4 1.4M5.6 18.4 7 17M17 7l1.4-1.4" /></>,
};

function Icon({ id }: { id: string }) {
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round">
      {ICONS[id]}
    </svg>
  );
}

function WifiStatus({ wifi }: { wifi: NonNullable<Quick["wifi"]> }) {
  const signal = wifi.signal ?? 100;
  const bars = !wifi.connected ? 0 : signal >= 70 ? 3 : signal >= 40 ? 2 : 1;
  const arcs = ["M8.6 15.4a5 5 0 0 1 6.8 0", "M5.5 12.2a9.5 9.5 0 0 1 13 0", "M2.5 9a14 14 0 0 1 19 0"];
  return (
    <span className="cc-wifi" role="img" aria-label={`Wi-Fi · ${t(wifi.connected ? "Connected" : "Not connected")}`}>
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" aria-hidden="true">
        {arcs.map((d, n) => <path key={d} d={d} className={n < bars ? "" : "off"} />)}
        <circle cx="12" cy="18.6" r="1.1" fill="currentColor" className={wifi.connected ? "" : "off"} />
      </svg>
    </span>
  );
}

type Zone = "actions" | "widgets";
const defaultWidgetOrder: WidgetId[] = ["weather", "news", "activity", "music", "apps", "audio", "notifications", "discord", "steamFriends", "lossless"];
const widgetsPerPage = 6;
const widgetMove = { type: "spring", stiffness: 435, damping: 34, mass: .7 } as const;

function widgetPages(order: WidgetId[], enabled: WidgetId[]) {
  const pages: WidgetId[][] = [];
  for (let start = 0; start < order.length; start += widgetsPerPage) {
    const page = order.slice(start, start + widgetsPerPage).filter((id) => enabled.includes(id));
    if (page.length) pages.push(page);
  }
  return pages;
}

declare module "../types" {
  interface AsterSettings {
    widgetOrder?: WidgetId[];
  }
}

type Direction = Extract<Action, "left" | "right" | "up" | "down">;

function nextWidget(cards: HTMLElement[], current: number, direction: Direction, slots = false) {
  const bounds = (card: HTMLElement) => slots ? {
    left: card.offsetLeft, right: card.offsetLeft + card.offsetWidth,
    top: card.offsetTop, bottom: card.offsetTop + card.offsetHeight,
  } : card.getBoundingClientRect();
  const origin = cards[current] && bounds(cards[current]);
  if (!origin) return -1;
  const vertical = direction === "up" || direction === "down";
  const forward = direction === "right" || direction === "down";
  let nearest = -1;
  let best = Number.POSITIVE_INFINITY;
  cards.forEach((card, i) => {
    if (i === current) return;
    const rect = bounds(card);
    const dx = (rect.left + rect.right - origin.left - origin.right) / 2;
    const dy = (rect.top + rect.bottom - origin.top - origin.bottom) / 2;
    const primary = vertical ? dy : dx;
    if ((forward ? primary : -primary) <= 1) return;
    const overlap = vertical ? Math.max(0, Math.min(rect.right, origin.right) - Math.max(rect.left, origin.left))
      : Math.max(0, Math.min(rect.bottom, origin.bottom) - Math.max(rect.top, origin.top));
    if (!overlap) return;
    const score = Math.abs(primary) + 1.2 * Math.abs(vertical ? dx : dy);
    if (score < best) { best = score; nearest = i; }
  });
  return nearest;
}

function widgetControls(card: HTMLElement | undefined) {
  return Array.from(card?.querySelectorAll<HTMLElement>(":is(button, .cc-music-volume input, .cc-call-level input)[data-cc-widget-control]:not(:disabled)") ?? [])
    .filter((control) => control.getClientRects().length > 0);
}

function currentHeadline(controls: HTMLElement[], restoreKey?: string | null) {
  const returning = restoreKey && controls.find((control) => control.dataset.headlineKey === restoreKey);
  return returning || controls.find((control) => control.getAttribute("aria-current") === "true") || controls[0];
}

function closestWidgetControl(card: HTMLElement, from: HTMLElement, direction: Direction) {
  const controls = widgetControls(card);
  if (card.dataset.widget === "news") return currentHeadline(controls);
  // The full-width Messages button is centred under a short row of faces.
  // Enter that row first even if the previous widget was perfectly centred.
  const friends = direction === "down" && card.dataset.widget === "discord"
    ? controls.filter(control => control.classList.contains("cc-discord-face")) : [];
  const origin = from.getBoundingClientRect();
  const vertical = direction === "up" || direction === "down";
  let nearest: HTMLElement | undefined;
  let best = Infinity;
  for (const control of friends.length ? friends : controls) {
    const bounds = control.getBoundingClientRect();
    const dx = Math.abs(bounds.left + bounds.right - origin.left - origin.right);
    const dy = Math.abs(bounds.top + bounds.bottom - origin.top - origin.bottom);
    const score = vertical ? dy + dx * 1.35 : dx + dy * 1.35;
    if (score < best) { best = score; nearest = control; }
  }
  return nearest;
}

export function QuickMenu({ target, hidden = false, onPanelExited }: { target?: HTMLElement; hidden?: boolean; onPanelExited?: () => void }) {
  // `hidden`: the window manager is open and the Control Center is not over it.
  const [, refreshPanel] = useState(0);
  useLayoutEffect(() => {
    if (!target || target.dataset.preparing === undefined) return;
    const reveal = () => refreshPanel(n => n + 1);
    target.addEventListener("aster-panel-ready", reveal, { once: true });
    return () => target.removeEventListener("aster-panel-ready", reveal);
  }, [target]);
  const open = useStore((s) => s.overlay === "menu") && !hidden &&
    (!target || target.dataset.preparing === undefined);
  // The control center fades in and out over the screen: never a cut.
  const contents = <AnimatePresence onExitComplete={target ? completeControlCenterWindowClose : onPanelExited}>
    {open && <ActiveControlCenter key="control-center" hostDocument={target?.ownerDocument ?? document} />}
  </AnimatePresence>;
  return <><DiscordScenePrimer /><QuickSettingsPrimer open={open || hidden || !!target} />{target ? createPortal(contents, target) : contents}</>;
}

type SceneMotion = { reduced: boolean };

const sceneVariants: Variants = {
  enter: ({ reduced }: SceneMotion) => ({ opacity: reduced ? 1 : 0 }),
  show: ({ reduced }: SceneMotion) => ({ opacity: 1, transition: { duration: reduced ? 0 : screenEntryDuration, ease } }),
  exit: ({ reduced }: SceneMotion) => ({ opacity: reduced ? 1 : 0,
    transition: { duration: reduced ? 0 : .20, ease } }),
};

function CenterScene({ news, preference, restoreFocus, children }: {
  news: boolean; preference: SceneMotion; restoreFocus: () => void; children: ReactNode;
}) {
  const present = useIsPresent();
  // A second quick B, pressed while this scene fades out, reaches the scene below instead of being lost.
  useInput((action, repeat) => action === "b" && !repeat ? false : "silent", CENTER_PRIORITY + 3, !present);
  return <motion.div className={news ? "cc cc-news-expanded" : "cc"} inert={!present} aria-hidden={!present || undefined}
    variants={sceneVariants} custom={preference} initial="enter" animate="show" exit="exit"
    onAnimationStart={(phase) => { if (phase === "show") restoreFocus(); }}
    onAnimationComplete={(phase) => { if (phase === "show") restoreFocus(); }}>
    {children}
  </motion.div>;
}

type DashboardMotion = { direction: number; reduced: boolean };

// Keep the entire grid inside the viewport, including on a mid-flight reversal.
function dashboardEdge({ direction, reduced }: DashboardMotion, side: number) {
  return { x: reduced ? "0%" : `${side * direction * 3.5}%`, scale: reduced ? 1 : .92, opacity: 0 };
}

const dashboardVariants: Variants = {
  enter: (motion: DashboardMotion) => dashboardEdge(motion, 1),
  show: ({ reduced }: DashboardMotion) => ({
    x: "0%", scale: 1, opacity: 1,
    transition: { duration: reduced ? 0 : .29, ease: [.22, .76, .25, 1],
      opacity: { duration: reduced ? 0 : .18, delay: reduced ? 0 : .06, ease: "easeOut" } },
  }),
  exit: (motion: DashboardMotion) => ({
    ...dashboardEdge(motion, -1),
    transition: { duration: motion.reduced ? 0 : .16, ease: [.42, 0, .63, 1] },
  }),
};

function DashboardPage({ className, children, movement, orderLocked }: {
  className: string; children: ReactNode; movement: DashboardMotion; orderLocked: boolean;
}) {
  const present = useIsPresent();
  return <motion.div className={`${className}${present ? "" : " is-leaving"}`}
    data-cc-dashboard-page={present ? "active" : "exiting"} inert={!present} aria-hidden={!present || undefined}
    custom={movement} variants={dashboardVariants} initial="enter" animate="show" exit="exit"
    onClickCapture={orderLocked ? (event) => { event.preventDefault(); event.stopPropagation(); } : undefined}>
    {children}
  </motion.div>;
}

function ActiveControlCenter({ hostDocument }: { hostDocument: Document }) {
  useLayoutEffect(trackControlCenterSurface, []);
  // The same clock, date and weather as the top bar, by the same settings.
  const shellWeather = useShellWeather();
  const centerPresent = useIsPresent();
  const running = useStore((s) => s.running);
  const youtubeOpen = useStore(s => s.youtubeSiteOpen);
  const youtubeBackground = useStore(s => s.youtubeSiteBackground);
  const sessionGames = useStore(state => state.games);
  const shownSession = useMemo(() => chooseActiveSession(running, sessionGames), [running, sessionGames]);
  const activityTitle = shownSession?.running.detected ? WIDGET_TITLES.activity : "Your game sessions";
  const selected = useStore((s) => s.detailsId ?? (s.view === "settings" ? null : s.selectedId));
  const install = useStore((s) => Object.values(s.installs)[0]);
  useCountdown(install?.phase === "retrying" ? install.retryAt : undefined);
  const savedWidgets = useStore((s) => s.settings?.aster?.widgets);
  const widgetVersion = useStore((s) => s.settings?.aster?.widgetsVersion);
  const available = useWidgetAvailability();
  const configuredWidgets = visibleWidgets(savedWidgets, widgetVersion);
  const enabledWidgets = configuredWidgets.filter(available);
  const savedWidgetOrder = useStore((s) => s.settings?.aster?.widgetOrder);
  const [draftOrder, setDraftOrder] = useState<WidgetId[] | null>(null);
  const [page, setPage] = useState(0);
  const [pageDirection, setPageDirection] = useState(1);
  const lastWheelPage = useRef({ at: -Infinity, direction: 0 });
  const [recentId, setRecentId] = useState<string | null>(null);
  const [story, setStory] = useState<Headline | null>(null);
  const [quickPage, setQuickPage] = useState<QuickPage | null>(null);
  const reducedMotion = useReducedMotion();
  const fullOrder = [...new Set([...(Array.isArray(savedWidgetOrder) ? savedWidgetOrder : []), ...defaultWidgetOrder])]
    .filter((id) => defaultWidgetOrder.includes(id));
  // A signed-out Discord must not leave the first page short while Notifications
  // is alone on the next one. Keep hidden choices and the stored order intact.
  const discordSlot = fullOrder.indexOf("discord");
  const noticesSlot = fullOrder.indexOf("notifications");
  const standIn = !available("discord") && configuredWidgets.includes("discord") && enabledWidgets.includes("notifications")
    && discordSlot >= 0 && discordSlot < widgetsPerPage && noticesSlot >= widgetsPerPage;
  if (standIn) [fullOrder[discordSlot], fullOrder[noticesSlot]] = ["notifications", "discord"];
  const pages = widgetPages(draftOrder ?? fullOrder, enabledWidgets);
  const currentPage = Math.max(0, Math.min(page, pages.length - 1));
  const widgets = pages[currentPage] ?? [];
  const showSeconds = useStore((s) => s.settings?.aster?.showSeconds);
  const now = useClock(showSeconds ? 1000 : 5000);
  const container = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (!centerPresent) container.current?.removeAttribute("data-covers-background");
  }, [centerPresent]);
  useEffect(() => {
    traceControlCenterFrames(hostDocument.defaultView ?? window, centerPresent ? "open" : "close", hostDocument === document ? "window" : "popup");
  }, [centerPresent, hostDocument]);
  const beforeFocus = useRef(hostDocument.activeElement);
  useEffect(() => {
    const previous = beforeFocus.current;
    if (!container.current?.contains(hostDocument.activeElement)) container.current?.focus({ preventScroll: true });
    return () => {
      if (previous?.isConnected && "focus" in previous) (previous as HTMLElement).focus({ preventScroll: true });
    };
  }, []);
  const [index, setIndex] = useState(0);
  const [widgetIndex, setWidgetIndex] = useState(0);
  const [widget, setWidget] = useState<WidgetId | null>(null);
  const dashboard = useRef<HTMLDivElement>(null);
  const rememberedControls = useRef<Partial<Record<WidgetId, string>>>({});
  const returnHeadline = useRef<string | null>(null);
  const shownHeadline = useRef<string | null>(null);
  /** News and Your games, when they have pages: A enters them, the pad browses their pages, B leaves. */
  const [paged, setPaged] = useState<Partial<Record<WidgetId, boolean>>>({});
  const [inside, setInside] = useState<{ id: WidgetId; locked: boolean } | null>(null);
  const [widgetFocus, setWidgetFocus] = useState<{ id: WidgetId; part: "card" | "control" } | null>(null);
  const [zone, setZone] = useState<Zone>("widgets");
  const unavailable = widget && !enabledWidgets.includes(widget);
  useLayoutEffect(() => {
    if (unavailable) { setWidget(null); setInside(null); }
    if (!widgets.length) { setDraftOrder(null); setZone("actions"); }
  }, [unavailable, widgets.length]);
  const [armedId, setArmed] = useState<string | null>(null);
  // Wi-Fi and battery belong to the header. Only Quick Settings needs the audio device list.
  const headerVisible = centerPresent && widget !== "news";
  const showAudio = widget === "audio" || (!widget && widgets.includes("audio"));
  const device = useDeviceControls(headerVisible, showAudio, hostDocument);
  const { quick } = device;
  const [power, setPower] = useState<Power | null>(null);
  const mode = useRuntimeMode((state) => state.mode);
  const canQuit = canQuitAster(mode);
  const armed = armedId === "quit" && !canQuit ? null : armedId;
  useEffect(() => {
    if (armedId !== armed) setArmed(armed);
  }, [armedId, armed]);
  useEffect(() => {
    if (!headerVisible) return;
    return pollDeviceStatus(hostDocument, async (current) => {
      const value = await api.powerStatus();
      if (current()) setPower((previous) => previous && previous.hasBattery === value.hasBattery
        && previous.charging === value.charging && previous.percent === value.percent ? previous : value);
    });
  }, [headerVisible, hostDocument]);

  const leave = (action?: () => void, restore = true, showMain = false) => {
    if (useStore.getState().overlay !== "menu") return;
    // Opened with Home over the window manager: B, or Home again, goes back to it. An action (a game,
    // Power off) leaves both, through the usual path below.
    if (!action && !showMain && useStore.getState().centerOverDashboard) { useStore.setState({ centerOverDashboard: false }); return; }
    // Now playing stays under the Control Center (Andrea, 22 Dec) and gives way only to another page of Aster.
    if (showMain) closeMusicStage();
    if (requestControlCenterWindowClose(restore, action, showMain)) return;
    const exit = beginGuideExit();
    if (!exit) return;
    const onFailure = async (error: unknown) => {
      await exit.release();
      if (exit.current()) toast(errorText(error), "warn");
    };
    // Andrea, 11 Dec (E91): B over a game does exactly what Home does. The panel used to vanish first, and
    // that vanishing asked Aster to keep the front (App's release of the panel) while this asked the game to
    // take it back: the two raced and Aster often won. Now, as Home, the game comes back first and the
    // panel closes after.
    if (!action && restore && !showMain) {
      void exit.restore(true).then(async (restored) => {
        if (!exit.current()) return;
        api.log(restored ? "info" : "warn", `[ui] control center closed with B: ${restored ? "back to the previous window" : "previous window did not come back"}`);
        if (!restored) {
          toast(t("Could not return to the game"), "warn");
          await exit.release();
        }
      }).catch(onFailure).finally(() => {
        if (exit.current()) closePanelOverlay();
        exit.finish();
      });
      return;
    }
    // Andrea: the panel closes the moment he closes it. It fades out at once; bringing the previous
    // window back in front goes on underneath (it may retry for over a second), and only an action
    // (a game, Power off) waits for it.
    closePanelOverlay(!!action);
    void exit.restore(restore).then(async (restored) => {
      if (!exit.current()) return;
      // E83: whether closing the panel gave the front back to what was under it.
      api.log(restored ? "info" : "warn", `[ui] control center closed: ${restore ? (restored ? "back to the previous window" : "previous window did not come back") : "stays in Aster"}`);
      if (!restored) {
        if (restore) toast(t("Could not return to the game"), "warn");
        await exit.release();
      }
      if (exit.current()) action?.();
    }, onFailure).catch((error) => toast(errorText(error), "warn")).finally(exit.finish);
  };
  // The same game the Activity widget shows: «Close game» must never act on another one.
  const run = shownSession?.running ?? running.find((r) => r.id === selected) ?? running.find((r) => r.detected);
  const game = shownSession?.game ?? gameById(run?.id ?? null);
  const resumeGame = shownSession?.game ?? (run?.detected && game && isGame(game) ? game :
    running.filter(entry => entry.detected).map(entry => gameById(entry.id)).find(entry => entry && isGame(entry)));
  const closeTarget = resumeGame ?? game;
  const closeYoutube = youtubeOpen && (!youtubeBackground || !closeTarget);
  const items: (Item & { restore?: boolean; showMain?: boolean })[] = [
    ...(resumeGame && !closeYoutube ? [{ id: "resume", label: t("Resume running game"), restore: false, run: () => void resumeGameWindow(resumeGame.id) }] : []),
    ...(closeYoutube ? [{ id: "close", label: t("Close app"), danger: true, confirm: true, run: closeYouTubeSite }] :
      // Andrea, 17 Dec: an error closing Banjo in RetroArch. The panel first gave the game back the front
      // (2.8 s of refused attempts, then «Could not return to the game») only to close it right after.
      closeTarget ? [{ id: "close", label: isGame(closeTarget) ? t("Close game") : t("Close app"), danger: true, confirm: true, restore: false, run: () => closeRunning(closeTarget.id) }] : []),
    { id: "settings", label: t("Settings"), restore: false, showMain: true, run: () => useStore.setState({ view: "settings", detailsId: null }) },
    ...(install ? [{ id: "install", label: installLabel(install), restore: false, showMain: true, run: () => useStore.setState({ detailsId: install.id }) }] : []),
    ...(mode?.canSwitch ? [{
      id: "mode", mode: mode.active ? "desktop" as const : "gaming" as const,
      label: t(mode.active ? "Switch to Desktop Mode" : "Switch to Gaming Mode"), restore: false, confirm: true,
      run: () => requestShellPowerAction(mode.active ? "desktop" : "fullscreen"),
    }] : []),
    { id: "sleep", label: t("Sleep"), confirm: true, run: () => {
      api.log("info", "[ui] control center: sleep requested");
      requestShellPowerAction("sleep");
    } },
    { id: "restart", label: t("Restart"), confirm: true, run: () => requestShellPowerAction("restart") },
    { id: "shutdown", label: t("Power off"), confirm: true, danger: true, run: () => requestShellPowerAction("shutdown") },
    ...(canQuit ? [{ id: "quit", label: t("Quit Aster"), confirm: true, run: () => requestShellPowerAction("quit") }] : []),
  ];
  const i = Math.min(index, items.length - 1);
  const wi = Math.max(0, Math.min(widgetIndex, widgets.length - 1));
  const focusedWidget = widgets[wi];
  const hasControlFocus = widgetFocus?.id === focusedWidget && widgetFocus?.part === "control";
  const at = draftOrder ? "widgets" : zone === "widgets" && widgets.length
      ? zone : "actions";
  const guide = useFirstVisit("control-center-widgets");
  const pending = useGuidePending("control-center-widgets");
  const guiding = pending && centerPresent && !widget && !draftOrder;
  const keyboard = useInputDevice() === "keys";
  const steps: GuideStep[] = [];
  if (guiding) {
    if (widgets.length) steps.push({ target: "cc-expand", title: "Your widgets can show you more",
      text: "Press {button} to expand the selected widget.", button: "menu" });
    if (enabledWidgets.length > 1) steps.push({ target: "cc-order", title: "Reorder widgets",
      text: "Press {button}, move the widget with the arrows, then confirm.", button: "y" });
    if (dashboard.current?.querySelector('[data-guide-target="cc-volume"]')) steps.push({
      target: "cc-volume", title: "Volume", text: keyboard
        ? "Select the volume slider and press {button}, then use the left and right arrows."
        : "Move the right stick left or right to adjust the selected slider.", button: keyboard ? "a" : undefined });
    if (mode?.canSwitch) steps.push({ target: "cc-mode", above: true,
      title: mode.active ? "Switch to Desktop Mode" : "Switch to Gaming Mode",
      text: "Press {button} twice to switch modes.", button: "a" });
    steps.push({ target: "cc-shutdown", above: true, title: "Power off",
      text: "Restart or shut down your PC here. Confirm your choice twice." });
    if (canQuit) steps.push({ target: "cc-quit", above: true, title: "Quit Aster",
      text: "Close Aster and keep using Windows." });
  }
  const step = Math.min(guide.index, steps.length - 1);
  const activePage = () => dashboard.current?.querySelector<HTMLElement>('[data-cc-dashboard-page="active"]');
  const focusWidget = () => {
    const card = activePage()?.querySelectorAll<HTMLElement>("[data-widget]")[wi];
    const viewport = dashboard.current?.parentElement;
    if (card && viewport) {
      const bounds = card.getBoundingClientRect();
      const frame = viewport.getBoundingClientRect();
      if (bounds.top < frame.top) viewport.scrollTop += bounds.top - frame.top;
      else if (bounds.bottom > frame.bottom) viewport.scrollTop += bounds.bottom - frame.bottom;
    }
    const active = hostDocument.activeElement;
    // At one remaining item the surviving dot is no longer an interactive control.
    const retiredDot = active?.matches(".cc-news-pages > button:not([data-cc-widget-control])");
    if (card && !draftOrder && (active === card || !card.contains(active) || retiredDot)) {
      const controls = widgetControls(card);
      const remembered = controls.find((control) => control.dataset.ccWidgetControl === rememberedControls.current[focusedWidget]);
      const target = focusedWidget === "news" || focusedWidget === "activity"
        ? currentHeadline(controls, focusedWidget === "news" ? returnHeadline.current : null) : remembered ?? controls[0];
      if (focusedWidget === "news" && target) returnHeadline.current = null;
      (target ?? card).focus({ preventScroll: true });
    }
  };
  useLayoutEffect(() => {
    if (guiding) return;
    if (widget) {
      setWidgetFocus(null);
      return;
    }
    if (at === "widgets") focusWidget();
    else if (dashboard.current?.contains(hostDocument.activeElement)) container.current?.focus({ preventScroll: true });
    if (at === "actions") container.current?.querySelector(".cc-item.is-focused")?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [at, currentPage, draftOrder, focusedWidget, i, wi, widget, inside, guiding]);
  // Only an explicit Browse (A) captures the directions. The right stick selects a page
  // directly while the left stick, D-pad and keyboard remain free to move across the grid.
  const pagedFocus = (focusedWidget === "news" || focusedWidget === "activity") && !!paged[focusedWidget];
  const paging = inside !== null && inside.id === focusedWidget && at === "widgets" && !draftOrder && pagedFocus;
  const browsing = paging && inside.locked;
  useEffect(() => {
    if (inside && !paging) setInside(null);
  }, [paging, inside]);
  useRightStick((direction, repeat) => {
    if (repeat && !paging) return;
    const card = activePage()?.querySelectorAll<HTMLElement>("[data-widget]")[wi];
    if (!card || card.dataset.widget !== focusedWidget || !card.contains(hostDocument.activeElement)) return;
    const dots = Array.from(card.querySelectorAll<HTMLElement>(".cc-news-pages > button"));
    if (dots.length < 2) return;
    const current = dots.find(dot => dot === hostDocument.activeElement) ?? currentHeadline(dots);
    if (!current) return;
    const next = dots[dots.indexOf(current) + (direction === "left" ? -1 : 1)];
    // At an edge keep the displayed item selected. Even before React commits the new
    // dots, the focused button is the one A should open.
    (next ?? current).focus({ preventScroll: true });
    if (!paging) {
      setInside({ id: focusedWidget, locked: false });
      setWidgetFocus({ id: focusedWidget, part: "control" });
    }
  }, CENTER_PRIORITY, !guiding && centerPresent && !widget && at === "widgets" && !draftOrder && pagedFocus);
  // AnimatePresence can mount the dashboard only after the previous scene exits.
  // Its restored focus attaches the observer even if the earlier effect found no card.
  useEffect(() => {
    if (widget || at !== "widgets" || draftOrder) return;
    const card = activePage()?.querySelectorAll<HTMLElement>("[data-widget]")[wi];
    if (!card) return;
    const refocus = () => {
      if (card.isConnected) focusWidget();
    };
    const controlsChanged = new MutationObserver(() => {
      const active = hostDocument.activeElement;
      // A feed refresh can remove the focused dot and drop focus to the document.
      // Follow the replacement selection, never an outgoing scene or another control.
      if ((active === card && widgetControls(card).length) ||
          (paging && active === hostDocument.body && !card.closest("[inert]"))) refocus();
    });
    controlsChanged.observe(card, { childList: true, subtree: true, attributes: true, attributeFilter: ["disabled"] });
    hostDocument.defaultView?.addEventListener("focus", refocus);
    return () => {
      controlsChanged.disconnect();
      hostDocument.defaultView?.removeEventListener("focus", refocus);
    };
  }, [at, currentPage, draftOrder, focusedWidget, wi, widget, paging, widgetFocus?.id]);

  const activate = (item: (typeof items)[number]) => {
    if (item.confirm && armed !== item.id) { setArmed(item.id); return; }
    if (closeYoutube && item.id === "close") {
      item.run();
      leave(undefined, false);
      return;
    }
    leave(item.run, item.restore ?? true, item.showMain);
  };
  const restoreWidget = (order: WidgetId[], id: WidgetId | undefined) => {
    const previous = widgetPages(order, enabledWidgets);
    const targetPage = Math.max(0, previous.findIndex((candidate) => id && candidate.includes(id)));
    if (targetPage !== currentPage) setPageDirection(targetPage < currentPage ? -1 : 1);
    setPage(targetPage);
    setWidgetIndex(Math.max(0, id ? (previous[targetPage]?.indexOf(id) ?? 0) : 0));
  };
  const choosePage = (next: number, entryIndex?: number) => {
    const target = pages[next];
    if (!target) return "edge" as const;
    if (next === currentPage) return setZone("widgets");
    const direction = next < currentPage ? -1 : 1;
    const index = entryIndex == null ? (direction < 0 ? target.length - 1 : 0) : Math.min(target.length - 1, entryIndex);
    if (draftOrder && focusedWidget) {
      const from = draftOrder.indexOf(focusedWidget);
      const to = draftOrder.indexOf(target[index]);
      const moved = draftOrder.slice();
      [moved[from], moved[to]] = [moved[to], moved[from]];
      setDraftOrder(moved);
    }
    setPageDirection(direction);
    setPage(next);
    setWidgetIndex(index);
    setZone("widgets");
  };
  const changePage = (direction: -1 | 1) => choosePage(currentPage + direction);
  const scrollPage = (event: WheelEvent<HTMLDivElement>) => {
    if (guiding || !centerPresent || widget || browsing || draftOrder || pages.length < 2 || event.ctrlKey) return;
    const horizontal = Math.abs(event.deltaX) > Math.abs(event.deltaY);
    const delta = horizontal ? event.deltaX : event.deltaY;
    if (!delta) return;
    const direction = delta < 0 ? -1 : 1;
    // Let a widget consume the wheel while its own content can still scroll.
    for (let target = event.target as HTMLElement | null; target && target !== event.currentTarget; target = target.parentElement) {
      if (target.matches?.("input, [role=slider]")) return;
      const style = getComputedStyle(target);
      if (!/^(auto|scroll)$/.test(horizontal ? style.overflowX : style.overflowY)) continue;
      const start = horizontal ? target.scrollLeft : target.scrollTop;
      const room = horizontal ? target.scrollWidth - target.clientWidth : target.scrollHeight - target.clientHeight;
      if (direction < 0 ? start > 1 : start < room - 1) return;
    }
    const now = performance.now();
    if (!pages[currentPage + direction]) return;
    if (lastWheelPage.current.direction === direction && now - lastWheelPage.current.at < 240) return;
    lastWheelPage.current = { at: now, direction };
    changePage(direction);
  };
  const openStory = (article: Headline) => {
    returnHeadline.current = article.key;
    setWidgetIndex(widgets.indexOf("news"));
    setZone("widgets");
    setStory(article);
    setWidget("news");
  };
  const openQuickPage = (page: QuickPage | null) => { setQuickPage(page); setWidget("audio"); };
  const closeWidget = () => { setStory(null); setQuickPage(null); setWidget(null); };

  useInput((a) => {
    if (a === "home") return leave();
    if (widget) return "silent";
    if (a === "b" && !browsing) {
      if (!draftOrder) return leave();
      restoreWidget(fullOrder, focusedWidget);
      return setDraftOrder(null);
    }
    if (a === "lb" || a === "rb") return browsing ? "silent" : changePage(a === "lb" ? -1 : 1);
    if (at === "widgets") {
      if (a === "y" && !draftOrder && enabledWidgets.length > 1) {
        container.current?.focus({ preventScroll: true });
        return setDraftOrder(fullOrder);
      }
      // Y, which picked the widget up, also puts it down.
      if (draftOrder && (a === "a" || a === "y")) {
        if (draftOrder.some((id, position) => id !== fullOrder[position])) {
          const before = useStore.getState().settings;
          const widgetOrder = draftOrder.slice();
          // A move within page one moves the shared slot. A deliberate move of
          // Notifications to page two makes the new arrangement independent.
          if (standIn && widgetOrder.indexOf("notifications") < widgetsPerPage) {
            const d = widgetOrder.indexOf("discord"), n = widgetOrder.indexOf("notifications");
            [widgetOrder[d], widgetOrder[n]] = ["notifications", "discord"];
          }
          const pending = patchAster({ widgetOrder });
          const attempted = useStore.getState().settings;
          void pending.catch(() => {
            if (useStore.getState().settings === attempted) {
              useStore.setState({ settings: before });
              restoreWidget(fullOrder, focusedWidget);
            }
            toast(t("Could not save settings"), "warn");
          });
        }
        return setDraftOrder(null);
      }
      const cards = Array.from(activePage()?.querySelectorAll<HTMLElement>("[data-widget]") ?? []);
      const card = cards[wi];
      const controls = widgetControls(card);
      const controlIndex = controls.findIndex((control) => control === hostDocument.activeElement);
      const currentControl = controls[controlIndex];
      if (browsing) {
        if (a === "b") { setInside(null); card?.focus({ preventScroll: true }); return; }
        if (a === "a") return currentControl?.click();
        if (a === "left" || a === "right") {
          const target = controls[(controlIndex < 0 ? 0 : controlIndex) + (a === "left" ? -1 : 1)];
          return target ? target.focus({ preventScroll: true }) : "edge";
        }
        if (a === "menu") return setWidget(focusedWidget);
        return a === "up" || a === "down" ? "edge" : "silent";
      }
      if (!draftOrder && a === "a" && pagedFocus) {
        const selected = card?.querySelector<HTMLButtonElement>(".cc-news-pages > button:focus");
        if (selected) return selected.click();
        return setInside({ id: focusedWidget, locked: true });
      }
      const widgetNavigation = a === "a" || a === "up" || a === "down" || a === "left" || a === "right";
      if (!draftOrder && widgetNavigation && !currentControl && controls.length &&
          (hostDocument.activeElement === card || !card?.contains(hostDocument.activeElement))) {
        focusWidget();
        return;
      }
      if (a === "up" || a === "down" || a === "left" || a === "right") {
        if (!draftOrder && !paging && currentControl) {
          const target = focusedWidget === "music" ? nextMusicControl(controls, currentControl, a)
            : controls[nextWidget(controls, controlIndex, a)];
          if (target) return target.focus({ preventScroll: true });
        }
        const next = nextWidget(cards, wi, a, !!draftOrder);
        if (next < 0) {
          if (a === "left" || a === "right") {
            const visiblePage = activePage();
            const columns = visiblePage ? getComputedStyle(visiblePage).gridTemplateColumns.split(/\s+/).length : 1;
            const nextPage = currentPage + (a === "left" ? -1 : 1);
            const peerCount = pages[nextPage]?.length ?? 0;
            if (!peerCount) return "edge";
            const row = Math.min(Math.floor(wi / columns), Math.floor((peerCount - 1) / columns));
            return choosePage(nextPage, row * columns + (a === "left" ? columns - 1 : 0));
          }
          return !draftOrder && a === "down" ? setZone("actions") : "edge";
        }
        if (draftOrder) {
          const from = draftOrder.indexOf(widgets[wi]);
          const to = draftOrder.indexOf(widgets[next]);
          const moved = draftOrder.slice();
          [moved[from], moved[to]] = [moved[to], moved[from]];
          setDraftOrder(moved);
        } else if (card) {
          (closestWidgetControl(cards[next], paging ? card : currentControl ?? card, a) ?? cards[next]).focus({ preventScroll: true });
        }
        return setWidgetIndex(next);
      }
      if (!draftOrder && a === "a" && currentControl) {
        currentControl.click();
        return;
      }
      if (!draftOrder && (a === "a" || a === "menu")) {
        if (focusedWidget === "news") returnHeadline.current = currentHeadline(controls)?.dataset.headlineKey ?? null;
        return setWidget(focusedWidget);
      }
      return "silent";
    }
    if (a === "left" || a === "right") {
      const next = i + (a === "left" ? -1 : 1);
      if (next < 0 || next >= items.length) return "edge";
      setArmed(null);
      return setIndex(next);
    }
    if (a === "up") {
      if (!widgets.length) return "edge";
      setArmed(null);
      return setZone("widgets");
    }
    if (a === "a") return activate(items[i]);
    return "silent";
  }, CENTER_PRIORITY, centerPresent);

  const pageHints: Hint[] = pages.length > 1 ? [[["lb", "rb"], "Widget pages", true]] : [];
  const widgetsHint: Hint[] = enabledWidgets.length > 1 ? [["y", "Reorder widgets"]] : [];
  const pinnedHint: Hint = ["x", "Reorder pinned controls"];
  const widgetControlHints: Hint[] = [["a", "Select"], ["menu", "Expand"], ["b", "Close"]];
  const editorHints: Hint[] = [...pageHints, ["dpad", "Move"], ["a", "Confirm"], ["b", "Cancel"]];
  const browseHints: Hint[] = [["a", focusedWidget === "news" ? "Read article" : "Achievements"], ["menu", "Expand"], ["b", "Back"]];
  const hintItems: Hint[] = draftOrder ? editorHints : browsing ? browseHints : at === "widgets" && pagedFocus ? [
    // Andrea, 14 Dec: «Expand» shows as soon as the widget is in focus, not only once inside it.
    ...pageHints, ...widgetsHint, paging ? browseHints[0] : ["a", "Browse"], ["menu", "Expand"], ["b", "Close"],
  ] : at === "widgets" ? [
    ...pageHints, ...(focusedWidget === "audio" && hasControlFocus ? [pinnedHint] : []), ...widgetsHint,
    ...(hasControlFocus ? widgetControlHints
      : focusedWidget === "weather" || focusedWidget === "notifications" ? widgetControlHints.slice(1)
      : [["a", "Expand"], ["b", "Close"]] as Hint[]),
  ] : [...pageHints, ["a", armed ? "Confirm" : "Select"], ["b", "Close"]];
  const hintReserve: Hint[][] = [
    [...pageHints, ...(enabledWidgets.includes("audio") ? [pinnedHint] : []), ...widgetsHint, ...widgetControlHints],
    editorHints, browseHints,
  ];
  useHints(hintItems, CENTER_PRIORITY, !widget && centerPresent);

  const news = widget === "news";
  const lift = reducedMotion ? 0 : 6;
  const preference = { reduced: !!reducedMotion };
  const movement = { reduced: !!reducedMotion, direction: pageDirection };
  const played = run ? Math.max(0, Math.floor((now.getTime() / 1000 - run.startedAt) / 60)) : 0;
  return (
    <>
    <motion.div ref={container} tabIndex={-1} className="cc-wrap cc-fullscreen is-open" role="dialog" aria-modal="true" aria-label={t(news ? "News" : "Control Center")}
      onWheel={scrollPage}
      inert={!centerPresent || guiding} initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
      transition={{ duration: reducedMotion ? .12 : .24 }}
      onAnimationComplete={(target) => {
        if (centerPresent && typeof target === "object" && !Array.isArray(target) && target.opacity === 1) {
          container.current?.setAttribute("data-covers-background", "");
        }
      }}>
      {/* Opens like a phone's notification shade, from below: the content rises while it fades in,
          and on closing it sinks back down while it fades out. The scrim only fades. */}
      <motion.div className="cc-rise" initial={{ y: reducedMotion ? 0 : "6vh" }} animate={{ y: 0 }}
        exit={{ y: reducedMotion ? 0 : "6vh", transition: { duration: .22, ease: [.4, 0, .9, .6] } }}
        transition={{ duration: reducedMotion ? 0 : .36, ease: [.2, .8, .25, 1] }}>
      <AnimatePresence initial={false} mode="wait" custom={preference}>
      <CenterScene key={widget ?? "dashboard"} news={news} preference={preference}
        restoreFocus={() => { if (!widget && at === "widgets") focusWidget(); }}>
        {!news && <header className="cc-top">
          <div className="cc-now">
            {!widget && <div className="cc-pages-row">
              {pages.length > 1 && <nav className="cc-pages" aria-label={t("Widget pages")}>
                {pages.map((_, index) => <button key={index} type="button" data-cc-page={index}
                  tabIndex={-1}
                  aria-current={currentPage === index ? "page" : undefined}
                  aria-label={t("Widget page {page} of {total}", { page: index + 1, total: pages.length })}
                  onMouseDown={(event) => event.preventDefault()}
                  onClick={() => choosePage(index)} />)}
              </nav>}
              <ControllerBatteries />
            </div>}
            {game && run?.detected && !enabledWidgets.includes("activity") && <span className="cc-current-session"><span className="live-dot" />{game.name}
              {isGame(game) && Number.isFinite(played) && <span className="cc-dim">{t("{n} min this session", { n: played })}</span>}</span>}
          </div>
          <div className="cc-status">
            {quick?.wifi && <WifiStatus wifi={quick.wifi} />}
            <ShellHeaderStatus now={now} weather={shellWeather} power={power} />
          </div>
        </header>}
        <div className={news ? "cc-workspace cc-news-workspace" : widget ? "cc-workspace" : "cc-workspace cc-dashboard-workspace"}>
          {widget ? <WidgetPageContent key={widget} id={widget} article={story} recentId={recentId} back={closeWidget} leave={leave}
            device={device} quickPage={quickPage} /> :
            widgets.length > 0 && <SetupScroll layoutScroll label={t("Widgets")} className="cc-dashboard-viewport" frameClassName="is-panel-list cc-dashboard-frame">
            <div className="cc-dashboard-pages" ref={dashboard}>
            <AnimatePresence initial={false} custom={movement}>
            <DashboardPage key={currentPage} movement={movement} orderLocked={!!draftOrder}
              className={"cc-widgets" + (draftOrder ? " is-reordering" : "") + (pages.length > 1 ? " is-paged" : "")}>
              {widgets.map((id, n) => (
                <motion.section key={id} data-widget={id} data-guide-target={n === 0 ? "cc-expand" : n === 1 ? "cc-order" : undefined} data-ui-click={draftOrder ? undefined : ""} tabIndex={-1} aria-label={t(id === "activity" ? activityTitle : WIDGET_TITLES[id])}
                  layout={!reducedMotion && draftOrder ? "position" : false}
                  animate={{ scale: !reducedMotion && draftOrder && n === wi ? 1.028 : 1, y: draftOrder && n === wi ? -lift : 0 }}
                  transition={{ layout: widgetMove, scale: widgetMove, y: widgetMove }}
                  className={`cc-widget cc-widget-${id} ${at === "widgets" && n === wi && (draftOrder || (widgetFocus?.id === id && widgetFocus.part === "card")) ? "is-focused" : ""}${draftOrder && n === wi ? " is-picked" : ""}${paging && inside.id === id ? " is-inside" : ""}`}
                  onFocus={(event) => {
                    if (draftOrder) return;
                    const control = event.target.dataset.ccWidgetControl;
                    if (control) rememberedControls.current[id] = control;
                    setWidgetFocus({ id, part: control ? "control" : "card" });
                    setWidgetIndex(n);
                    setZone("widgets");
                  }}
                  onBlur={(event) => {
                    if (!event.currentTarget.contains(event.relatedTarget)) setWidgetFocus((focus) => focus?.id === id ? null : focus);
                  }}
                  onMouseDown={(event) => {
                    if (id === "news" && !(event.target as Element).closest?.("button") && widgetControls(event.currentTarget).length) {
                      event.preventDefault();
                    }
                  }}
                  onClick={(event) => {
                    if (draftOrder || (event.target as Element).closest?.("button, a, input")) return;
                    if (id === "news") returnHeadline.current = currentHeadline(widgetControls(event.currentTarget))?.dataset.headlineKey ?? null;
                    setWidgetIndex(n);
                    setZone("widgets");
                    setWidget(id);
                  }}>
                  {id !== "weather" && <header className="cc-card-heading"><h2>{t(id === "activity" ? activityTitle : WIDGET_TITLES[id])}</h2></header>}
                  <div className="cc-widget-controls" inert={!!draftOrder}>
                    <WidgetPreview recentId={recentId} selectRecent={setRecentId}
                      openRecent={(id) => { setRecentId(id); setWidgetIndex(n); setZone("widgets"); setWidget("activity"); }} id={id} active={!draftOrder && at === "widgets" && n === wi && ((id !== "discord" && id !== "steamFriends") || (!widget && centerPresent))} leave={leave}
                      inside={paging && inside.id === id} shownHeadline={shownHeadline}
                      onPaged={(value) => setPaged((known) => !!known[id] === value ? known : { ...known, [id]: value })}
                      expand={() => setWidget(id)} openArticle={openStory} device={device} openQuickPage={openQuickPage} />
                  </div>
                </motion.section>
              ))}
            </DashboardPage>
            </AnimatePresence>
            </div></SetupScroll>}
        </div>
        <footer className="cc-footer">
          <div className="cc-control-band">
            {!widget && <div className="cc-row">
              {items.map((item, n) => <button type="button" key={item.id} data-guide-target={"cc-" + item.id}
                className={`cc-item ${!widget && at === "actions" && n === i ? "is-focused" : ""} ${item.danger ? "danger" : ""} ${armed === item.id ? "is-armed" : ""}`}
                aria-label={item.label}
                onFocus={() => { setIndex(n); setZone("actions"); }}
                onClick={() => { setWidget(null); setZone("actions"); setIndex(n); activate(item); }}>
                <span className="cc-icon">{item.mode ? <ModeIcon mode={item.mode} /> : <Icon id={item.icon ?? item.id} />}</span>
                <span className="cc-action-tooltip" aria-hidden="true">{armed === item.id ? t("Press A again") : item.label}</span>
              </button>)}
            </div>}
            <HintBar singleLine reserve={widget ? undefined : hintReserve} />
          </div>
        </footer>
      </CenterScene>
      </AnimatePresence>
      </motion.div>
    </motion.div>
    {guiding && <FirstVisitGuide hostDocument={hostDocument} priority={CENTER_PRIORITY + 1}
      steps={steps} index={step}
      onAdvance={() => step === steps.length - 1 ? guide.finish() : guide.setIndex(step + 1)}
      onBack={() => step === 0 ? guide.finish() : guide.setIndex(step - 1)} />}
    </>
  );
}
