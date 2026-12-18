import { useState } from "react";
import { t } from "../i18n";
import { stageText } from "../locales/now-playing-stage";
import { PanelList, type PanelRow } from "./PanelList";
import { stageEffects, type StageEffect } from "./NowPlayingVisuals";

export const layoutOptions = [
  ["standard", "Full layout"], ["noClock", "Hide clock"], ["clockOnly", "Clock only"], ["effectOnly", "Effect only"],
] as const;
export const coverOptions = [["default", "Large"], ["small", "Small"], ["hidden", "Hidden"]] as const;
const elements = [
  ["title", "Track title"], ["artist", "Artist"], ["controls", "Playback controls"],
  ["clock", "Clock"], ["weather", "Weather"],
] as const;
type Element = typeof elements[number][0];
export type NowPlayingOptions = Record<Element, boolean> & {
  effect: StageEffect;
  layout: typeof layoutOptions[number][0];
  cover: typeof coverOptions[number][0];
};
type Page = "main" | "effect" | "layout" | "cover";
const storageKey = "aster.nowPlaying.stage";
const defaults: NowPlayingOptions = {
  effect: "particleTunnel", layout: "standard", cover: "default",
  title: true, artist: true, controls: true, clock: true, weather: false,
};
const optionKey = <T extends string>(entries: readonly (readonly [T, string])[], value: T | undefined, fallback: T): T =>
  entries.some(([id]) => id === value) ? value! : fallback;

export function readNowPlayingOptions(): NowPlayingOptions {
  try {
    const stored = JSON.parse(localStorage.getItem(storageKey) ?? "{}") as Partial<NowPlayingOptions> | null;
    return {
      effect: optionKey(stageEffects, stored?.effect, defaults.effect),
      layout: optionKey(layoutOptions, stored?.layout, defaults.layout),
      cover: optionKey(coverOptions, stored?.cover, defaults.cover),
      title: stored?.title !== false,
      artist: stored?.artist !== false,
      controls: stored?.controls !== false,
      clock: stored?.clock !== false,
      weather: stored?.weather === true,
    };
  } catch { return defaults; }
}

/** Keeps a choice made on the stage itself (effect, layout, cover), so Music opens with the last one. */
export function saveNowPlayingOptions(patch: Partial<NowPlayingOptions>) {
  try { localStorage.setItem(storageKey, JSON.stringify({ ...readNowPlayingOptions(), ...patch })); } catch { /* storage unavailable */ }
}

const optionLabel = <T extends string>(entries: readonly (readonly [T, string])[], value: T) =>
  stageText(entries.find(([id]) => id === value)?.[1] ?? value);

export function NowPlayingPreferences({ onClose }: { onClose: () => void }) {
  const [page, setPage] = useState<Page>("main");
  const [options, setOptions] = useState(readNowPlayingOptions);
  const update = (patch: Partial<NowPlayingOptions>) => {
    setOptions((previous) => {
      const next = { ...previous, ...patch };
      try { localStorage.setItem(storageKey, JSON.stringify(next)); } catch {}
      return next;
    });
  };
  function choices<T extends "effect" | "layout" | "cover">(key: T, entries: readonly (readonly [NowPlayingOptions[T], string])[]): PanelRow[] {
    return entries.map(([id, label]) => ({
      id, label: stageText(label), value: options[key] === id ? t("Selected") : undefined,
      run: () => { update({ [key]: id }); setPage("main"); },
    }));
  }
  const rows: PanelRow[] = page === "effect" ? choices("effect", stageEffects) : page === "layout" ? choices("layout", layoutOptions) :
    page === "cover" ? choices("cover", coverOptions) : [
      { id: "effect", label: stageText("Visualizer effect"), value: optionLabel(stageEffects, options.effect), run: () => setPage("effect") },
      { id: "layout", label: stageText("Layout"), value: optionLabel(layoutOptions, options.layout), run: () => setPage("layout") },
      { id: "cover", label: stageText("Cover size"), value: optionLabel(coverOptions, options.cover), run: () => setPage("cover") },
      ...elements.map(([id, label]) => ({ id, label: stageText(label), value: t(options[id] ? "On" : "Off"),
        run: () => update({ [id]: !options[id] }) })),
    ];
  const headings: Record<Page, string> = { main: "Visualizer options", effect: "Visualizer effect", layout: "Layout", cover: "Cover size" };
  return <PanelList key={page} title={stageText(headings[page])} rows={rows} themedScroll
    onClose={page === "main" ? onClose : () => setPage("main")} />;
}