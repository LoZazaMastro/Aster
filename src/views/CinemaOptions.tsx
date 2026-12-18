import { motion, useReducedMotion } from "motion/react";
import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { useHints, type Hint } from "../components/Hints";
import { PanelRowButton } from "../components/PanelList";
import { SetupScroll } from "../components/SetupScroll";
import { PreferenceDropdown } from "../components/PreferenceDropdown";
import { VolumeSlider } from "../components/VolumeSlider";
import { ShortcutGlyph, useShortcutIcons } from "../components/ShortcutGlyph";
import { useScrollFocus } from "../hooks";
import { t } from "../i18n";
import { useInput } from "../input";
import "./aster-settings.css";
import "./cinema-options.css";

/**
 * The player's options, built like Settings: Aster rows (PanelRowButton) with an icon and the value on the
 * right, grouped under section titles, in Aster's scroller. A choice opens the same dropdown
 * as Settings. B dismisses the dropdown first, then closes the panel.
 * The film stays visible behind a light veil.
 */
export type CinemaChoice = { id: string; label: ReactNode; detail?: ReactNode };
export type CinemaOption =
  | { kind: "choice"; id: string; icon: string; label: string; selected: string;
    /** The heading of its list, when the row's own label says too little there («Track» → «Subtitles»). */
    title?: string; value?: ReactNode; choices: CinemaChoice[]; choose: (id: string) => void;
    /** Shows `children(preview)` above the list while a choice has the focus (subtitle style). */
    preview?: boolean }
  | { kind: "adjust"; id: string; icon: string; label: string; value: ReactNode; adjust: (step: -1 | 1) => void }
  | { kind: "slider"; id: string; icon: string; label: string; value: number; maximum: number; valueLabel: string;
    adjust: (step: -1 | 1) => void; set: (value: number) => void }
  | { kind: "toggle"; id: string; icon: string; label: string; on: boolean; toggle: () => void };
export type CinemaOptionSection = { id: string; title: string; options: CinemaOption[] };

function OptionIcon({ name }: { name: string }) {
  const icons = useShortcutIcons(true);
  const icon = icons?.[`${name}-outline`];
  return icon ? <ShortcutGlyph icon={icon} /> : <svg className="aster-icon shortcut-glyph" aria-hidden="true" viewBox="0 0 24 24" />;
}

export function CinemaOptions({ sections, priority, active, onClose, preview, initial }: {
  sections: CinemaOptionSection[];
  priority: number;
  active: boolean;
  onClose: () => void;
  /** Drawn above a choice list that asks for it, with the choice under focus (or null on the rows). */
  preview?: (option: string, choice: string) => ReactNode;
  /** The option to open straight away (its list). */
  initial?: string;
}) {
  const reduced = !!useReducedMotion();
  const options = sections.flatMap((section) => section.options);
  const [focus, setFocus] = useState(() => initial && options.some(({ id }) => id === initial) ? initial : options[0]?.id ?? "");
  const [open, setOpen] = useState<string | null>(() => {
    const first = options.find(({ id }) => id === initial);
    return first?.kind === "choice" ? first.id : null;
  });
  const [choiceFocus, setChoiceFocus] = useState(() => {
    const first = options.find(({ id }) => id === initial);
    return first?.kind === "choice" ? first.selected : "";
  });
  const index = Math.max(0, options.findIndex(({ id }) => id === focus));
  const current = options[index];
  const list = open ? options.find((option): option is Extract<CinemaOption, { kind: "choice" }> => option.kind === "choice" && option.id === open) : undefined;
  const viewport = useRef<HTMLDivElement>(null);
  useScrollFocus(viewport, focus, { enabled: active && !list });
  // The focused row also takes the DOM focus, as in Settings, so the pointer and the keyboard agree.
  useLayoutEffect(() => {
    if (!active || open || document.documentElement.hasAttribute("data-pointer-navigation")) return;
    const control = viewport.current?.querySelector<HTMLElement>("button.is-focused, .aster-settings-volume.is-focused input");
    if (control && document.activeElement !== control) control.focus({ preventScroll: true });
  }, [active, focus, open]);

  const openList = (option: Extract<CinemaOption, { kind: "choice" }>) => {
    setFocus(option.id);
    setChoiceFocus(option.choices.some(({ id }) => id === option.selected) ? option.selected : option.choices[0]?.id ?? "");
    setOpen(option.id);
    return "silent" as const;
  };
  const closeList = () => { setOpen(null); return "silent" as const; };
  const activate = (option: CinemaOption) => {
    setFocus(option.id);
    if (option.kind === "choice") return openList(option);
    if (option.kind === "toggle") return option.toggle();
    if (option.kind === "slider") return "silent";
    return option.adjust(1);
  };
  const choose = (id: string) => {
    if (!list) return;
    if (id !== list.selected) list.choose(id);
    return closeList();
  };

  useInput((action, repeat) => {
    if (list) {
      if (action === "b") return closeList();
      if (action === "menu") return onClose();
      if (action === "a") return repeat ? "silent" : choose(choiceFocus);
      if (action === "up" || action === "down") {
        const at = list.choices.findIndex(({ id }) => id === choiceFocus);
        const next = list.choices[at + (action === "up" ? -1 : 1)];
        return next ? setChoiceFocus(next.id) : "edge";
      }
      return "silent";
    }
    if (action === "b" || action === "menu") return onClose();
    if (action === "a") return current ? current.kind === "choice" && repeat ? "silent" : activate(current) : "edge";
    if (action === "up" || action === "down") {
      const next = options[index + (action === "up" ? -1 : 1)];
      return next ? setFocus(next.id) : "edge";
    }
    if ((action === "left" || action === "right") && (current?.kind === "adjust" || current?.kind === "slider")) {
      return current.adjust(action === "left" ? -1 : 1);
    }
    return "silent";
  }, priority, active);
  const hints: Hint[] = list ? [["a", "Select"], ["b", "Back"]]
    : current?.kind === "adjust" || current?.kind === "slider" ? [["dpadx", "Adjust"], ["b", "Close"]]
    : [["a", "Select"], ["b", "Close"]];
  useHints(hints, priority, active);

  const slide = reduced ? { duration: 0 } : { duration: .24, ease: [.16, 1, .3, 1] as const };
  const value = (option: Exclude<CinemaOption, { kind: "slider" }>): ReactNode => option.kind === "toggle"
    ? <span aria-hidden="true" className={`switch${option.on ? " on" : ""}`}><span /></span>
    : option.kind === "adjust" ? option.value
    : option.value ?? option.choices.find(({ id }) => id === option.selected)?.label;

  const sample = list?.preview ? preview?.(list.id, choiceFocus) : null;
  return <>
    <motion.div className="cinema-options-veil" aria-hidden="true" initial={{ opacity: 0 }} animate={{ opacity: 1 }}
      transition={{ duration: reduced ? 0 : .2 }} onClick={onClose} />
    <motion.aside className="cinema-options aster-settings" role="dialog" aria-label={t("Options")}
      initial={reduced ? { opacity: 0 } : { opacity: 0, x: 28 }} animate={{ opacity: 1, x: 0 }} transition={slide}>
      <div className="cinema-options-level">
        <header className="cinema-options-heading"><h2>{t("Options")}</h2></header>
        {sample && <div className="cinema-options-preview">{sample}</div>}
        <SetupScroll viewportRef={viewport} label={t("Options")} className="cinema-options-rows" frameClassName="is-panel-list">
          {sections.map((section) => section.options.length > 0 && <section key={section.id} className="cinema-options-section aster-settings-rows" aria-label={section.title}>
            <h3 className="aster-settings-group">{section.title}</h3>
            {section.options.map((option) => option.kind === "slider"
              ? <div key={option.id} className={`setting aster-settings-volume${active && !open && option.id === focus ? " is-focused" : ""}`}>
                <span className="aster-settings-copy"><OptionIcon name={option.icon} /><strong>{option.label}</strong></span>
                <VolumeSlider label={option.label} value={option.value} max={option.maximum} step={5}
                  aria-valuetext={option.valueLabel} focused={active && !open && option.id === focus}
                  data-aster-navigation="" tabIndex={active && !open ? 0 : -1}
                  onFocus={() => setFocus(option.id)} onChange={option.set} />
                <output>{option.valueLabel}</output>
              </div> : option.kind === "choice"
              ? <PreferenceDropdown key={option.id} id={option.id} label={option.title ?? option.label}
                selected={option.selected} options={option.choices} display={value(option)}
                open={active && open === option.id} focused={active && !open && focus === option.id}
                optionFocus={choiceFocus} onOpen={() => open === option.id ? closeList() : openList(option)}
                onDismiss={closeList} onFocus={() => setFocus(option.id)} onFocusOption={setChoiceFocus} onSelect={choose}
                trigger={attrs => <PanelRowButton {...attrs} settings className="setting cinema-option-row is-choice"
                  focused={active && !open && focus === option.id} leading={<OptionIcon name={option.icon} />}
                  row={{ label: option.label, value: <>
                    <span className="cinema-option-value">{value(option)}</span>
                    <span className="cinema-option-more" aria-hidden="true"><OptionIcon name="chevron-down" /></span>
                  </> }} />} />
              : <PanelRowButton key={option.id} settings className={`setting cinema-option-row is-${option.kind}`}
                focused={active && !open && option.id === focus} leading={<OptionIcon name={option.icon} />}
                role={option.kind === "toggle" ? "switch" : undefined} aria-checked={option.kind === "toggle" ? option.on : undefined}
                row={{ label: option.label, value: <>
                  {option.kind === "adjust" && <span className="cinema-option-more" aria-hidden="true"><OptionIcon name="chevron-left" /></span>}
                  <span className="cinema-option-value">{value(option)}</span>
                  {option.kind === "adjust" && <span className="cinema-option-more" aria-hidden="true"><OptionIcon name="chevron-right" /></span>}
                </> }}
                onFocus={() => setFocus(option.id)} onClick={() => activate(option)} />)}
          </section>)}
        </SetupScroll>
      </div>
    </motion.aside>
  </>;
}

