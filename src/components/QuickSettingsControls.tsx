import { PinOutline } from "./ShortcutGlyph";
import { sliderSound } from "../sound";
import { useScreenEntry } from "../motion";
import { motion, useReducedMotion } from "motion/react";
import { useEffect, useRef, useState, type RefObject } from "react";
import { invoke } from "@tauri-apps/api/core";
import { isTauri } from "../api";
import { useDeviceControls } from "../useDeviceControls";
import { patchAster, visibleWidgets } from "../aster";
import { useGridColumns } from "../hooks";
import { errorText, language, t } from "../i18n";
import { useInput } from "../input";
import { sliderJump } from "../rightStick";
import { isControlCenterDetached } from "../controlCenterWindow";
import { saveSettings, toast, useStore, resumeGameWindow } from "../store";
import type { AudioDeviceKind, AudioEndpoint, AudioEndpoints, Quick } from "../types";
import { AsterIcon } from "./AsterIcon";
import { useNvidiaControls } from "./nvidiaControls";
import { useRadeonControls, type RadeonScale } from "./amdControls";
import { lsLabel, triggerLosslessToggle, useLosslessScaling } from "./losslessScaling";
import { DisplayModeConfirmation, useDisplayControls } from "./DisplayModePanel";
import { FilterRibbon } from "./FilterRibbon";
import { useHints, type Hint } from "./Hints";
import { SpeakerTestPanel } from "./SpeakerTestPanel";
import { isPowerControl, usePowerControls } from "../usePowerControls";
import { ScrollingText } from "./ScrollingText";
import { SettingsShortcutIcon } from "./SettingsShortcutIcon";
import { PreferenceDropdown, type PreferenceOption, type PreferenceTrigger } from "./PreferenceDropdown";
import { SystemMonitor } from "./SystemMonitor";
import { VolumeSlider } from "./VolumeSlider";
import "./quick-settings-board.css";

type Channel = "volume" | "microphone" | "brightness";
type Base = { id: string; label: string; icon: string; detail?: string };
type Level = Base & { kind: "level"; value: number; scale?: RadeonScale; set: (value: number) => void; adjust: (direction: -1 | 1) => void };
type Toggle = Base & { kind: "toggle"; checked: boolean; run: () => void };
type Action = Base & { kind: "action"; run: () => void };
type Choice = Base & { kind: "choice"; onOpen?: () => void; value: string; options: readonly PreferenceOption[]; select: (id: string) => void };
type Control = Level | Toggle | Action | Choice;
type LeaveCenter = (action: () => void, restore?: boolean, showMain?: boolean) => void;
type Group = "display" | "sound" | "performance" | "amd" | "nvidia" | "lossless";
export type QuickPage = "speakers" | "system";
export type QuickDevice = {
  quick: Quick | null;
  audio: AudioEndpoints | null;
  setLevel: (key: Channel, value: number, relative?: boolean) => void;
  selectAudio: (kind: AudioDeviceKind, id: string) => void;
  selectSpatialAudio: (id: string) => void;
};

declare module "../types" {
  interface AsterSettings { quickPins?: string[] }
}

const MAX_PINS = 6;
const DEFAULT_PINS = ["volume", "microphone", "brightness", "speakers", "system", "power"];
const retiredPins = new Set(["theme", "accent", "hero", "trailer", "ambient", "compact", "date", "clock", "amd"]);
const tileSpring = { type: "spring", stiffness: 435, damping: 34, mass: .7 } as const;

function commit(pending: Promise<void>) {
  void pending.catch((error) => toast(errorText(error), "warn"));
}

function updatePins(pins: string[]) {
  commit(patchAster({ quickPins: pins }));
}

function usePins() {
  const stored = useStore((state) => state.settings?.aster?.quickPins);
  return stored ? [...new Set(stored.map((id) => id === "mute" ? "microphone" : id).filter((id) => !retiredPins.has(id)))] : DEFAULT_PINS;
}

function visiblePins(ids: string[], options: Control[]) {
  const available = new Map(options.map((control) => [control.id, control]));
  return ids.flatMap((id) => {
    const control = available.get(id);
    return control ? [control] : [];
  }).slice(0, MAX_PINS);
}

function endpointChoice(kind: AudioDeviceKind, options: AudioEndpoint[], selected: string | null | undefined,
  select: QuickDevice["selectAudio"]): Choice[] {
  if (!options.length) return [];
  return [{ id: `audio-${kind}`, label: t(kind === "output" ? "Audio output" : "Audio input"),
    icon: kind === "output" ? "audioOutput" : "micInput", kind: "choice",
    value: selected ?? "", detail: options.find(({ id }) => id === selected)?.name,
    options: options.map(({ id, name }) => ({ id, label: name })),
    select: (id) => { if (id !== selected && options.some((device) => device.id === id)) select(kind, id); },
  }];
}

type DisplayControls = ReturnType<typeof useDisplayControls>;
const displayPins = new Set(["display-output", "display-monitor", "resolution", "refresh", "hdr"]);

function displayChoice(id: string, label: string, icon: string, control: DisplayControls["resolution"]): Choice[] {
  return control ? [{ id, label, icon, kind: "choice", ...control,
    detail: control.options.find(({ id }) => id === control.value)?.label }] : [];
}

function deviceLevel(channel: Channel, label: string, icon: string, value: number | null | undefined, set: QuickDevice["setLevel"]): Level[] {
  return value == null ? [] : [{
    id: channel, label: t(label), icon, kind: "level", value,
    set: (next) => set(channel, next), adjust: (direction) => set(channel, direction, true),
  }];
}

function useOptions({ quick, audio, selectAudio, selectSpatialAudio, setLevel }: QuickDevice, openPage: (page: QuickPage) => void,
  display: DisplayControls, details = false, host?: RefObject<HTMLElement | null>, leave?: LeaveCenter): Record<Group, Control[]> {
  const settings = useStore((state) => state.settings);
  const prefs = settings?.aster;
  const savedPins = usePins();
  const power = usePowerControls(isTauri && (details || savedPins.some(isPowerControl)), host);
  const radeon = useRadeonControls(details || savedPins.some((id) => id.startsWith("amd:")));
  const nvidia = useNvidiaControls(details || savedPins.some((id) => id.startsWith("nvidia:")));
  const lossless = useLosslessScaling(details || savedPins.some((id) => id.startsWith("lossless:")));
  const hdr = display.hdr;
  const spatial = audio?.spatial;
  return {
    display: [
      ...deviceLevel("brightness", "Brightness", "displayBrightness", quick?.brightness, setLevel),
      // With one screen there is nothing to choose from here; Settings › Video shows both all the same.
      ...(display.monitor && display.monitor.options.length > 1 ? [
        ...displayChoice("display-output", t("Show Aster and games on"), "startupScreen", display.output),
        ...displayChoice("display-monitor", t("Display"), "startupScreen", display.monitor),
      ] : []),
      ...displayChoice("resolution", t("Display resolution"), "layoutFull", display.resolution),
      ...displayChoice("refresh", t("Refresh rate"), "refreshRate", display.refresh),
      ...(hdr ? [{ id: "hdr", label: "HDR", icon: "hdr", kind: "toggle" as const,
        checked: hdr.enabled, run: () => hdr.set(!hdr.enabled) }] : []),
    ],
    sound: [
      ...endpointChoice("output", audio?.outputs ?? [], audio?.currentOutput, selectAudio),
      ...(spatial ? [{
        id: "spatial-audio", label: t("Spatial audio"), icon: "audioWave", kind: "choice" as const,
        value: spatial.selected,
        detail: t(spatial.options.find(({ id }) => id === spatial.selected)?.label ?? "Other spatial audio format"),
        options: spatial.options.map(({ id, label }) => ({ id, label: t(label) })),
        select: selectSpatialAudio,
      }] : []),
      ...deviceLevel("volume", "Output volume", "systemVolume", quick?.volume, setLevel),
      ...endpointChoice("input", audio?.inputs ?? [], audio?.currentInput, selectAudio),
      ...deviceLevel("microphone", "Microphone level", "micLevel", audio?.microphone, setLevel),
      { id: "sounds", label: t("Interface sounds"), icon: "interfaceSounds", kind: "toggle", checked: !!settings?.sounds,
        run: () => commit(saveSettings({ sounds: !settings?.sounds })) },
      { id: "music", label: t("Background music"), icon: "music", kind: "toggle", checked: prefs?.interfaceMusic?.enabled !== false,
        run: () => commit(patchAster({ interfaceMusic: { ...prefs?.interfaceMusic, enabled: prefs?.interfaceMusic?.enabled === false } })) },
      { id: "speakers", label: t("Test speakers"), icon: "audioWave", kind: "action", run: () => openPage("speakers") },
    ],
    performance: [
      ...power,
      { id: "system", label: t("System monitor"), icon: "activity", kind: "action", run: () => openPage("system") },
    ],
    nvidia: nvidia.map((control) => control.toggle
      ? { ...control, icon: "video", kind: "toggle", checked: control.value === "1", run: () => control.select(control.value === "1" ? "0" : "1") }
      : { ...control, icon: "video", kind: "choice", detail: control.options.find(option => option.id === control.value)?.label }),
    amd: radeon.map((control) => control.kind === "toggle"
      ? { ...control, icon: "video", checked: control.value, run: () => control.set(!control.value) }
      : { ...control, icon: "video", kind: "level" }),
    lossless: lossless.status.installed ? [
      {
        id: "lossless:scale",
        label: lsLabel(lossless.status.scalingActive ? "Stop scaling" : "Scale now"),
        icon: "lossless",
        kind: "action",
        detail: lossless.status.scalingActive
          ? lsLabel("Active")
          : lossless.session?.running.detected
            ? lsLabel("Inactive")
            : lsLabel("Launch a game to scale"),
        run: () => {
          const targetActive = !lossless.status.scalingActive;
          const gameId = lossless.session?.running.detected ? lossless.session.game.id : undefined;
          if (targetActive && !gameId) return;
          const context = {
            profileName: lossless.selectedProfile,
            gameTitle: lossless.session?.game.name ?? null,
            gameDir: lossless.session?.game.installDir ?? null,
          };
          if (!targetActive) {
            void triggerLosslessToggle(0, false, undefined, context);
            leave?.(() => {}, true);
            return;
          }
          if (!isControlCenterDetached() && gameId) {
            const runEnable = () => {
              void (async () => {
                await resumeGameWindow(gameId);
                await triggerLosslessToggle(600, true, gameId, context);
              })();
            };
            if (leave) leave(runEnable, false);
            else runEnable();
            return;
          }
          if (leave) {
            leave(() => {
              void triggerLosslessToggle(500, true, gameId, context);
            }, true);
          } else {
            void triggerLosslessToggle(500, true, gameId, context);
          }
        },
      },
      ...lossless.quickControls.map((control): Control => control.kind === "toggle"
        ? { id: control.id, label: control.label, icon: "lossless", kind: "toggle", checked: control.value, run: () => control.set(!control.value) }
        : control.kind === "choice"
          ? { id: control.id, label: control.label, icon: "lossless", kind: "choice", value: control.value, options: control.options,
              detail: control.options.find((option) => option.id === control.value)?.label, select: control.select }
          : { id: control.id, label: control.label, icon: "lossless", kind: "level", value: control.value, scale: control.scale, set: control.set, adjust: control.adjust }),
    ] : [],
  };
}

function PinMark({ label }: { label: string }) {
  return <span className="cc-quick-pin-mark" title={label} aria-label={label} role="img">
    <svg aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinejoin="round" strokeLinecap="round">
      <PinOutline />
    </svg>
  </span>;
}

type SystemUsage = { cpu: number | null; memory: number | null; gpu: number | null };

function SystemGlance() {
  const box = useRef<HTMLSpanElement>(null);
  const [visible, setVisible] = useState(false);
  const [usage, setUsage] = useState<SystemUsage>();
  useEffect(() => {
    if (!isTauri || !box.current) return;
    const observer = new IntersectionObserver(([entry]) => setVisible(entry.isIntersecting));
    observer.observe(box.current);
    return () => observer.disconnect();
  }, []);
  useEffect(() => {
    if (!visible) return;
    let current = true;
    let pending = false;
    const refresh = async () => {
      if (document.hidden || pending) return;
      pending = true;
      try {
        const value = await invoke<SystemUsage>("system_monitor_glance");
        if (current && value) setUsage(value);
      } catch { /* The device may not publish these counters. */ }
      finally { pending = false; }
    };
    void refresh();
    document.addEventListener("visibilitychange", refresh);
    const timer = window.setInterval(refresh, 2000);
    return () => {
      current = false;
      document.removeEventListener("visibilitychange", refresh);
      window.clearInterval(timer);
    };
  }, [visible]);
  const percent = (number: number | null | undefined) => number != null && Number.isFinite(number)
    ? `${Math.round(Math.max(0, Math.min(100, number)))}%`
    : "–";
  return <span ref={box} className="cc-quick-glance">
    {usage && <><span>CPU <b>{percent(usage.cpu)}</b></span><span>RAM <b>{percent(usage.memory)}</b></span><span>GPU <b>{percent(usage.gpu)}</b></span></>}
  </span>;
}

function useQuickChoice(controls: Control[], root: RefObject<HTMLDivElement | null>, priority: number, active: boolean) {
  const [id, setId] = useState<string>();
  const [optionFocus, setOptionFocus] = useState("");
  const selection = controls.find((control): control is Choice => control.kind === "choice" && control.id === id);
  const dismiss = () => {
    setId(undefined);
    if (id) root.current?.querySelector<HTMLElement>(`[data-quick-option="${CSS.escape(id)}"]`)?.focus({ preventScroll: true });
    return "silent" as const;
  };
  const apply = (value: string) => {
    selection?.select(value);
    return dismiss();
  };
  useEffect(() => { if (!active) setId(undefined); }, [active]);
  useInput((action) => {
    if (action === "home") return false;
    if (!selection) return "silent";
    if (action === "b") return dismiss();
    if (action === "a") return apply(optionFocus);
    if (action === "up" || action === "down") {
      const position = selection.options.findIndex(({ id }) => id === optionFocus);
      const next = selection.options[position + (action === "up" ? -1 : 1)];
      return next ? setOptionFocus(next.id) : "edge";
    }
    return "silent";
  }, priority + 1, active && !!selection);
  useHints([["a", "Select"], ["b", "Back"], ["home", "Close"]], priority + 1, active && !!selection);
  return { id, optionFocus, setOptionFocus, apply, dismiss, open: (control: Choice) => {
    if (id === control.id) return dismiss();
    if (!control.options.length) return "silent" as const;
    control.onOpen?.();
    setId(control.id);
    setOptionFocus(control.options.some((option) => option.id === control.value) ? control.value : control.options[0]?.id ?? "");
    return "silent" as const;
  } };
}

function QuickLabel({ id, label, icon }: Pick<Control, "id" | "label" | "icon">) {
  const fallback = <AsterIcon name={icon} />;
  return <>
    {isPowerControl(id) ? <SettingsShortcutIcon id={id} fallback={fallback} /> : fallback}
    <strong><ScrollingText text={label} /></strong>
  </>;
}

function Tile({ control, focused, editing, pinned, dashboard, onFocus, activate, onSliderFocus, choices }: {
  control: Control;
  focused?: boolean;
  editing?: boolean;
  pinned?: boolean;
  dashboard?: boolean;
  onFocus?: () => void;
  activate: () => void;
  onSliderFocus?: () => void;
  choices: ReturnType<typeof useQuickChoice>;
}) {
  const slider = control.kind === "level" ? control : null;
  const valueLabel = slider && (slider.scale?.text(slider.value) ?? `${slider.value}%`);
  const tile = (trigger?: PreferenceTrigger) => <div className={`cc-quick-tile${slider ? " is-level" : ""}${editing ? " is-editing" : ""}`}
    data-live-slider={!!slider?.scale || undefined}>
    <button type="button" className={`cc-quick-control${focused ? " is-focused" : ""}`}
      data-cc-widget-control={dashboard ? `quick:${control.id}` : undefined} data-quick-option={control.id}
      data-guide-target={dashboard && slider && control.id === "volume" ? "cc-volume" : undefined}
      role={control.kind === "toggle" ? "switch" : undefined}
      aria-checked={control.kind === "toggle" ? control.checked : undefined}
      aria-pressed={slider ? !!editing : undefined}
      aria-label={dashboard && slider ? `${control.label} ${valueLabel}` : undefined}
      onFocus={onFocus} onClick={activate} {...trigger}>
      <QuickLabel {...control} />
      {slider ? !dashboard && <output>{valueLabel}</output> : control.kind === "toggle" ?
        <span aria-hidden="true" className={`switch${control.checked ? " on" : ""}`}><span /></span>
        : dashboard && control.id === "system" ? <SystemGlance />
          : control.detail && <ScrollingText className="cc-quick-detail" text={control.detail} />}
      {pinned && <PinMark label={t("Pinned")} />}
      {control.kind === "choice" && <svg className="cc-quick-choice-caret" viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true"><path d="m5 7 5 5 5-5" /></svg>}
    </button>
    {slider && <VolumeSlider className="cc-quick-slider-track" label={control.label}
      onDirectChange={slider.set}
      aria-hidden={!(editing || slider.scale) || undefined} data-aster-navigation value={slider.value} tabIndex={-1} focused={editing}
      max={slider.scale?.max} step={slider.scale?.step} aria-valuetext={slider.scale && valueLabel || undefined}
      onFocus={slider.scale ? onSliderFocus : undefined}
      onChange={(value) => { if (editing || slider.scale) slider.set(value); }} />}
  </div>;
  return control.kind === "choice" ? <PreferenceDropdown id={control.id} label={control.label} selected={control.value} options={control.options}
    open={choices.id === control.id} focused={!!focused} optionFocus={choices.optionFocus} onFocusOption={choices.setOptionFocus}
    onFocus={onFocus} onOpen={activate} onSelect={choices.apply} onDismiss={choices.dismiss} trigger={tile} /> : tile();
}

function adjustLevel(level: Level, action: string) {
  const step = level.scale?.step ?? 1;
  const next = sliderJump(action, level.value, 0, level.scale?.max, step);
  if (next !== undefined) {
    if (level.value !== next) {
      sliderSound(level.value, next, level.scale?.max);
      level.set(next);
    }
    return "silent" as const;
  }
  if (action !== "left" && action !== "right") return false;
  const direction = action === "left" ? -1 : 1;
  sliderSound(level.value, level.value + direction * step, level.scale?.max);
  level.adjust(direction);
  return "silent" as const;
}

// The audio endpoints, display and driver arrive independently. Keep the saved
// positions from the very first frame. A remembered face is inert: no command
// or reference to a device from a previous mount survives in this cache.
type PinFace = Pick<Control, "id" | "label" | "icon" | "detail" | "kind"> & {
  checked?: boolean; fill?: number;
};
let previousPins: { locale: string; faces: Map<string, PinFace> } | undefined;

function usePinFaces(ids: string[], controls: Control[]) {
  const locale = language();
  const faces = previousPins?.locale === locale ? previousPins.faces : undefined;
  useEffect(() => {
    const next = new Map<string, PinFace>();
    for (const id of ids.slice(0, MAX_PINS)) {
      const match = controls.find((option) => option.id === id);
      if (match) {
        const { label, icon, detail, kind } = match;
        next.set(id, { id, label, icon, detail, kind,
          checked: match.kind === "toggle" ? match.checked : undefined,
          fill: match.kind === "level" ? Math.max(0, Math.min(1, match.value / (match.scale?.max || 100))) : undefined });
      } else {
        const old = faces?.get(id);
        if (old) next.set(id, old);
      }
    }
    previousPins = { locale, faces: next };
  }, [controls, ids, locale, faces]);
  return faces;
}

function PendingPin({ face }: { face?: PinFace }) {
  return <div inert aria-hidden="true" className={`cc-quick-tile cc-quick-pending${face?.kind === "level" ? " is-level" : ""}`}>
    <div className="cc-quick-control">
      {face && <><QuickLabel {...face} />
        {face.kind === "toggle" ? <span className={`switch${face.checked ? " on" : ""}`}><span /></span>
          : face.detail && <ScrollingText className="cc-quick-detail" text={face.detail} />}</>}
    </div>
    {face?.fill !== undefined && <span className="cc-pin-fill"><i style={{transform: `scaleX(${face.fill})`}} /></span>}
  </div>;
}

// Read just once on the first idle Home screen. No background polling during a game.
function PrimePins() {
  const saved = usePins();
  const display = useDisplayControls(saved.some(id => displayPins.has(id)));
  const device = useDeviceControls(true, saved.some(id => ["audio-output", "audio-input", "microphone", "spatial-audio"].includes(id)));
  const options = Object.values(useOptions(device, () => {}, display)).flat();
  usePinFaces(saved, options);
  return null;
}

export function QuickSettingsPrimer({ open }: { open: boolean }) {
  const enabled = useStore(s => !!s.settings && visibleWidgets(s.settings.aster?.widgets, s.settings.aster?.widgetsVersion).includes("audio"));
  const [reading, setReading] = useState(false);
  useEffect(() => {
    if (!isTauri || !enabled || open || previousPins) return;
    let stop = 0;
    const run = () => {
      if (document.hidden || !document.hasFocus() || previousPins) return;
      setReading(true);
      stop = window.setTimeout(() => setReading(false), 3000);
    };
    const start = window.setTimeout(run, 1800);
    return () => { window.clearTimeout(start); window.clearTimeout(stop); setReading(false); };
  }, [enabled, open]);
  return reading && !open ? <PrimePins /> : null;
}

export function QuickSettingsPreview({ active, leave, priority, device, openPage }: {
  active: boolean; leave?: LeaveCenter; priority: number; device: QuickDevice; openPage: (page: QuickPage | null) => void;
}) {
  const saved = usePins();
  const display = useDisplayControls(isTauri && saved.some((id) => displayPins.has(id)));
  const root = useRef<HTMLDivElement>(null);
  const options = Object.values(useOptions(device, openPage, display, false, root, leave)).flat();
  const [editing, setEditing] = useState<string | null>(null);
  const [draft, setDraft] = useState<string[] | null>(null);
  const [moving, setMoving] = useState<string | null>(null);
  const choices = useQuickChoice(options, root, priority, active);
  const reduced = useReducedMotion();
  const pins = draft ?? saved;
  const faces = usePinFaces(pins, options);
  // Keep the first six configured slots. Extra preferences can replace a
  // missing device only if it has no remembered face.
  const available = new Map(options.map(control => [control.id, control]));
  const extras = pins.slice(MAX_PINS).filter(id => available.has(id));
  const slots = pins.slice(0, MAX_PINS).map(id => available.has(id) || faces?.has(id) ? id : extras.shift() ?? id);
  const shown = slots.map(id => available.get(id));
  const [waiting, setWaiting] = useState(true);
  useEffect(() => {
    const timeout = window.setTimeout(() => setWaiting(false), 1800);
    return () => window.clearTimeout(timeout);
  }, []);
  const level = options.find((option): option is Level => option.id === editing && option.kind === "level");
  useEffect(() => {
    if (draft && moving) root.current?.querySelector<HTMLButtonElement>(`[data-quick-option="${moving}"]`)?.focus({ preventScroll: true });
  }, [draft, moving]);
  const relocate = (target: string) => {
    if (!draft || !moving || target === moving) return "edge" as const;
    const from = draft.indexOf(moving);
    const to = draft.indexOf(target);
    if (from < 0 || to < 0) return "edge" as const;
    const next = draft.slice();
    [next[from], next[to]] = [next[to], next[from]];
    setDraft(next);
  };
  const stopReordering = (save: boolean) => {
    if (save && draft) updatePins(draft);
    setDraft(null);
    setMoving(null);
  };

  useInput((action) => {
    if (action === "home") return false;
    if (draft && moving) {
      if (action === "b") return stopReordering(false);
      // X, which started the reordering, is the only confirmation; Y takes the control out of the pinned ones.
      if (action === "x") return stopReordering(true);
      if (action === "y") {
        if (draft.length < 2) return "edge";
        updatePins(draft.filter((id) => id !== moving));
        return stopReordering(false);
      }
      if (action === "a") return "silent";
      const index = shown.findIndex((option) => option?.id === moving);
      const next = action === "left" && index % 2 ? index - 1 : action === "right" && index % 2 === 0 ? index + 1
        : action === "up" ? index - 2 : action === "down" ? index + 2 : -1;
      return shown[next] ? relocate(shown[next].id) : "edge";
    }
    if (level && root.current?.contains(document.activeElement)) {
      if (action === "b" || action === "a") {
        setEditing(null);
        root.current?.querySelector<HTMLButtonElement>(`[data-quick-option="${level.id}"]`)?.focus({ preventScroll: true });
        return;
      }
      const adjustment = adjustLevel(level, action);
      if (adjustment) return adjustment;
      if (action === "up" || action === "down") return "silent";
    }
    if (action !== "x" || !root.current?.contains(document.activeElement)) return false;
    const id = (document.activeElement as HTMLElement).dataset.quickOption;
    if (!id) return false;
    if (shown.filter(Boolean).length < 2) return "edge";
    setEditing(null);
    setDraft(saved);
    setMoving(id);
  }, priority, active || !!draft);
  useHints(draft ? [["dpad", "Move"], ["x", "Confirm"], ["y", "Remove"], ["b", "Cancel"]]
    : [["dpad", "Adjust", true], ["b", "Done"]],
  priority, active && (!!draft || !!level));
  return <><div className="cc-pinned-settings" ref={root}>
    {shown.map((control, index) => <motion.div key={slots[index]} layout={draft && !reduced ? "position" : false}
      animate={{ y: draft && moving === control?.id && !reduced ? -4 : 0 }}
      transition={tileSpring} className={moving === control?.id ? "is-moving" : undefined}>
      {control ? <Tile control={control} focused={moving === control.id} editing={editing === control.id} dashboard
        onSliderFocus={() => { if (!draft) setEditing(control.id); }}
        onFocus={() => { if (editing !== control.id) setEditing(null); }} activate={() => {
          if (draft) { relocate(control.id); return; }
          if (control.kind === "level") setEditing(editing === control.id ? null : control.id);
          else if (control.kind === "choice") choices.open(control);
          else control.run();
        }} choices={choices} /> : waiting ? <PendingPin face={faces?.get(slots[index])} /> : null}
    </motion.div>)}
    <button type="button" className="cc-quick-show-all" data-cc-widget-control="quick:all" disabled={!!draft}
      onFocus={() => setEditing(null)} onClick={() => openPage(null)}>{t("Show all")}</button>
  </div><DisplayModeConfirmation controls={display} priority={priority + 2} /></>;
}

export function QuickSettingsWidget({ back, leave, priority, device, initialPage = null }: {
  back: () => void;
  leave?: LeaveCenter;
  priority: number;
  device: QuickDevice;
  initialPage?: QuickPage | null;
}) {
  const [page, setPage] = useState<QuickPage | null>(initialPage);
  const [group, setGroup] = useState<Group>("display");
  const pageFrame = useScreenEntry<HTMLDivElement>(page ?? group);
  const [focus, setFocus] = useState("");
  const [edit, setEdit] = useState<string | null>(null);
  const [status, setStatus] = useState("");
  const display = useDisplayControls(isTauri && !page);
  const options = useOptions(device, setPage, display, !page, pageFrame, leave);
  const pins = usePins();
  const visible = visiblePins(pins, Object.values(options).flat()).map(({ id }) => id);
  const board = useRef<HTMLDivElement>(null);
  const choices = useQuickChoice(options[group], board, priority, !page);
  const columns = useGridColumns(board, group);
  const allGroups = [{ id: "display", label: t("Display") }, { id: "sound", label: t("Audio") },
    { id: "performance", label: t("Performance") }, { id: "amd", label: "AMD Radeon" }, { id: "nvidia", label: "NVIDIA" },
    { id: "lossless", label: "Lossless Scaling" }] as const;
  const groups = allGroups.filter(({ id }) => id === group || options[id].length > 0);
  const controls = options[group];
  const index = Math.max(0, controls.findIndex((control) => control.id === focus));
  const selected = controls[index];
  const editing = selected?.kind === "level" && edit === selected.id;
  const choose = (id: Group) => { setGroup(id); setFocus(""); setEdit(null); setStatus(""); };
  useEffect(() => { if ((group === "amd" || group === "nvidia" || group === "lossless") && !options[group].length && !page) choose("performance"); }, [group, options.amd.length, options.nvidia.length, options.lossless.length, page]);
  const activate = (control: Control) => {
    if (control.kind === "level") setEdit(edit === control.id ? null : control.id);
    else if (control.kind === "choice") return choices.open(control);
    else control.run();
  };
  const togglePin = (control: Control) => {
    if (visible.includes(control.id)) {
      updatePins(pins.filter((id) => id !== control.id));
      return setStatus(t("Removed from Quick Settings"));
    }
    if (visible.length >= MAX_PINS) return setStatus(t("Remove a pinned control to free a slot"));
    // Keep unavailable device controls as preferences without reserving an empty tile.
    const unavailable = pins.filter((id) => id !== control.id && !visible.includes(id));
    updatePins([...visible, control.id, ...unavailable]);
    setStatus(t("Pinned to Quick Settings"));
  };
  useInput((action) => {
    if (action === "home") return false;
    if (action === "b") return editing ? setEdit(null) : back();
    if (action === "a" && selected) return activate(selected);
    if (editing) return adjustLevel(selected, action) || "silent";
    if (action === "lb" || action === "rb") {
      const current = groups.findIndex((item) => item.id === group);
      return choose(groups[(current + (action === "lb" ? groups.length - 1 : 1)) % groups.length].id);
    }
    if (action === "x" && selected) return togglePin(selected);
    if (action === "up" || action === "down" || action === "left" || action === "right") {
      const column = index % columns;
      const next = action === "up" ? index - columns : action === "down" ? index + columns
        : action === "left" ? column > 0 ? index - 1 : -1 : column + 1 < columns ? index + 1 : -1;
      const control = controls[next];
      if (!control) return "edge";
      setFocus(control.id);
      const tile = board.current?.querySelector<HTMLButtonElement>(`[data-quick-option="${CSS.escape(control.id)}"]`);
      tile?.focus({ preventScroll: true });
      tile?.scrollIntoView({ block: "nearest", inline: "nearest" });
      return;
    }
    return "silent";
  }, priority, !page);
  const hints: Hint[] = editing ? [["dpad", "Adjust", true], ["b", "Done"], ["home", "Close"]] :
    [[["lb", "rb"], "Categories"], ["a", selected?.kind === "level" ? "Edit" : "Select"],
      ["x", selected && visible.includes(selected.id) ? "Unpin" : "Pin"], ["b", "Back"], ["home", "Close"]];
  useHints(hints, priority, !page);
  const closePage = initialPage ? back : () => setPage(null);
  return <div ref={pageFrame} className="cc-quick-screen">{page === "speakers" ? <SpeakerTestPanel back={closePage} priority={priority} />
    : page === "system" ? <SystemMonitor back={closePage} priority={priority} />
    : <section className="cc-quick-settings" aria-label={t("Quick settings")}>
    <FilterRibbon items={groups} value={group} label={t("Quick settings")} onSelect={choose} buttons={["lb", "rb"]} showAll />
    <div className="cc-quick-settings-grid" ref={board} data-quick-group={group}>
      {controls.map((control, position) => <Tile key={control.id} control={control}
        focused={position === index} editing={edit === control.id} pinned={visible.includes(control.id)}
        onFocus={() => { setFocus(control.id); if (edit !== control.id) setEdit(null); }}
        onSliderFocus={() => { setFocus(control.id); setEdit(control.id); }}
        activate={() => { setFocus(control.id); activate(control); }} choices={choices} />)}
    </div>
    <p className="cc-quick-pin-status" role="status">{status}</p>
    <DisplayModeConfirmation controls={display} priority={priority + 2} />
  </section>}</div>;
}
