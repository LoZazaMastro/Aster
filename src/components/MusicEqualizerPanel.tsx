import { sliderJump } from "../rightStick";
import { useId, useLayoutEffect, useRef, useState, type CSSProperties, type PointerEvent } from "react";
import { errorText, locale, t } from "../i18n";
import { Layer, useInput, useRightStick } from "../input";
import { EQUALIZER_FREQUENCIES, EQUALIZER_MAX_DB, EQUALIZER_MIN_DB, EQUALIZER_PRESETS, getMusicEqualizer, setMusicEqualizer, useMusicEqualizer } from "../musicEqualizer";
import { ToggleMark } from "../design/Toggle";
import { prepareControlFeedback } from "../sound";
import { toast } from "../store";
import { Glyph } from "./Glyph";
import { useHints } from "./Hints";
import { PanelSection } from "./PanelSection";
import { PreferenceDropdown } from "./PreferenceDropdown";
import "./speaker-room.css";
import "./music-equalizer.css";

const range = EQUALIZER_MAX_DB - EQUALIZER_MIN_DB;
// Andrea, 22 Dec: the last column (8 to 12 kHz) looked squeezed. It was: the bands stood at their true distance
// in pitch, and 8 to 12 kHz is a little over half an octave while every other step is a whole one. A graphic
// equalizer gives each band the same room, so the columns are now all as wide.
const positions = EQUALIZER_FREQUENCIES.map((_, index) => 100 * index / (EQUALIZER_FREQUENCIES.length - 1));
const ticks = [EQUALIZER_MAX_DB, EQUALIZER_MAX_DB / 2, 0, EQUALIZER_MIN_DB / 2, EQUALIZER_MIN_DB];
const yAt = (gain: number) => 100 * (EQUALIZER_MAX_DB - gain) / range;
type Target = number | "switch" | "preset";

function bandTitle(frequency: number, abbreviate = false) {
  const kilo = frequency >= 1000 && abbreviate;
  const value = new Intl.NumberFormat(locale(), { maximumFractionDigits: 2 }).format(kilo ? frequency / 1000 : frequency);
  return t(kilo ? "{frequency} kHz" : "{frequency} Hz", { frequency: value });
}

function gainText(gain: number) {
  return t("{gain} dB", { gain: new Intl.NumberFormat(locale(), { signDisplay: "exceptZero" }).format(gain) });
}

export function MusicEqualizerPanel({ onClose }: { onClose: () => void }) {
  const { enabled, gains } = useMusicEqualizer();
  const id = useId();
  const [target, setTarget] = useState<Target>(0);
  const [editing, setEditing] = useState(false);
  const activeEdit = useRef(false);
  const band = useRef(0);
  const nextGains = useRef(gains);
  const graph = useRef<HTMLDivElement>(null);
  const controls = useRef<HTMLElement>(null);
  const switchButton = useRef<HTMLButtonElement>(null);
  const drag = useRef<{ pointer: number; start: number; moved: boolean } | null>(null);
  const pendingWrite = useRef(0);
  const [presetsOpen, setPresetsOpen] = useState(false);
  const [optionFocus, setOptionFocus] = useState<string>(EQUALIZER_PRESETS[0].id);
  const preset = EQUALIZER_PRESETS.find(({ gains: curve }) => curve.every((gain, index) => gain === gains[index]));
  const toggleLabel = enabled ? "Disable equalizer" : "Enable equalizer";
  nextGains.current = gains;

  function edit(value: boolean) {
    activeEdit.current = value;
    setEditing(value);
  }

  function focus(next: Target) {
    if (typeof next === "number") band.current = next;
    setTarget(next);
    const selector = next === "preset" ? '[data-preference-picker="equalizer-preset"] [aria-haspopup="listbox"]'
      : `[data-music-eq-target="${next}"]`;
    controls.current?.querySelector<HTMLButtonElement>(selector)?.focus({ preventScroll: true });
  }

  useLayoutEffect(() => {
    focus(0);
  }, []);

  function save(enabled: boolean, gains: number[]) {
    const revision = ++pendingWrite.current;
    void setMusicEqualizer({ enabled, gains }).catch(error => {
      if (revision === pendingWrite.current) toast(errorText(error), "warn");
    });
  }

  function change(index: number, gain: number) {
    const value = Math.min(EQUALIZER_MAX_DB, Math.max(EQUALIZER_MIN_DB, Math.round(gain)));
    if (value === nextGains.current[index]) return;
    const next = nextGains.current.map((previous, position) => position === index ? value : previous);
    nextGains.current = next;
    save(getMusicEqualizer().enabled, next);
  }

  function toggle() {
    save(!getMusicEqualizer().enabled, nextGains.current);
  }

  function openPresets() {
    edit(false);
    setOptionFocus(preset?.id ?? EQUALIZER_PRESETS[0].id);
    setPresetsOpen(true);
  }

  function selectPreset(id: string) {
    const choice = EQUALIZER_PRESETS.find((item) => item.id === id);
    if (choice) {
      nextGains.current = [...choice.gains];
      save(getMusicEqualizer().enabled, nextGains.current);
    }
    setPresetsOpen(false);
    focus("preset");
  }

  function dismissPresets() {
    setPresetsOpen(false);
    const panel = controls.current;
    panel?.ownerDocument.defaultView?.requestAnimationFrame(() => {
      if (panel.isConnected && panel.ownerDocument.activeElement === panel.ownerDocument.body) focus("preset");
    });
  }

  useInput((action, repeat, phase) => {
    if (phase === "release") return "silent";
    if (action === "x") {
      if (repeat) return "silent";
      const feedback = prepareControlFeedback(switchButton.current, "a");
      toggle();
      feedback?.();
      return "silent";
    }
    if (presetsOpen) {
      if (action === "b" && !repeat) {
        setPresetsOpen(false);
        focus("preset");
      } else if (action === "a" && !repeat) selectPreset(optionFocus);
      else if (action === "up" || action === "down") {
        const index = EQUALIZER_PRESETS.findIndex((item) => item.id === optionFocus);
        const next = EQUALIZER_PRESETS[index + (action === "up" ? -1 : 1)];
        if (!next) return "edge";
        setOptionFocus(next.id);
        return;
      }
      return "silent";
    }
    if (action === "b") {
      if (repeat) return "silent";
      if (activeEdit.current) edit(false);
      else onClose();
      return;
    }
    if (activeEdit.current && (action === "lb" || action === "rb")) {
      const index = band.current;
      const jump = sliderJump(action, nextGains.current[index], EQUALIZER_MIN_DB, EQUALIZER_MAX_DB);
      if (jump !== undefined) change(index, jump);
      return "silent";
    }
    const onSwitch = target === "switch";
    const onPreset = target === "preset";
    if (action === "a") {
      if (repeat) return "silent";
      if (onSwitch) toggle();
      else if (onPreset) { openPresets(); return "silent"; }
      else edit(!activeEdit.current);
      return;
    }
    if (action === "up" || action === "down") {
      if (onSwitch) {
        if (action === "up") return "edge";
        focus(band.current);
      } else if (onPreset) {
        if (action === "down") return "edge";
        focus(band.current);
      } else if (activeEdit.current) {
        change(band.current, nextGains.current[band.current] + (action === "up" ? 1 : -1));
        return "silent";
      } else if (action === "up") focus("switch");
      else focus("preset");
      return;
    }
    if (action === "left" || action === "right") {
      if (onSwitch || onPreset || activeEdit.current) return "edge";
      const next = band.current + (action === "right" ? 1 : -1);
      if (next < 0 || next >= positions.length) return "edge";
      focus(next);
      return;
    }
    return "silent";
  }, Layer.modal);
  useRightStick(direction => {
    change(band.current, nextGains.current[band.current] + (direction === "right" ? 1 : -1));
  }, Layer.modal, !presetsOpen && typeof target === "number", "level");
  useHints(presetsOpen ? [
    ["dpad", "Move"], ["b", "Back"], ["a", "Select"],
  ] : [
    ["dpad", editing ? "Adjust gain" : "Move"],
    ["a", target === "preset" ? "Select" : target === "switch" ? (enabled ? "Turn off" : "Turn on") : editing ? "Done" : "Edit"],
    ["b", editing ? "Done" : "Back"],
  ], Layer.modal);

  function track(event: PointerEvent<HTMLButtonElement>, index: number) {
    const movement = drag.current;
    if (!movement || movement.pointer !== event.pointerId) return;
    const rect = graph.current?.getBoundingClientRect();
    if (!rect?.height || (!movement.moved && Math.abs(event.clientY - movement.start) < 3)) return;
    movement.moved = true;
    change(index, EQUALIZER_MAX_DB - range * (event.clientY - rect.top) / rect.height);
  }

  const points = positions.map((x, index) => [x, yAt(gains[index])] as const);
  let curve = `M ${points[0][0]} ${points[0][1]}`;
  // Horizontal tangents through each band keep the line smooth without exceeding either gain.
  for (let index = 1; index < points.length; index++) {
    const [previousX, previousY] = points[index - 1];
    const [x, y] = points[index];
    const midpoint = (previousX + x) / 2;
    curve += ` C ${midpoint} ${previousY}, ${midpoint} ${y}, ${x} ${y}`;
  }

  return <PanelSection className="aster-modal" role="dialog" aria-modal="true" aria-labelledby={`${id}-heading`}>
    <section className="cc-speaker-page cc-speaker-levels music-eq-page" ref={controls}>
      <h2 id={`${id}-heading`}>{t("Equalizer")}</h2>
      <div className="cc-speaker-levels-details music-eq-details">
        <p>{t("Adjust the sound of Spotify and local music.")}</p>
        <button type="button" className={`music-eq-enable ui-focusable${target === "switch" && !presetsOpen ? " is-focused" : ""}`}
          ref={switchButton} role="switch" aria-checked={enabled} aria-label={t("Equalizer")} aria-keyshortcuts="F"
          data-music-eq-target="switch" onClick={toggle}
          tabIndex={target === "switch" ? 0 : -1} onFocus={() => { edit(false); setTarget("switch"); }}>
          <span aria-hidden="true"><Glyph b="x" /></span>
          <span>{t(toggleLabel)}</span>
          <ToggleMark on={enabled} />
        </button>
      </div>
      <div className="cc-speaker-levels-layout">
        <div className="music-eq-chart" data-enabled={enabled}>
          <div className="music-eq-plot" ref={graph}>
            <svg className="music-eq-line" viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">
              {ticks.map(gain => <line key={gain} x1={0} x2={100} y1={yAt(gain)} y2={yAt(gain)}
                className={gain === 0 ? "music-eq-zero" : undefined} vectorEffect="non-scaling-stroke" />)}
              {positions.map(x => <line key={x} x1={x} x2={x} y1={0} y2={100} vectorEffect="non-scaling-stroke" />)}
              {/* The line is drawn through CSS so that it glides to its new shape with the points. */}
              <path style={{ d: `path("${curve}")` } as CSSProperties} vectorEffect="non-scaling-stroke" />
            </svg>
            {ticks.map(gain => <span className="music-eq-tick" key={gain} style={{ top: `${yAt(gain)}%` }} aria-hidden="true">{gainText(gain)}</span>)}
            {EQUALIZER_FREQUENCIES.map((frequency, index) => {
              const label = bandTitle(frequency);
              const focused = target === index;
              return <div key={frequency} className="music-eq-band"
                data-edge={index === 0 ? "start" : index === positions.length - 1 ? "end" : undefined}
                style={{ "--band-x": `${positions[index]}%`, "--band-y": `${yAt(gains[index])}%` } as CSSProperties}>
                <span className="music-eq-frequency" aria-hidden="true">
                  <span>{bandTitle(frequency, true)}</span>
                  <span>{frequency < 1000 ? frequency : `${frequency / 1000}k`}</span>
                </span>
                <button type="button" className={`music-eq-point ui-focusable${focused ? " is-focused" : ""}${focused && editing ? " is-editing" : ""}`}
                  role="slider" aria-label={label} aria-valuemin={EQUALIZER_MIN_DB} aria-valuemax={EQUALIZER_MAX_DB}
                  aria-valuenow={gains[index]} aria-valuetext={gainText(gains[index])} aria-readonly={!(focused && editing)}
                  tabIndex={focused ? 0 : -1} data-music-eq-target={index}
                  onFocus={() => {
                    if (band.current !== index) edit(false);
                    band.current = index;
                    setTarget(index);
                  }}
                  onClick={() => edit(true)}
                  onPointerDown={(event) => {
                    if (event.button !== 0) return;
                    band.current = index;
                    setTarget(index);
                    edit(true);
                    drag.current = { pointer: event.pointerId, start: event.clientY, moved: false };
                    event.currentTarget.setPointerCapture(event.pointerId);
                  }}
                  onPointerMove={event => track(event, index)}
                  onPointerUp={event => { track(event, index); drag.current = null; }}
                  onLostPointerCapture={() => { drag.current = null; }}>
                  {focused && <span className="music-eq-value" aria-hidden="true">{gainText(gains[index])}</span>}
                </button>
              </div>;
            })}
          </div>
        </div>
        <div className="music-eq-preset">
          <PreferenceDropdown id="equalizer-preset" label={t("EQ preset")} selected={preset?.id ?? ""}
            display={preset ? undefined : t("Custom EQ")}
            options={EQUALIZER_PRESETS.map(({ id, label }) => ({ id, label: t(label) }))}
            open={presetsOpen} focused={target === "preset"} optionFocus={optionFocus}
            onOpen={openPresets} onFocus={() => { edit(false); setTarget("preset"); }}
            onFocusOption={setOptionFocus} onSelect={selectPreset} onDismiss={dismissPresets} />
        </div>
      </div>
    </section>
  </PanelSection>;
}
