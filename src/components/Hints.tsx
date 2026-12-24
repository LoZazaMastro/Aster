import { useSurfaceSuspended } from "../surface";
import { useEffect, useId, useLayoutEffect, useRef, type CSSProperties, type MouseEvent } from "react";
import { create } from "zustand";
import { t, tIn } from "../i18n";
import { dispatch, Layer, type Action, type Device, useInputDevice, usePadProfile } from "../input";
import { Glyph, WindowsKeyGlyph, type Button } from "./Glyph";
import { useRuntimeMode } from "../runtimeMode";
import "./controller-hints.css";
import { useStore } from "../store";
const useViewForHints = () => useStore((state) => state.view);

const navigationActions = ["left", "up", "down", "right"] as const;
type Direction = typeof navigationActions[number];
const arrows: Record<Direction, string> = { left: "←", up: "↑", down: "↓", right: "→" };

function directions(button: Button): readonly Direction[] {
  if (button === "dpadx") return ["left", "right"];
  if (button === "dpaddown") return ["down"];
  if (button === "dpad" || button === "stick") return navigationActions;
  return [];
}

/** Hint clicks use the screen's current selection. Keep the pointer from focusing the hint first. */
function keepSelection(event: MouseEvent<HTMLButtonElement>) {
  if (event.button === 0) event.preventDefault();
}

export function HintGlyphButton({ button, label, onActivate, size }: {
  button: Button; label: string; onActivate: () => void; size?: number;
}) {
  return <button type="button" className="hint-part" aria-label={label} onMouseDown={keepSelection} onClick={onActivate}>
    <Glyph b={button} size={size} />
  </button>;
}

/** A button, or a pair that do the same thing in opposite directions. */
export type Hint = [Button | [Button, Button], string, passive?: boolean, legacyFirst?: boolean, keyLabels?: readonly string[]];

type ViewerControls = "shown" | "idle";
const useHintStore = create<{ stacks: Record<string, { priority: number; items: Hint[]; previewLanguage?: string; viewer?: ViewerControls }> }>(() => ({ stacks: {} }));

/** Registers the hints for a screen; the bar shows the highest-priority set. */
export function useHints(items: Hint[], priority: number, active = true, previewLanguage?: string, viewer?: ViewerControls) {
  const suspended = useSurfaceSuspended();
  active = active && !suspended;
  const id = useId();
  const key = JSON.stringify(items);
  useEffect(() => {
    if (!active) return;
    useHintStore.setState((s) => ({ stacks: { ...s.stacks, [id]: { priority, items, previewLanguage, viewer } } }));
    return () =>
      useHintStore.setState((s) => {
        const { [id]: _, ...rest } = s.stacks;
        return { stacks: rest };
      });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [id, key, priority, active, previewLanguage, viewer]);
}

const systemOrder: readonly Button[] = ["home", "view", "menu"];
const actionOrder: readonly Button[] = ["dpad", "dpadx", "dpaddown", "stick", "r3", "l3", "lb", "rb", "lt", "rt", "y", "x", "b", "a"];
const order = new Map([...systemOrder, ...actionOrder].map((button, rank) => [button, rank]));
const controlCenterHint: Hint = ["home", "Control Center"];
type TutorialHints = {
  spotlight?: "home";
  confirmInCallout?: boolean;
  confirmDelay?: number;
  waiting?: boolean;
  counting?: boolean;
};

export function ConfirmGlyph({ delay, waiting, counting, device, size }: {
  delay: number; waiting?: boolean; counting?: boolean; device: Device; size?: number;
}) {
  return <span className="hint-confirm-glyph" data-waiting={waiting || undefined}>
    <Glyph b="a" device={device} size={size} />
    <svg className="hint-confirm-ring" viewBox="0 0 36 36" aria-hidden="true" data-counting={counting || undefined}
      style={{ "--hint-confirm-delay": `${delay}ms` } as CSSProperties}>
      <circle cx="18" cy="18" r="15" className="hint-confirm-track" />
      <circle cx="18" cy="18" r="15" pathLength="1" className="hint-confirm-progress" />
    </svg>
  </span>;
}

function rank([button]: Hint) {
  return Array.isArray(button) ? Math.min(...button.map((key) => order.get(key)!)) : order.get(button)!;
}

function HintLine({ items, previewLanguage, device: previewDevice, standalone, onAction = dispatch, tutorial, viewer }: {
  items: readonly Hint[]; previewLanguage?: string; device?: Device; standalone?: boolean; onAction?: (action: Action) => void;
  tutorial?: TutorialHints;
  viewer?: ViewerControls;
}) {
  const currentDevice = useInputDevice();
  const padProfile = usePadProfile();
  const device = previewDevice ?? currentDevice;
  const gaming = useRuntimeMode((state) => state.mode?.active === true);
  const contents = JSON.stringify(items);
  const line = useRef<HTMLDivElement>(null);
  const start = useRef<HTMLDivElement>(null);
  const end = useRef<HTMLDivElement>(null);
  const confirmPressReady = useRef(false);
  const sorted = [...items].sort((a, b) => rank(a) - rank(b));
  const system = sorted.filter((hint) => rank(hint) < systemOrder.length);
  const actions = sorted.slice(system.length);
  // Andrea, 9 Dec (138): the window dashboard tutorial adds no hint of its own; its keys are in its text.
  const hasStart = system.length > 0;
  const hasEnd = actions.length > 0;

  useLayoutEffect(() => {
    const element = line.current;
    const parent = element?.parentElement;
    if (!standalone || !element || !parent) return;
    const startGroup = start.current;
    const endGroup = end.current;
    const fit = () => {
      const style = getComputedStyle(element);
      let available = element.clientWidth;
      let width = element.offsetWidth;
      if (startGroup) {
        width = startGroup.offsetWidth + (endGroup?.offsetWidth ?? 0);
        if (endGroup) available -= parseFloat(style.columnGap) || 0;
      } else {
        const panel = getComputedStyle(parent);
        const inset = style.position === "absolute" ? 2 * (parseFloat(style.right) || 0) :
          (parseFloat(panel.paddingLeft) || 0) + (parseFloat(panel.paddingRight) || 0);
        available = parent.clientWidth - inset;
      }
      element.style.setProperty("--hint-scale", String(available > 0 && width > 0 ? Math.min(1, available / width) : 1));
    };
    fit();
    const watcher = new ResizeObserver(fit);
    watcher.observe(element);
    watcher.observe(parent);
    if (startGroup) watcher.observe(startGroup);
    if (endGroup) watcher.observe(endGroup);
    let measuring = true;
    void document.fonts.ready.then(() => { if (measuring) fit(); });
    return () => {
      measuring = false;
      watcher.disconnect();
    };
  }, [standalone, hasStart, hasEnd, device, padProfile, gaming, previewLanguage, contents]);

  const activate = (action: Action, event: MouseEvent<HTMLButtonElement>) => {
    if (tutorial && (action !== "a" || tutorial.waiting || tutorial.confirmDelay && event.detail > 0 && !confirmPressReady.current)) return;
    onAction(action);
  };
  const passive = { "aria-disabled": true, tabIndex: -1 } as const;
  const render = ([button, label, , , keyLabels]: Hint) => {
    const keys = Array.isArray(button) ? button : [button];
    const text = previewLanguage ? tIn(previewLanguage, label) : t(label);
    const controlCenter = button === "home" && label === "Control Center";
    const markers = {
      "data-hint-keys": keys.join("+"),
      "data-guide-target": controlCenter ? "control-center-hint" : undefined,
      "data-guide-spotlight": controlCenter && tutorial?.spotlight === "home" || undefined,
    };
    const key = markers["data-hint-keys"] + label;
    const options = directions(keys[0]);
    if (typeof button === "string" && !options.length) {
      const countdown = button === "a" ? tutorial?.confirmDelay : undefined;
      const centerKey = controlCenter && device === "keys";
      // AppHints uses R/RS for movement, distinct from pressing R3.
      const movement = button === "r3" && label === "Scroll" && device === "pad";
      const glyph = movement ? <span className="glyph round" style={{ "--g": 1 } as CSSProperties} data-input-glyph="">
        <span style={{ fontSize: "82%" }}>{padProfile.family === "playstation" ? "R" : "RS"}</span>
      </span> : centerKey && gaming ? <WindowsKeyGlyph /> : <Glyph b={button} device={device} keyLabel={keyLabels?.[0]} />;
      return <button type="button" className={"hint is-pressable" + (controlCenter ? " control-center-hint" : "")}
        aria-keyshortcuts={centerKey ? (gaming ? "Meta" : "Tab") : undefined}
        key={key} {...markers} {...(tutorial && (button !== "a" || tutorial.waiting) ? passive : {})}
        data-hint-action={button} onMouseDown={keepSelection} onClick={(event) => activate(button as Action, event)}
        onPointerDown={countdown ? () => { confirmPressReady.current = !tutorial?.waiting; } : undefined}>
        {countdown ? <ConfirmGlyph delay={countdown} waiting={tutorial?.waiting} counting={tutorial?.counting} device={device} /> : glyph}{text}
      </button>;
    }

    const defaultAction = options.length === 4 ? "down" : options.length === 2 ? "right" : options[0] ?? keys[1] as Action;
    return <span className="hint is-pressable" key={key} {...markers}>
      {options.length
        ? <span className="hint-direction" data-device={device} data-axes={options.length}>
          <span aria-hidden="true"><Glyph b={keys[0]} device={device} /></span>
          <span className="hint-direction-targets">
            {options.map(action => <button type="button" key={action}
              className="hint-part" data-hint-action={action} aria-label={text + " " + arrows[action]}
              {...(tutorial ? passive : {})} onMouseDown={keepSelection} onClick={(event) => activate(action, event)} />)}
          </span>
        </span>
        : keys.map((key, index) => <button type="button" key={key} className="hint-part"
          data-hint-action={key} aria-label={text + " " + (index === 0 ? "←" : "→")}
          {...(tutorial ? passive : {})} onMouseDown={keepSelection} onClick={(event) => activate(key as Action, event)}>
          <Glyph b={key} device={device} keyLabel={keyLabels?.[index]} />
        </button>)}
      <button type="button" className="hint-part" {...(tutorial ? passive : {})} onMouseDown={keepSelection} onClick={(event) => activate(defaultAction, event)}>
        {text}
      </button>
    </span>;
  };

  return (
    <div className="hintbar" ref={line} data-viewer={viewer} inert={viewer === "idle" || undefined} data-fit={standalone || undefined} data-has-start={hasStart || undefined} lang={previewLanguage}>
      {hasStart && <div className="hint-group" ref={start} data-hint-group="start">
        {system.map(render)}
      </div>}
      {hasEnd && <div className="hint-group" ref={end} data-hint-group="end">{actions.map(render)}</div>}
    </div>
  );
}

/** The shell can keep Home available while another surface owns its footer. */
export function ControlCenterHint() {
  return <HintLine items={[controlCenterHint]} standalone />;
}

/** A window with its own input router can use the same interactive hints. */
export function ScopedHintBar({ items, onAction }: { items: readonly Hint[]; onAction?: (action: Action) => void }) {
  return <HintLine items={items} onAction={onAction} standalone />;
}

export function HintBar({ shellShortcuts = false, navigationShortcut = false, controlCenterShortcut = false, singleLine = false, reserve, tutorial }: {
  shellShortcuts?: boolean;
  navigationShortcut?: boolean;
  controlCenterShortcut?: boolean;
  singleLine?: boolean;
  reserve?: readonly (readonly Hint[])[];
  tutorial?: TutorialHints;
}) {
  const stacks = useHintStore((s) => s.stacks);
  const slot = useRef<HTMLDivElement>(null);
  // Between steps Setup releases its hints before the next page registers. Keep
  // the underlying screen out of the footer throughout that interval.
  const inSetup = useStore((state) => state.setupStep != null);
  const top = Object.values(stacks).filter(entry => !inSetup || entry.priority >= Layer.setup)
    .sort((a, b) => b.priority - a.priority)[0];
  // A view underneath setup can still publish hints while the active step is entering.
  // The shell owns this shortcut, so never inherit a view's legacy copy.
  const items = (top?.items ?? []).filter(([button, label]) => (button !== "home" || label !== "Control Center") && (!tutorial || button !== "a"));
  const view = useViewForHints();
  if (!inSetup && shellShortcuts && (top?.priority ?? 0) < Layer.page) {
    // News and Discord have no search: no Y there.
    if (view !== "news" && view !== "discord" && !items.some(([button]) => button === "y")) items.push(["y", "Search"]);
  }
  if (!inSetup && navigationShortcut && (top?.priority ?? 0) < Layer.update - 2 && !items.some(([button]) => button === "view")) {
    items.push(["view", "Navigation menu"]);
  }
  if (!inSetup && controlCenterShortcut) items.push(controlCenterHint);
  if (tutorial && !tutorial.confirmInCallout) items.push(["a", "Continue"]);
  const visibleKey = JSON.stringify(items);
  const reserveKey = JSON.stringify(reserve);
  useLayoutEffect(() => {
    const frame = slot.current;
    if (!frame) return;
    const lines = Array.from(frame.querySelectorAll<HTMLElement>(".hintbar"));
    const fit = () => {
      const widest = Math.max(1, ...lines.map((line) => line.offsetWidth));
      const scale = frame.clientWidth ? Math.min(1, frame.clientWidth / widest) : 1;
      frame.style.setProperty("--cc-hint-scale", String(scale));
    };
    fit();
    const observer = new ResizeObserver(fit);
    observer.observe(frame);
    lines.forEach((line) => observer.observe(line));
    return () => observer.disconnect();
  }, [singleLine, visibleKey, reserveKey, top?.previewLanguage]);
  const shown = items.length > 0 && <HintLine key={singleLine || controlCenterShortcut ? undefined : visibleKey} items={items}
    previewLanguage={top?.previewLanguage} standalone={!singleLine} tutorial={tutorial} viewer={singleLine || tutorial ? undefined : top?.viewer} />;
  if (!singleLine) return shown || null;
  return <div className="cc-hint-slot" ref={slot}>
    {reserve && <div className="cc-hint-reserve" aria-hidden="true" inert>
      {reserve.flatMap((variant, index) => (["pad", "keys"] as const).map((device) =>
        <HintLine key={`${index}-${device}`} items={variant} device={device} />))}
    </div>}
    {shown}
  </div>;
}




