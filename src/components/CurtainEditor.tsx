import { sliderJump } from "../rightStick";
import { CancelIcon } from "./ShortcutGlyph";
import { sliderSound } from "../sound";
import { useEffect, useLayoutEffect, useRef, useState, type PointerEvent } from "react";
import { createPortal } from "react-dom";
import { motion, useReducedMotion } from "motion/react";
import { curtainLogoPlacement, type CurtainSettings } from "../gameMedia";
import { locale, t } from "../i18n";
import { dispatch, Layer, useInput } from "../input";
import type { Game } from "../types";
import { AsterIcon } from "./AsterIcon";
import { GameWorkspace } from "./GameWorkspace";
import { Glyph } from "./Glyph";
import { HintGlyphButton, useHints, type Hint } from "./Hints";
import { FilterRibbon } from "./FilterRibbon";
import { Img } from "./Img";
import { LaunchPreview } from "./LaunchScene";
import { SetupAction } from "./SetupAction";
import { VolumeSlider } from "./VolumeSlider";
import "./curtain-editor.css";

type Target = "background" | "logo";
type Edit = { target: Target; x: number; y: number; scale: number };
type Drag = { pointer: number; x: number; y: number; width: number; height: number; initial: Edit; automatic: boolean;
  corner?: { x: number; y: number } };
type Control = { id: string; label: string; icon: string; pressed?: boolean; run: () => void };
type MediaAction = { id: string; label: string; action: string; detail: string; icon: string; artwork?: string[]; run: () => void };
type Range = { id: "brightness" | "zoom" | "size" | "logoShadowOpacity" | "logoShadowBlur" | "finishDelay";
  label: string; short: string; value: number; min: number; max: number; step?: number };
type RangeDrag = { id: Range["id"]; value: number; initial: number; pointer: number };

const priority = Layer.modal;
// The logo comes first: it is what players change most. LB/RB switch between the two.
const sections = [
  { id: "logo", label: "Logo", icon: "logo" },
  { id: "background", label: "Background", icon: "background" },
] as const;
const deadZone = .18;
const clamp = (value: number, min = 0, max = 100) => Math.min(max, Math.max(min, value));
const minimumScale = (target: Target) => target === "logo" ? 50 : 100;
// Andrea, 11 Dec: the logo grows up to 300%; the background zoom stays at 200%.
const maximumScale = (target: Target) => target === "logo" ? 300 : 200;
const round = (value: number) => Math.round(value * 100) / 100;
const format = (value: number) => `${Math.round(value)}%`;
const formatRange = (range: Range) => range.id === "finishDelay"
  ? `${new Intl.NumberFormat(locale(), { maximumFractionDigits: 1 }).format(range.value / 1000)} s` : format(range.value);

function initialEdit(target: Target, settings: CurtainSettings | undefined, placement: ReturnType<typeof curtainLogoPlacement>): Edit {
  return target === "background"
    ? { target, x: settings?.backgroundX ?? 50, y: settings?.backgroundY ?? 50, scale: settings?.zoom ?? 100 }
    : { target, x: placement.x, y: placement.y, scale: placement.size };
}

function editPatch(edit: Edit): Partial<CurtainSettings> {
  const { target, x, y, scale } = edit;
  return target === "background"
    ? { backgroundX: round(x), backgroundY: round(y), zoom: scale }
    : { logoX: round(x), logoY: round(y), size: scale };
}

const toolPaths: Record<string, string> = {
  background: "M3 5h18v14H3zM7 15l3-3 3 3 3-5 5 6M8 9h.01",
  logo: "M5 19L11 5h2l6 14M8 15h8",
  move: "M12 3v18M3 12h18M9.5 5.5 12 3l2.5 2.5m-5 13L12 21l2.5-2.5M5.5 9.5 3 12l2.5 2.5m13-5L21 12l-2.5 2.5",
  restore: "M4 11a8 8 0 1 1 1.6 6M4 6v5h5",
  eye: "M2.5 12s3.3-6 9.5-6 9.5 6 9.5 6-3.3 6-9.5 6-9.5-6-9.5-6Zm12 0a2.5 2.5 0 1 0-5 0 2.5 2.5 0 0 0 5 0Z",
};

function ToolIcon({ name }: { name: string }) {
  const path = toolPaths[name];
  return path ? <svg viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" strokeWidth="1.65"
    strokeLinecap="round" strokeLinejoin="round"><path d={path} /></svg> : <AsterIcon name={name} />;
}

function ToolButton({ tool, focused, onFocus }: {
  tool: Control; focused: boolean; onFocus: () => void;
}) {
  const label = t(tool.label);
  return <div className="curtain-tool">
    <SetupAction compact className="curtain-tool-button" focused={focused} aria-label={label}
      aria-pressed={tool.pressed} data-guide-target={`row-${tool.id}`} onFocus={onFocus} onClick={tool.run}>
      <ToolIcon name={tool.icon} />
      {tool.pressed && (tool.id === "enabled" || tool.id === "show-logo") &&
        <span className="curtain-editor-check" aria-hidden="true">✓</span>}
    </SetupAction>
    <span className="curtain-tooltip" aria-hidden="true">{label}</span>
  </div>;
}

function MediaSection({ item, focused, onFocus }: { item: MediaAction; focused: boolean; onFocus: () => void }) {
  const label = t(item.label);
  const symbol = <ToolIcon name={item.icon} />;
  return <section className="curtain-editor-media">
    <div className={`curtain-media-thumbnail${item.artwork ? " is-wide" : ""}`} aria-hidden="true">
      {item.artwork ? <Img srcs={item.artwork} fallback={symbol} /> : symbol}
    </div>
    <div className="curtain-media-description">
      <h2>{label}</h2>
      <p title={item.detail}>{item.detail}</p>
    </div>
    <SetupAction compact className="curtain-bottom-button" focused={focused} aria-label={item.id === "sound" ? t("Choose a soundbite") : label}
      data-guide-target={`row-${item.id}`} onFocus={onFocus} onClick={item.run}>
      <span>{t(item.action)}</span>
    </SetupAction>
  </section>;
}

const corners = [{ x: -1, y: -1 }, { x: 1, y: -1 }, { x: -1, y: 1 }, { x: 1, y: 1 }];

function TransformGuides({ monitor, edit, finish }: { monitor: HTMLDivElement; edit: Edit; finish: (accept: boolean) => void }) {
  const boundary = useRef<HTMLDivElement>(null);
  const layer = edit.target === "background" ? ".launch-art-img" : ".launch-logo";

  function align() {
    const frame = boundary.current;
    const artwork = monitor.querySelector(layer);
    if (!frame) return;
    const box = artwork?.getBoundingClientRect();
    frame.hidden = !box?.width || !box?.height;
    if (!box?.width || !box?.height) return;
    const screen = monitor.getBoundingClientRect();
    const x = box.left - screen.left - monitor.clientLeft;
    const y = box.top - screen.top - monitor.clientTop;
    const left = clamp(x, 5, monitor.clientWidth - 5);
    const top = clamp(y, 5, monitor.clientHeight - 5);
    const right = clamp(x + box.width, 5, monitor.clientWidth - 5);
    const bottom = clamp(y + box.height, 5, monitor.clientHeight - 5);
    frame.hidden = right - left < 10 || bottom - top < 10;
    frame.style.left = `${left}px`;
    frame.style.top = `${top}px`;
    frame.style.width = `${right - left}px`;
    frame.style.height = `${bottom - top}px`;
    frame.toggleAttribute("data-cropped", x < 5 || y < 5 || x + box.width > monitor.clientWidth - 5 ||
      y + box.height > monitor.clientHeight - 5);
  }

  useLayoutEffect(() => {
    align();
    const frame = requestAnimationFrame(align);
    return () => cancelAnimationFrame(frame);
  }, [monitor, edit]);
  useEffect(() => {
    const observer = new ResizeObserver(align);
    observer.observe(monitor);
    monitor.addEventListener("load", align, true);
    return () => {
      observer.disconnect();
      monitor.removeEventListener("load", align, true);
    };
  }, [monitor, layer]);

  return createPortal(<div className="curtain-transform">
    <div className="curtain-transform-guides" aria-hidden="true" />
    <div ref={boundary} className="curtain-transform-boundary" aria-hidden="true">
      {corners.map(({ x, y }) => <span key={`${x}:${y}`} className="curtain-transform-handle"
        data-scale-x={x} data-scale-y={y} />)}
    </div>
    <div className="curtain-transform-scale">
      <HintGlyphButton button="lt" size={.8} label={t(edit.target === "background" ? "Background zoom" : "Logo size") + " −"} onActivate={() => dispatch("lt")} />
      <HintGlyphButton button="rt" size={.8} label={t(edit.target === "background" ? "Background zoom" : "Logo size") + " +"} onActivate={() => dispatch("rt")} />
      <output aria-label={t(edit.target === "background" ? "Background zoom" : "Logo size")}>{format(edit.scale)}</output>
    </div>
    <div className="curtain-transform-actions">
      <SetupAction compact className="curtain-editor-button" onClick={() => finish(false)}>
        <CancelIcon /><span>{t("Cancel")}</span>
      </SetupAction>
      <SetupAction compact className="curtain-editor-button" onClick={() => finish(true)}>
        <Glyph b="a" size={.78} /><span>{t("Confirm")}</span>
      </SetupAction>
    </div>
  </div>, monitor);
}

export function CurtainEditor({ game, settings, update, onClose, onSound, onBackdrop, active = true }: {
  game: Game;
  settings?: CurtainSettings;
  update: (patch: Partial<CurtainSettings>) => void;
  onClose: () => void;
  onSound: () => void;
  onBackdrop: () => void;
  active?: boolean;
}) {
  const [section, setSection] = useState<Target>("logo");
  const [focus, setFocus] = useState("position");
  // Confirm enables D-pad editing. The right stick follows the highlighted row.
  const [adjusting, setAdjusting] = useState<string | null>(null);
  const [edit, setEdit] = useState<Edit | null>(null);
  const [rangeEdit, setRangeEdit] = useState<RangeDrag | null>(null);
  const [monitor, setMonitor] = useState<HTMLDivElement | null>(null);
  const preview = useRef<HTMLDivElement>(null);
  const currentEdit = useRef<Edit | null>(null);
  const editOrigin = useRef<Edit | null>(null);
  const drag = useRef<Drag | null>(null);
  const currentRange = useRef<RangeDrag | null>(null);
  const reduced = useReducedMotion();
  const automatic = !settings?.background && !!game.art.launchBackground;
  const placement = curtainLogoPlacement(settings, automatic);
  const logoVisible = settings?.showLogo !== false;
  const moving = active && !!edit;

  useLayoutEffect(() => {
    setMonitor(preview.current?.querySelector<HTMLDivElement>(".game-launch-monitor") ?? null);
  }, []);

  function showEdit(value: Edit | null) {
    currentEdit.current = value;
    setEdit(value);
  }

  function startEdit(next: Target) {
    const origin = initialEdit(next, settings, placement);
    editOrigin.current = origin;
    showEdit(origin);
  }

  function finishEdit(accept: boolean) {
    const value = currentEdit.current;
    const origin = editOrigin.current;
    drag.current = null;
    editOrigin.current = null;
    showEdit(null);
    if (accept && value && origin && (value.x !== origin.x || value.y !== origin.y || value.scale !== origin.scale)) {
      update(editPatch(value));
    }
  }

  function adjustPosition(dx: number, dy: number, dz = 0) {
    const value = currentEdit.current;
    if (!value) return;
    const x = clamp(value.x + dx);
    const y = clamp(value.y + dy);
    const scale = clamp(value.scale + dz, minimumScale(value.target), maximumScale(value.target));
    if (x !== value.x || y !== value.y || scale !== value.scale) showEdit({ ...value, x, y, scale });
  }

  function position(x: number, y: number, seconds: number) {
    if (drag.current || !document.hasFocus()) return;
    const magnitude = Math.hypot(x, y);
    if (magnitude <= deadZone) return;
    // Preserve the original Xbox sensitivity and diagonal speed on every SDL pad.
    const distance = clamp((magnitude - deadZone) / (1 - deadZone), 0, 1) * seconds * 70;
    adjustPosition(x / magnitude * distance, y / magnitude * distance);
  }

  function startDrag(event: PointerEvent<HTMLDivElement>) {
    if (!active || event.button !== 0 || drag.current || (event.target as Element).closest("button")) return;
    const screen = monitor?.getBoundingClientRect();
    if (!screen || event.clientX < screen.left || event.clientX > screen.right ||
        event.clientY < screen.top || event.clientY > screen.bottom || !screen.width || !screen.height) return;
    const handle = (event.target as Element).closest<HTMLElement>(".curtain-transform-handle");
    const bounds = handle?.parentElement?.getBoundingClientRect() ?? screen;
    const automatic = currentEdit.current === null;
    if (automatic) startEdit(section);
    if (!currentEdit.current) return;
    const logo = !handle && currentEdit.current.target === "logo" ? monitor?.querySelector(".launch-logo") : null;
    const horizontalTravel = logo && monitor
      ? Math.max(1, monitor.clientWidth - logo.getBoundingClientRect().width)
      : bounds.width;
    event.preventDefault();
    event.currentTarget.setPointerCapture(event.pointerId);
    drag.current = { pointer: event.pointerId, x: event.clientX, y: event.clientY,
      width: horizontalTravel, height: bounds.height, initial: currentEdit.current, automatic,
      corner: handle ? { x: Number(handle.dataset.scaleX), y: Number(handle.dataset.scaleY) } : undefined };
  }

  function moveDrag(event: PointerEvent<HTMLDivElement>) {
    const gesture = drag.current;
    const current = currentEdit.current;
    if (!gesture || gesture.pointer !== event.pointerId || !current) return;
    const dx = (event.clientX - gesture.x) / gesture.width * 100;
    const dy = (event.clientY - gesture.y) / gesture.height * 100;
    if (gesture.corner) {
      const scale = clamp(gesture.initial.scale + Math.round(dx * gesture.corner.x + dy * gesture.corner.y),
        minimumScale(current.target), maximumScale(current.target));
      if (scale !== current.scale) showEdit({ ...current, scale });
      return;
    }
    const x = clamp(gesture.initial.x + dx);
    const y = clamp(gesture.initial.y + dy);
    if (x !== current.x || y !== current.y) showEdit({ ...current, x, y });
  }

  function endDrag(event: PointerEvent<HTMLDivElement>, accept: boolean) {
    const gesture = drag.current;
    if (!gesture || gesture.pointer !== event.pointerId) return;
    if (accept) moveDrag(event);
    drag.current = null;
    if (gesture.automatic) finishEdit(accept);
    else if (!accept) showEdit(gesture.initial);
  }

  function moveRange(range: Range, value: number) {
    if (currentRange.current?.id === range.id) {
      const next = { ...currentRange.current, value };
      currentRange.current = next;
      setRangeEdit(next);
    } else if (value !== range.value) {
      update({ [range.id]: value });
    }
  }

  useEffect(() => {
    if (!active) return;
    function cancelRange() {
      if (!currentRange.current) return;
      currentRange.current = null;
      setRangeEdit(null);
    }
    function finishRange(event: globalThis.PointerEvent) {
      const value = currentRange.current;
      if (!value || value.pointer !== event.pointerId) return;
      cancelRange();
      if (event.type === "pointerup" && value.value !== value.initial) update({ [value.id]: value.value });
    }
    window.addEventListener("pointerup", finishRange);
    window.addEventListener("pointercancel", finishRange);
    window.addEventListener("blur", cancelRange);
    return () => {
      window.removeEventListener("pointerup", finishRange);
      window.removeEventListener("pointercancel", finishRange);
      window.removeEventListener("blur", cancelRange);
    };
  }, [active, update]);

  const reset = () => update(section === "background"
    ? { backgroundX: undefined, backgroundY: undefined, zoom: undefined }
    : { logoX: undefined, logoY: undefined, position: undefined, size: undefined });
  const ranges: Range[] = section === "background" ? [
    { id: "brightness", label: "Background brightness", short: "Brightness", value: settings?.brightness ?? 100, min: 0, max: 100 },
    { id: "zoom", label: "Background zoom", short: "Zoom", value: settings?.zoom ?? 100, min: 100, max: 200 },
    { id: "finishDelay", label: "Curtain close delay", short: "Curtain close delay",
      value: clamp(Math.round((settings?.finishDelay ?? 1700) / 100) * 100, 0, 5000), min: 0, max: 5000, step: 100 },
  ] : [
    { id: "size", label: "Logo size", short: "Size", value: placement.size, min: 50, max: 300 },
    { id: "logoShadowOpacity", label: "Logo shadow opacity", short: "Opacity", value: placement.shadow, min: 0, max: 100 },
    { id: "logoShadowBlur", label: "Logo shadow softness", short: "Softness", value: placement.blur, min: 0, max: 100 },
  ];
  const sliders = ranges.map((range) => rangeEdit?.id === range.id ? { ...range, value: rangeEdit.value } : range);
  const sliderIndex = sliders.findIndex((slider) => slider.id === focus);
  const slider = sliders[sliderIndex];
  const enabled = !settings?.hidden;

  function changeSection(next: Target) {
    if (next === section) return;
    setSection(next);
    // Stay on the same kind of control, so switching tab never moves the player elsewhere.
    if (sliderIndex >= 0) setFocus(next === "background" ? "brightness" : "size");
    setAdjusting(null);
  }
  const adjustingSlider = slider && adjusting === slider.id ? slider : undefined;

  const tools: Control[] = [
    { id: "position", label: "Position and size", icon: "move", run: () => startEdit(section) },
    { id: "reset", label: section === "background" ? "Reset background placement" : "Reset logo placement", icon: "restore", run: reset },
    { id: "show-logo", label: "Show game logo", icon: "eye", pressed: logoVisible, run: () => update({ showLogo: !logoVisible }) },
    { id: "enabled", label: "Show launch curtain", icon: "video", pressed: enabled, run: () => update({ hidden: enabled }) },
  ];
  const currentBackdrop = settings?.background || game.art.launchBackground;
  const options: MediaAction[] = [
    { id: "backdrop", label: "Background artwork", action: "Search", icon: "background", run: onBackdrop,
      artwork: currentBackdrop ? [currentBackdrop, ...game.art.hero] : game.art.hero,
      detail: t(settings?.background ? "Custom background" : currentBackdrop || game.art.hero.length ? "Game background" : "No background selected") },
    { id: "sound", label: "Soundbites", action: "Choose", icon: "audio", run: onSound,
      detail: settings?.track?.title || t("No soundbite selected") },
  ];
  const toolIndex = tools.findIndex(({ id }) => id === focus);
  const actionIndex = options.findIndex(({ id }) => id === focus);

  useInput((action) => {
    if (currentRange.current) return "silent";
    const value = currentEdit.current;
    if (value) {
      if (action === "a" || action === "b") return finishEdit(action === "a");
      if (action === "lt" || action === "rt") return adjustPosition(0, 0, action === "lt" ? -5 : 5);
      if (action === "up" || action === "down") return adjustPosition(0, action === "up" ? -2 : 2);
      if (action === "left" || action === "right") return adjustPosition(action === "left" ? -2 : 2, 0);
      return "silent";
    }
    if (adjustingSlider) {
      if (action === "a" || action === "b") { setAdjusting(null); return; }
      const jump = sliderJump(action, adjustingSlider.value, adjustingSlider.min, adjustingSlider.max, adjustingSlider.step);
      if (action === "left" || action === "right" || jump !== undefined) {
        const step = (adjustingSlider.step ?? 1) * (action === "left" ? -1 : 1);
        const next = jump ?? clamp(adjustingSlider.value + step, adjustingSlider.min, adjustingSlider.max);
        sliderSound(adjustingSlider.value - adjustingSlider.min, next - adjustingSlider.min, adjustingSlider.max - adjustingSlider.min);
        moveRange(adjustingSlider, next);
      }
      return "silent";
    }
    if (action === "b") return onClose();
    if (action === "lb" || action === "rb") {
      const current = sections.findIndex(({ id }) => id === section);
      const step = action === "lb" ? -1 : 1;
      const next = sections[current + step];
      return next ? changeSection(next.id) : "edge";
    }
    if (action === "a") {
      if (slider) { setAdjusting(slider.id); return; }
      return (tools[toolIndex] ?? options[actionIndex])?.run();
    }
    if (action === "left" || action === "right") {
      if (slider) return "edge";
      const step = action === "left" ? -1 : 1;
      if (actionIndex >= 0) return options[actionIndex + step] ? setFocus(options[actionIndex + step].id) : "edge";
      return tools[toolIndex + step] ? setFocus(tools[toolIndex + step].id) : "edge";
    }
    if (action === "up" || action === "down") {
      const step = action === "up" ? -1 : 1;
      if (slider) {
        const next = sliders[sliderIndex + step];
        return next ? setFocus(next.id) : setFocus(step < 0 ? tools[0].id : options[0].id);
      }
      if (actionIndex >= 0) return step < 0 ? setFocus(sliders[sliders.length - 1].id) : "edge";
      return step > 0 ? setFocus(sliders[0].id) : "edge";
    }
    return "silent";
  }, priority, active, undefined, moving ? { position } : undefined);

  const hints: Hint[] = moving
    ? [["stick", "Move"], [["lt", "rt"], edit?.target === "background" ? "Background zoom" : "Logo size"],
      ["a", "Confirm"], ["b", "Cancel"]]
    : adjustingSlider ? [["dpadx", "Adjust"], ["a", "Confirm"], ["b", "Done"]]
    : [slider ? ["a", "Adjust"] : ["a", "Select"], [["lb", "rb"], "Logo / Background"], ["b", "Back"]];
  useHints(hints, priority, active);

  const previewSettings = edit ? { ...settings, ...editPatch(edit), showLogo: edit.target === "logo" ? true : settings?.showLogo }
    : rangeEdit ? { ...settings, [rangeEdit.id]: rangeEdit.value } : settings;
  return <GameWorkspace game={game} title={t("Launch curtain")} className="curtain-editor" entryKey={active ? "editor" : null}>
    <div className="curtain-editor-layout">
      <div ref={preview} className={`curtain-editor-preview${moving ? " is-moving" : ""}`}
        onPointerDown={startDrag} onPointerMove={moveDrag}
        onPointerUp={(event) => endDrag(event, true)} onPointerCancel={(event) => endDrag(event, false)}
        onLostPointerCapture={(event) => endDrag(event, false)}>
        <LaunchPreview game={game} settings={previewSettings} interactive />
        {moving && edit && monitor && <TransformGuides monitor={monitor} edit={edit} finish={finishEdit} />}
      </div>
      <div className="curtain-editor-tools" inert={!active || moving}>
        <FilterRibbon items={sections.map(({ id, label }) => ({ id, label: t(label) }))} value={section}
          label={t("Launch curtain")} onSelect={changeSection} buttons={["lb", "rb"]} showAll />
        <div className="curtain-editor-grid" role="group" aria-label={t(section === "logo" ? "Logo" : "Background")}>
          {tools.map((tool) => <ToolButton key={tool.id} tool={tool} focused={focus === tool.id}
            onFocus={() => setFocus(tool.id)} />)}
        </div>
        <div className="curtain-editor-sliders">
          <motion.div key={section} className="curtain-editor-slider-list" data-section={section}
            initial={reduced ? false : { opacity: 0 }} animate={{ opacity: 1 }} transition={{ duration: .18 }}>
            {sliders.map((item) => <label key={item.id}
              className={`curtain-editor-slider${adjusting === item.id && focus === item.id ? " is-adjusting" : ""}`}>
              <span>
                <span title={t(item.label)}>
                  <span className="curtain-slider-long">{t(item.label)}</span>
                  <span className="curtain-slider-short">{t(item.short)}</span>
                </span>
                <output>{formatRange(item)}</output>
              </span>
              <VolumeSlider label={t(item.label)} value={item.value - item.min} max={item.max - item.min} step={item.step}
                aria-valuetext={formatRange(item)} focused={focus === item.id}
                directFocused={active && !moving && !rangeEdit && focus === item.id}
                data-aster-navigation onFocus={() => { setFocus(item.id); if (adjusting !== item.id) setAdjusting(null); }}
                onPointerDown={(event) => {
                  if (event.button !== 0) return;
                  const initial = { id: item.id, value: item.value, initial: item.value, pointer: event.pointerId };
                  currentRange.current = initial;
                  setRangeEdit(initial);
                }}
                onChange={(value) => moveRange(item, item.min + value)} />
            </label>)}
          </motion.div>
        </div>
      </div>
      <div className="curtain-editor-actions" inert={!active || moving}>
        {options.map((item) => <MediaSection key={item.id} item={item} focused={focus === item.id}
          onFocus={() => setFocus(item.id)} />)}
      </div>
    </div>
  </GameWorkspace>;
}
