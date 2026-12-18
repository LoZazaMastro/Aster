import { Fragment, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from "react";
import { t } from "../i18n";
import { useInputDevice } from "../input";
import type { EmulationGraphicsPreferences } from "../types";
import { AsterIcon } from "./AsterIcon";
import { EmulationGraphicsPreview } from "./EmulationDesignPreview";
import { SetupCheck } from "./SetupCheck";
import { SetupScroll } from "./SetupScroll";
import "./setup-emulation.css";
import "./emulation-graphics-controls.css";

export const EMULATION_GRAPHICS_PRESETS = [
  { id: "original", name: "Original", detail: "Original resolution.", icon: "video" },
  { id: "sharp", name: "Sharp", detail: "Up to 1080p on compatible emulators.", icon: "displayBrightness" },
  { id: "max", name: "Maximum", detail: "Up to 4K on compatible emulators.", icon: "layoutFull" },
] as const;

export const EMULATION_GRAPHICS_OPTIONS = [
  { id: "widescreen", name: "Fill the screen (16:9)", detail: "Widens games made for 4:3 screens, where the emulator can.", icon: "layoutWide" },
  { id: "crt", name: "CRT effect", detail: "Adds the lines and glow of an old tube TV.", icon: "video" },
] as const;

export const DEFAULT_EMULATION_GRAPHICS: EmulationGraphicsPreferences = { graphics: "sharp", widescreen: false, crt: false };
type Preset = EmulationGraphicsPreferences["graphics"];
type Option = typeof EMULATION_GRAPHICS_OPTIONS[number]["id"];
type OptionPreview = { id: Option; checked: boolean; changed: boolean };
export type EmulationControlFocus = { "data-emulation-focus": string; tabIndex: number; onFocus: () => void };

export function withEmulationGraphicsPreset<T extends EmulationGraphicsPreferences>(preferences: T, graphics: Preset): T {
  return preferences.graphics === graphics ? preferences : { ...preferences, graphics };
}

export function EmulationGraphicsOption({ focus, selected, name, detail, icon, disabled, checkbox, toggle, onClick, onHover, ...attributes }: {
  focus: EmulationControlFocus; selected: boolean; name: string; detail?: string; icon: string; disabled?: boolean;
  /** An on/off option with Aster's switch at the end of the row (Andrea, 9 Dec, request 131: 16:9 and TV effect). */
  checkbox?: boolean; toggle?: boolean; onClick: () => void; onHover?: (hovered: boolean) => void;
  "data-emulation-option"?: string; "data-emulation-graphics"?: string;
}) {
  return <li className="emulation-graphics-choice">
    <button type="button" className={"aster-row emulation-graphics-choice-button" + (toggle ? " is-toggle" : "") + (focus.tabIndex === 0 ? " is-focused" : "")}
      {...focus} {...attributes} disabled={disabled}
      role={toggle ? "switch" : checkbox ? "checkbox" : undefined} aria-checked={toggle || checkbox ? selected : undefined}
      aria-pressed={toggle || checkbox ? undefined : selected} onClick={onClick}
      onPointerMove={event => { if (event.pointerType === "mouse" && (event.movementX || event.movementY)) onHover?.(true); }}
      onPointerLeave={() => onHover?.(false)}>
      {/* E74: a switch row keeps the check's room, so every icon and title sits in one column. */}
      {toggle ? <span className="emulation-graphics-check-room" aria-hidden="true" /> : <SetupCheck checked={selected} />}
      <span className="emulation-graphics-choice-icon" aria-hidden="true"><AsterIcon name={icon} /></span>
      <span className="emulation-graphics-choice-text">
        <strong>{t(name)}</strong>
        {detail && <small>{t(detail)}</small>}
      </span>
      {toggle && <span className={selected ? "switch on" : "switch"} aria-hidden="true"><span /></span>}
    </button>
  </li>;
}

export function EmulationGraphicsControls({ preferences, focus, viewport, disabled, leading, afterPresets, afterOption, trailing, select, toggle, showPreview = true, supportedOptions }: {
  preferences: EmulationGraphicsPreferences; viewport: RefObject<HTMLDivElement | null>; focus: (id: string) => EmulationControlFocus;
  select: (id: Preset) => void; toggle: (id: Option) => void; disabled?: boolean; leading?: ReactNode; afterPresets?: ReactNode; trailing?: ReactNode; showPreview?: boolean;
  supportedOptions?: readonly Option[];
  /** A row right under an option: the Widescreen Patch under 16:9, the Texture Pack under the CRT effect (Andrea, E5/E6). */
  afterOption?: (id: Option) => ReactNode;
}) {
  const device = useInputDevice();
  const [hovered, setHovered] = useState<Preset | Option>();
  const [optionPreview, setOptionPreview] = useState<OptionPreview>();
  const presets = EMULATION_GRAPHICS_PRESETS.map(entry => ({ ...entry, focus: focus("preset:" + entry.id) }));
  const options = EMULATION_GRAPHICS_OPTIONS.filter(entry => !supportedOptions || supportedOptions.includes(entry.id))
    .map(entry => ({ ...entry, focus: focus(entry.id) }));
  const focused = [...presets, ...options].find(entry => entry.focus.tabIndex === 0)?.id;
  const target = disabled ? undefined : (device === "keys" ? hovered : undefined) ?? focused;
  const option = target === "widescreen" || target === "crt" ? target : undefined;
  const activePreview = optionPreview?.id === option ? optionPreview : undefined;
  const checked = option !== undefined && preferences[option];
  const changed = !!activePreview && (activePreview.changed || activePreview.checked !== checked);
  if (option && (!activePreview || activePreview.checked !== checked)) {
    setOptionPreview({ id: option, checked, changed });
  } else if (!option && optionPreview) {
    setOptionPreview(undefined);
  }
  const previewOption = changed ? undefined : target;

  // Request 133: the height of the rows the player sees on the right, so the preview can match it.
  const root = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLUListElement>(null);
  useLayoutEffect(() => {
    const scroller = viewport.current;
    const rows = list.current;
    if (!scroller || !rows || typeof ResizeObserver === "undefined") return;
    const measure = () => {
      const style = getComputedStyle(scroller);
      const room = scroller.clientHeight - parseFloat(style.paddingTop) - parseFloat(style.paddingBottom);
      const height = Math.min(rows.offsetHeight, room > 0 ? room : rows.offsetHeight);
      root.current?.style.setProperty("--graphics-list-height", height + "px");
    };
    const observer = new ResizeObserver(measure);
    observer.observe(scroller);
    observer.observe(rows);
    measure();
    return () => observer.disconnect();
  }, [viewport]);

  return <div ref={root} className="setup-emulation-graphics">
    <div className="setup-emulation-preview-slot">
      {showPreview && <EmulationGraphicsPreview mode={preferences.graphics}
        widescreen={preferences.widescreen && (!supportedOptions || supportedOptions.includes("widescreen"))}
        crt={preferences.crt && (!supportedOptions || supportedOptions.includes("crt"))}
        previewOption={previewOption} />}
    </div>
    <SetupScroll viewportRef={viewport} frameClassName="setup-emulation-scroll emulation-graphics-scroll" label={t("Choose how your games look")}>
      <ul ref={list} className="emulation-graphics-choices">
        {leading}
        {presets.map(({ id, name, detail, icon, focus }) => <EmulationGraphicsOption key={id}
          focus={focus} selected={preferences.graphics === id} name={name} detail={detail} icon={icon}
          disabled={disabled} data-emulation-graphics={id} onClick={() => select(id)}
          onHover={over => setHovered(over ? id : undefined)} />)}
        {afterPresets}
        {options.map(({ id, name, detail, icon, focus }) => <EmulationGraphicsOption key={id}
          focus={focus} selected={preferences[id]} name={name} detail={detail} icon={icon} toggle disabled={disabled}
          data-emulation-option={id} onClick={() => toggle(id)} onHover={over => {
            if (over && hovered !== id) setOptionPreview(undefined);
            setHovered(over ? id : undefined);
          }} />).flatMap((row, index) => [row, <Fragment key={options[index].id + ":after"}>{afterOption?.(options[index].id)}</Fragment>])}
        {trailing}
      </ul>
    </SetupScroll>
  </div>;
}
