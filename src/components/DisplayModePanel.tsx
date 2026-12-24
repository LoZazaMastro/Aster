import { backdropDismiss } from "./backdropDismiss";
import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { finishDisplayMode, previewDisplayMode, readDisplayModes, setDisplayHdr, type DisplayMode, type DisplayModes } from "../displayModes";
import { errorText, t } from "../i18n";
import { Layer, useInput } from "../input";
import { toast, useStore } from "../store";
import { patchAster } from "../aster";
import { useHints } from "./Hints";
import "./display-mode-confirmation.css";

const duration = 10_000;
const dimensions = ({ width, height }: DisplayMode) => width + " × " + height;
const modeId = ({ width, height, hz }: DisplayMode) => width + "-" + height + "-" + hz;
type Preview = { display?: string; deadline: number; hdr?: boolean };
type Choice = { value: string; options: { id: string; label: string }[]; select: (id: string) => void };

function resolutionModes(status: DisplayModes) {
  const byResolution = new Map<string, DisplayMode>();
  for (const mode of status.modes) {
    const size = dimensions(mode);
    const former = byResolution.get(size);
    if (!former || Math.abs(mode.hz - status.current.hz) < Math.abs(former.hz - status.current.hz)) byResolution.set(size, mode);
  }
  return [...byResolution.values()];
}

export function useDisplayControls(active: boolean) {
  const [status, setStatus] = useState<DisplayModes>();
  const [busy, setBusy] = useState(false);
  const [confirmation, setConfirmation] = useState<Preview>();
  const selected = useRef<string | undefined>(undefined);
  const owned = useRef<Preview | undefined>(undefined);
  const writing = useRef(false);
  const epoch = useRef(0);
  const reading = useRef(0);

  function adopt(next: DisplayModes) {
    selected.current = next.selectedDisplay;
    setStatus(next);
    if (!next.preview) {
      owned.current = undefined;
      setConfirmation(undefined);
    }
  }

  useEffect(() => {
    if (!active) return;
    const current = ++epoch.current;
    const refresh = () => {
      if (writing.current || owned.current) return;
      const request = ++reading.current;
      void readDisplayModes(selected.current).catch(error => selected.current ? readDisplayModes() : Promise.reject(error)).then((next) => {
        if (epoch.current === current && request === reading.current) adopt(next);
      }, () => {
        if (epoch.current === current && request === reading.current) setStatus(undefined);
      });
    };
    refresh();
    window.addEventListener("focus", refresh);
    return () => {
      ++epoch.current;
      window.removeEventListener("focus", refresh);
      const preview = owned.current;
      owned.current = undefined;
      if (preview && !writing.current) void finishDisplayMode(false, preview.display).catch(() => {});
    };
  }, [active]);

  const run = async (operation: () => Promise<DisplayModes>, change?: "preview" | "finish", hdr?: boolean) => {
    if (!active || writing.current) return;
    const current = epoch.current;
    writing.current = true;
    ++reading.current;
    setBusy(true);
    try {
      const next = await operation();
      if (epoch.current !== current) {
        if (change === "preview" && next.preview) await finishDisplayMode(false, next.selectedDisplay);
        return;
      }
      if (change === "preview" && next.preview) {
        const preview = { display: next.selectedDisplay, deadline: performance.now() + duration, hdr };
        owned.current = preview;
        setConfirmation(preview);
      }
      adopt(next);
    } catch (error) {
      if (epoch.current !== current) return;
      toast(errorText(error), "warn");
      const latest = await readDisplayModes(selected.current).catch(error => selected.current ? readDisplayModes() : Promise.reject(error)).catch(() => undefined);
      if (epoch.current === current && latest) adopt(latest);
    } finally {
      writing.current = false;
      setBusy(false);
    }
  };

  const finish = (keep: boolean) => {
    const change = owned.current;
    if (change) void run(() => finishDisplayMode(keep && performance.now() < change.deadline, change.display), "finish");
  };

  const modeChoice = (modes: DisplayMode[], label: (mode: DisplayMode) => string): Choice | undefined => {
    if (!status || !modes.length) return undefined;
    return {
      value: modeId(status.current),
      options: modes.map((mode) => ({ id: modeId(mode), label: label(mode) })),
      select: (id) => {
        const mode = modes.find((candidate) => modeId(candidate) === id);
        if (mode && id !== modeId(status.current) && !status.preview) {
          void run(() => previewDisplayMode(mode, status.selectedDisplay, status.current), "preview");
        }
      },
    };
  };

  const displays = status?.displays ?? [];
  const display = displays.find(({ id }) => id === status?.selectedDisplay);
  const savedOutput = useStore(state => state.settings?.aster?.outputDisplay);
  // Both are there with a single screen too (Andrea, 23 Dec): an option that hides looks like one that is missing.
  const output: Choice | undefined = displays.length ? {
    value: displays.some(d => d.id === savedOutput) ? savedOutput! : "primary",
    options: [{ id: "primary", label: t("Primary display") },
      ...displays.map(({ id, name }, index) => ({ id, label: (index + 1) + " · " + name }))],
    select: id => {
      if (busy || status?.preview || (id !== "primary" && !displays.some(d => d.id === id))) return;
      void patchAster({ outputDisplay: id }).catch(error => toast(errorText(error), "warn"));
    },
  } : undefined;
  const hdrState = display?.hdr;
  const monitor: Choice | undefined = display ? {
    value: display.id, options: displays.map(({ id, name }) => ({ id, label: name })),
    select: (id) => {
      if (!status?.preview && id !== display.id && displays.some((candidate) => candidate.id === id)) {
        void run(() => readDisplayModes(id));
      }
    },
  } : undefined;
  const hdr = !display || hdrState == null ? undefined : {
    enabled: hdrState,
    set: (enabled: boolean) => {
      if (!status?.preview && hdrState !== enabled) {
        void run(() => setDisplayHdr(display.id, hdrState, enabled), "preview", enabled);
      }
    },
  };
  return {
    monitor, output, hdr, busy,
    pending: active && owned.current === confirmation && !!confirmation,
    confirmation, finish, mode: status?.current,
    resolution: status && modeChoice(resolutionModes(status), dimensions),
    refresh: status && modeChoice(status.modes.filter((mode) => dimensions(mode) === dimensions(status.current)), (mode) => mode.hz + " Hz"),
  };
}

type Controls = ReturnType<typeof useDisplayControls>;

export function DisplayModeConfirmation({ controls, priority = Layer.modal + 1 }: { controls: Controls; priority?: number }) {
  const change = controls.confirmation;
  if (!change || !controls.pending) return null;
  return createPortal(<ConfirmChange controls={controls} deadline={change.deadline} priority={priority} />,
    document.querySelector(".app") ?? document.body);
}

function ConfirmChange({ controls, deadline, priority }: { controls: Controls; deadline: number; priority: number }) {
  const [seconds, setSeconds] = useState(() => Math.ceil((deadline - performance.now()) / 1000));
  const [keep, setKeep] = useState(false);
  const choices = useRef<HTMLDivElement>(null);
  const finish = useRef(controls.finish);
  finish.current = controls.finish;
  useEffect(() => {
    const trigger = document.activeElement;
    return () => {
      if (trigger instanceof HTMLElement && trigger.isConnected) trigger.focus({ preventScroll: true });
    };
  }, []);
  useEffect(() => {
    const timer = window.setInterval(() => {
      const remaining = Math.max(0, Math.ceil((deadline - performance.now()) / 1000));
      setSeconds(remaining);
      if (!remaining) finish.current(false);
    }, 250);
    return () => window.clearInterval(timer);
  }, [deadline]);
  useEffect(() => {
    choices.current?.querySelector<HTMLButtonElement>(keep && seconds ? "[data-keep]" : "[data-revert]")?.focus({ preventScroll: true });
  }, [keep, seconds === 0]);
  useInput((action) => {
    if (action === "home") return false;
    if (action === "b") return controls.finish(false);
    if (action === "a") return controls.finish(keep);
    if (action === "left" || action === "up") return setKeep(false);
    if ((action === "right" || action === "down") && seconds) return setKeep(true);
    return "silent";
  }, priority);
  useHints([["a", "Select"], ["b", "Revert display changes"]], priority);
  const title = t("Confirm display changes");
  return <div className="prompt aster-display-confirm" {...backdropDismiss(() => { if (!controls.busy) controls.finish(false); })} role="alertdialog" aria-modal="true" aria-busy={controls.busy || undefined} aria-label={title}
    onKeyDown={(event) => {
      if (event.key !== "Tab") return;
      event.preventDefault();
      setKeep((current) => !!seconds && !current);
    }}>
    <div className="aster-display-confirm-card">
      <h2>{title}</h2>
      {controls.confirmation?.hdr !== undefined ? <p>HDR · {t(controls.confirmation.hdr ? "On" : "Off")}</p> : controls.mode && <p>{dimensions(controls.mode)} · {controls.mode.hz} Hz</p>}
      <p role="status">{t("Reverting in {seconds}s", { seconds })}</p>
      <div className="aster-display-confirm-actions" ref={choices}>
        <button type="button" className="aster-row" data-revert onFocus={() => setKeep(false)} onClick={() => controls.finish(false)}>
          {t("Revert display changes")}
        </button>
        <button type="button" className="aster-row" data-keep disabled={seconds === 0} onFocus={() => setKeep(true)} onClick={() => controls.finish(true)}>
          {t("Keep display changes")}
        </button>
      </div>
    </div>
  </div>;
}
