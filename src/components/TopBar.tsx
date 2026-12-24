import { useMusic } from "../music";
import { useMusicBeat } from "../musicBeat";
import { Activities } from "./Activities";
import { BatteryMeter } from "./BatteryMeter";
import { useLayoutEffect, useRef } from "react";
import { tabName, tabOptions, tabsFor } from "../aster";
import { useInterfaceAccent } from "../artworkAccent";
import { dateText, timeText } from "../clock";
import { AccentedAsterLogo } from "./AccentedAsterLogo";
import { useUserMusicAudible } from "../userMusicPlayback";
import { useHomeIntro } from "../homeIntro";
import { AnimatePresence } from "motion/react";
import { useEffect, useState } from "react";
import { api } from "../api";
import { t } from "../i18n";
import { gameById, gamesRunning, hasEmulatedGames, useStore, type View } from "../store";
import { useServiceLinks } from "../serviceLinks";
import type { Power } from "../types";
import { TopBarWeather, type ShellWeather } from "./TopBarWeather";
import { SectionIcon, SectionNavigation } from "./SectionNavigation";
import { SectionRibbonOutlet } from "./SectionRibbon";

export { timeText } from "../clock";

export const tabOrder = (): View[] => {
  const state = useStore.getState();
  return tabsFor(state.settings, state.accounts, useServiceLinks.getState(), hasEmulatedGames(state)).map((tab) => tab.id);
};

export function useClock(every = 5000) {
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    const t = setInterval(() => setNow(new Date()), every);
    return () => clearInterval(t);
  }, [every]);
  return now;
}

function ClockStatus({ now }: { now: Date }) {
  const timeFormat = useStore((s) => s.settings?.aster?.timeFormat);
  const dateFormat = useStore((s) => s.settings?.aster?.dateFormat);
  const showSeconds = useStore((s) => s.settings?.aster?.showSeconds);
  const locale = useStore((s) => s.settings?.language || undefined);
  const showDate = useStore((s) => s.settings?.aster?.showDate);
  return (
    <span className="shell-clock">
      <time className="clock" dateTime={now.toISOString()}>{timeText(now, timeFormat, showSeconds)}</time>
      {showDate && <time className="shell-date" dateTime={dateText(now, "iso")}>{dateText(now, dateFormat, locale)}</time>}
    </span>
  );
}

function usePower() {
  const [power, setPower] = useState<Power | null>(null);
  useEffect(() => {
    const read = () => api.powerStatus().then(setPower).catch(() => {});
    read();
    const t = setInterval(read, 30000);
    return () => clearInterval(t);
  }, []);
  return power;
}

function Battery({ power }: { power: Power }) {
  const pct = power.percent ?? null;
  const low = pct !== null && pct <= 20 && !power.charging;
  return (
    <span className={`battery ${low ? "low" : ""} ${power.charging ? "charging" : ""}`}>
      {pct !== null && <span className="battery-pct">{pct}%</span>}
      <BatteryMeter fill={pct} charging={power.charging} />
    </span>
  );
}

export function ShellHeaderStatus({ now, weather, power }: { now: Date; weather?: ShellWeather; power?: Power | null }) {
  const showWeather = useStore((state) => state.settings?.aster?.showClockWeather !== false);
  return (
    <div className="topbar-clock">
      {power?.hasBattery && <Battery power={power} />}
      <ClockStatus now={now} />
      {showWeather && <TopBarWeather weather={weather} />}
    </div>
  );
}

/** The game started last, and how many more are running. Apps stay out of it. */
function RunningPill() {
  const running = useStore((s) => s.running);
  const games = useStore((s) => s.games);
  const now = useClock();
  const list = gamesRunning({ running, games }).filter((r) => r.detected);
  const latest = list[list.length - 1];
  const game = gameById(latest?.id ?? null);
  if (!latest || !game) return null;
  const min = Math.max(0, Math.floor((now.getTime() / 1000 - latest.startedAt) / 60));
  return (
    <span className="running-pill">
      <span className="live-dot" />
      <span className="running-name">{game.name}</span>
      <span className="running-time">{t("{n} min", { n: min })}</span>
      {list.length > 1 && <span className="running-time">+{list.length - 1}</span>}
    </span>
  );
}

export function TopBar({ weather, navigationAvailable, navigationOpen, navigationClosing, selection, openNavigation, closeNavigation, selectSection, navigationExit, controlCenterShortcut }: {
  weather?: ShellWeather;
  navigationAvailable: boolean;
  navigationOpen: boolean;
  navigationClosing: boolean;
  controlCenterShortcut: boolean;
  selection: View | null;
  openNavigation: () => void;
  closeNavigation: () => void;
  selectSection: (view: View) => void;
  navigationExit: () => void;
}) {
  const view = useStore((s) => s.view);
  const settings = useStore((s) => s.settings);
  const accounts = useStore((s) => s.accounts);
  const links = useServiceLinks();
  const accent = useInterfaceAccent();
  const smile = useHomeIntro((state) => state.smile);
  const gaze = useHomeIntro((state) => state.gaze);
  const navigationStage = useHomeIntro((state) => state.navigationStage);
  const listening = useUserMusicAudible();
  const bpm = useMusic(state => state.playing ? state.queue[state.index]?.bpm : null);
  const track = useMusic(state => state.playing ? state.queue[state.index]?.path ?? null : null);
  const beat = useMusicBeat(listening, bpm, track);
  const emulated = useStore(hasEmulatedGames);
  const tabs = tabsFor(settings, accounts, links, emulated);
  const brand = useRef<HTMLButtonElement>(null);
  const slot = useRef<HTMLDivElement>(null);
  const current = tabs.find((entry) => entry.id === view) ?? tabOptions(settings, accounts, links, emulated).find((entry) => entry.id === view);
  const demo = navigationStage === "icons";
  const hideCurrent = navigationOpen || navigationClosing || demo;
  const demoTabs = demo && !tabs.some((entry) => entry.id === "home")
    ? [{ id: "home" as const, icon: "home", label: "Home", visible: true, available: true }, ...tabs] : tabs;
  const now = useClock(settings?.aster?.showSeconds ? 1000 : 5000);
  const power = usePower();

  useLayoutEffect(() => {
    const anchor = slot.current;
    const mascot = brand.current?.querySelector(".accented-aster-logo-head");
    const icon = anchor?.querySelector(".active-section .section-icon");
    if (!anchor || !mascot || !icon) return;
    const positionDivider = () => {
      const paintedIcon = icon.firstElementChild;
      if (!paintedIcon) return;
      const painted = paintedIcon.getBoundingClientRect();
      const between = (mascot.getBoundingClientRect().right + painted.left) / 2;
      anchor.style.setProperty("--section-divider-center", `${between - anchor.getBoundingClientRect().left}px`);
      anchor.style.setProperty("--section-icon-trailing-space", `${icon.getBoundingClientRect().right - painted.right}px`);
    };
    positionDivider();
    const resize = new ResizeObserver(positionDivider);
    resize.observe(anchor);
    resize.observe(mascot);
    resize.observe(icon);
    return () => resize.disconnect();
  }, [current?.icon]);

  return (
    <header className="topbar" data-intro-navigation={navigationStage ?? undefined}>
      <button ref={brand} className="aster-brand" type="button" onClick={openNavigation} disabled={!navigationAvailable}
        aria-label={t("Navigation menu")} aria-expanded={navigationOpen} data-guide-target="navigation-brand">
        <AccentedAsterLogo className="aster-brand-icon" accent={accent} alt="" gestures smile={smile} gaze={gaze} listening={listening} bpm={bpm} beat={beat} />
      </button>
      <div className="section-navigation-slot" ref={slot}>
        {current && <span className="active-section-divider" aria-hidden="true" data-hidden={hideCurrent || undefined} />}
        {current && <button type="button" className="tab is-active is-compact active-section" title={tabName(current)}
          aria-label={tabName(current)} aria-current="page" data-hidden={hideCurrent || undefined}
          disabled={!navigationAvailable} onClick={openNavigation}>
          <SectionIcon kind={current.icon} />
        </button>}
        <SectionRibbonOutlet active={!navigationOpen && !navigationClosing && !navigationStage} />
        {demo && <div className="home-intro-sections" data-intro-sections aria-hidden="true">
          {demoTabs.map(tab => <span key={tab.id} data-section-id={tab.id}><SectionIcon kind={tab.icon} /></span>)}
        </div>}
        <AnimatePresence custom={selection} onExitComplete={() => {
          slot.current?.querySelector<HTMLDialogElement>(".section-navigation-dialog[open]")?.close();
          navigationExit();
        }}>
          {navigationOpen && <SectionNavigation key="navigation" slot={slot} tabs={tabs} current={view} controlCenterShortcut={controlCenterShortcut}
            onSelect={selectSection} onClose={closeNavigation} />}
        </AnimatePresence>
      </div>
      <div className="status aster-main-status">
        <Activities active={navigationAvailable && !navigationOpen && !navigationClosing && !navigationStage} />
        <RunningPill />
        <ShellHeaderStatus now={now} weather={weather} power={power} />
      </div>
    </header>
  );
}
