import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState, type RefObject } from "react";
import { patchAster } from "./aster";
import { t } from "./i18n";
import { toast, useStore } from "./store";

declare module "./types" {
  interface AsterSettings { keepAwakeForDownloads?: boolean; keepAwakeForSteamDownloads?: boolean }
}

type Plan = { id: string; name: string };
type Source = "ac" | "battery";
const powerModes = ["efficiency", "balanced", "performance"] as const;
type Mode = typeof powerModes[number];
type Status = {
  activePlan: string;
  plans: Plan[];
  boost?: { source: Source; mode: number; modes: number[] } | null;
  profile?: { source: Source; mode: Mode } | null;
};
type Control = "plan" | "profile" | "boost";
const modeLabels: Record<Mode, string> = { efficiency: "Best power efficiency", balanced: "Balanced", performance: "Best performance" };

// The texts are in src/locales (desktop-controls.ts for the first languages, translations/*.json for the others).
const supportedNames = ["Off", "On", "Maximum", "Efficient", "Efficient maximum"];
const label = (key: string) => t(key);
const modeName = (mode: number) => supportedNames[mode] ? label(supportedNames[mode]) : label("Windows preset {n}").replace("{n}", String(mode));
// What the power commands answer with; anything else is shown as the general failure.
const knownErrors = new Set(["Power settings unavailable", "The active power plan or power source changed",
  "Windows could not apply that power setting", "Windows could not restore the previous processor boost setting"]);
const errorLabel = (error: unknown) => knownErrors.has(String(error)) ? String(error) : "Windows could not apply that power setting";

type PowerOption = { id: string; label: string };
type PowerControl = { id: string; label: string; description: string; icon: string } & (
  | { kind: "choice"; value: string; detail?: string; options: PowerOption[]; onOpen: () => void; select: (id: string) => void }
  | { kind: "toggle"; checked: boolean; run: () => void }
);

export const isPowerControl = (id: string) => ["power", "power-plan", "power-boost", "power-downloads"].includes(id);

/** `host`: an element of the panel showing the controls. The Control Center can be a window of its
 *  own, and it is that window's document that says whether the controls are seen. */
export function usePowerControls(enabled: boolean, host?: RefObject<HTMLElement | null>): PowerControl[] {
  const keepAwake = useStore((state) => state.settings?.aster?.keepAwakeForDownloads ?? state.settings?.aster?.keepAwakeForSteamDownloads) !== false;
  const [status, setStatus] = useState<Status>();
  const unavailable = useRef(false);
  const [pending, setPending] = useState(false);
  const selectionContext = useRef<{ plan: string; source?: Source } | null>(null);
  const active = useRef(false);
  const writing = useRef(false);
  const revision = useRef(0);

  const refresh = async () => {
    const readRevision = ++revision.current;
    try {
      const current = await invoke<Status>("power_settings_status");
      if (active.current && readRevision === revision.current && !writing.current) {
        setStatus(current);
        unavailable.current = false;
      }
    } catch {
      if (active.current && readRevision === revision.current && !writing.current) {
        if (!unavailable.current) toast(label("Power settings unavailable"), "warn");
        unavailable.current = true;
      }
    }
  };

  useEffect(() => {
    if (!enabled) return;
    active.current = true;
    setPending(writing.current);
    void refresh();
    const timer = window.setInterval(() => { if (!writing.current && !(host?.current?.ownerDocument ?? document).hidden) void refresh(); }, 5000);
    return () => { active.current = false; revision.current++; window.clearInterval(timer); };
  }, [enabled]);

  const write = async (apply: () => Promise<Status | void>, failure = errorLabel) => {
    if (writing.current) return;
    writing.current = true;
    revision.current++;
    setPending(true);
    try {
      const current = await apply();
      if (current && active.current) setStatus(current);
    } catch (cause) {
      if (active.current) {
        toast(label(failure(cause)), "warn");
      }
    } finally {
      writing.current = false;
      if (active.current) { setPending(false); void refresh(); }
    }
  };

  const select = (key: Control, args: { plan: string } | { mode: Mode | number }) => {
    const context = selectionContext.current;
    if (!status || !context) return;
    void write(() => invoke<Status>(`power_settings_set_${key}`, { ...args, expectedPlan: context.plan, source: context.source }));
  };

  const selectStayAwake = (enabled: boolean) => {
    if (enabled === keepAwake) return;
    void write(async () => {
      try {
        await patchAster({ keepAwakeForDownloads: enabled });
      } catch (error) {
        useStore.setState(({ settings }) => {
          if (settings?.aster?.keepAwakeForDownloads !== enabled) return {};
          return { settings: { ...settings, aster: { ...settings.aster, keepAwakeForDownloads: keepAwake } } };
        });
        throw error;
      }
    }, () => "Could not save the download setting");
  };

  if (!enabled) return [];
  const controls: PowerControl[] = [];
  const choice = (key: Control, id: string, title: string, icon: string, about: string,
    value: string, options: PowerOption[], source?: Source) => {
    if (!status || !options.length) return;
    controls.push({
      id, kind: "choice", label: label(title), icon, description: label(about), value,
      detail: options.find(item => item.id === value)?.label,
      options: pending ? [] : options,
      onOpen: () => { selectionContext.current = { plan: status.activePlan, source }; },
      select: (next) => {
        if (next === value || !options.some(item => item.id === next)) return;
        select(key, key === "plan" ? { plan: next } : { mode: key === "boost" ? Number(next) : next as Mode });
      },
    });
  };
  if (status?.profile) choice("profile", "power", "Power mode", "battery",
    "Choose whether Windows prioritizes performance or lower power consumption.",
    status.profile.mode, powerModes.map(mode => ({ id: mode, label: label(modeLabels[mode]) })), status.profile.source);
  if (status?.plans.length) choice("plan", "power-plan", "Power plan", "plug",
    "Choose the Windows plan that controls when the screen turns off and the PC sleeps.",
    status.activePlan, status.plans.map(({ id, name }) => ({ id, label: name })));
  if (status?.boost) choice("boost", "power-boost", "CPU boost", "activity",
    "Choose when the processor can run above its base frequency. Higher speeds can increase heat and power use.",
    String(status.boost.mode), status.boost.modes.map(mode => ({ id: String(mode), label: modeName(mode) })), status.boost.source);
  controls.push({
    id: "power-downloads", kind: "toggle", icon: "download", label: label("Prevent sleep during downloads"),
    description: label("Keep the PC awake while downloads in Activities are running. The screen can still turn off."),
    checked: keepAwake, run: () => selectStayAwake(!keepAwake),
  });
  return controls;
}
