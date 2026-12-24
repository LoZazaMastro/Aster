import { useScreenEntry } from "../motion";
import { usePanelEntry } from "../panelMotion";
import { Fragment, useEffect, useLayoutEffect, useRef, useState, type ComponentPropsWithRef, type ReactNode, type RefObject } from "react";
import { Layer, useInput } from "../input";
import { prepareControlFeedback } from "../sound";
import { useScrollFocus } from "../hooks";
import { Glyph } from "./Glyph";
import { useHints, type Hint } from "./Hints";
import { SetupScroll } from "./SetupScroll";
import { AsterSearchField } from "./AsterSearchField";
import type { Game } from "../types";
import { GameWorkspace } from "./GameWorkspace";
import { PreferenceDropdown, type PreferenceOption } from "./PreferenceDropdown";
import { VolumeSlider } from "./VolumeSlider";

type PanelChoice = {
  value: string;
  options: readonly PreferenceOption[];
  onSelect: (id: string) => void;
  onOpen?: () => void;
  selectedOptions?: readonly string[];
  display?: ReactNode;
  keepOpen?: boolean;
};
/** A slider row drawn as Settings draws its sliders: label, the bar, the value. `editing` while A has it. */
type PanelSlider = {
  value: number; max: number; text: ReactNode; editing: boolean;
  onChange?: (value: number) => void;
  onDirectChange?: (value: number) => void;
};
export type PanelRow = { id: string; label: string; leading?: ReactNode; sectionTitle?: string; detail?: ReactNode; image?: string; value?: ReactNode; run?: () => void; choice?: PanelChoice; scale?: PanelSlider; adjust?: (step: -1 | 1) => void; meter?: number; disabled?: boolean; pressed?: boolean; checked?: boolean; readOnly?: boolean; hint?: string };

/** Andrea, 14 Dec: what a row does when chosen («Uninstall», «Cancel download») is written only on the row
 *  in focus or under the pointer, with the button that does it just before the words. Used as a row's `value`. */
export function PanelRowAction({ label }: { label: string }) {
  return <span className="aster-row-action"><Glyph b="a" size={.8} />{label}</span>;
}

type PanelRowButtonProps = ComponentPropsWithRef<"button"> & {
  row: Pick<PanelRow, "label" | "detail" | "image" | "value" | "meter" | "disabled" | "leading">;
  focused?: boolean;
  leading?: ReactNode;
  settings?: boolean;
};

function PanelRowContents({ row, leading, settings }: Pick<PanelRowButtonProps, "row" | "leading" | "settings">) {
  return <>
    <span className={settings ? "aster-row-content aster-settings-copy" : "aster-row-content"}>
      {leading ?? row.leading ?? (row.image && <img src={row.image} alt="" loading="lazy" />)}
      <span><strong>{row.label}</strong>{row.detail && <small>{row.detail}</small>}</span>
    </span>
    {row.meter != null && <span className="aster-row-meter" aria-hidden="true"><i style={{ width: `${row.meter}%` }} /></span>}
    {row.value != null && <span className="aster-row-value">{row.value}</span>}
  </>;
}

export function PanelRowButton({ row, focused, leading, settings, className = "", ...props }: PanelRowButtonProps) {
  return <button type="button" className={`aster-row${focused ? " is-focused" : ""}${className ? " " + className : ""}`}
    disabled={row.disabled} {...props}>
    <PanelRowContents row={row} leading={leading} settings={settings} />
  </button>;
}

type PanelSearch = { field: RefObject<HTMLInputElement | null>; label: string; value: string; change: (text: string) => void; submit: (text: string) => void; edit: () => void; pinned?: boolean };

export function PanelList({ title, titleContent, rows: items, search, onClose, onSkip, children, footer, context, active = true, overlay = true, inputPriority, guideTarget, themedScroll = false, game, gameClassName, initialId, backLabel = "Back", syncFocus = false, focusEmpty = false, settingsRows = false, canonical = false, entryAnimation = true, embedded = false, extraHints, closeWithMenu = false, onFocusRow }: {
  /** Told which row has the focus, for commands a screen adds on top (X, Y). */
  onFocusRow?: (id: string) => void;
  title: string;
  titleContent?: ReactNode;
  rows: PanelRow[];
  search?: PanelSearch;
  onClose?: () => void;
  onSkip?: () => void;
  children?: ReactNode;
  footer?: ReactNode;
  context?: (row: PanelRow, choice?: ReactNode, choiceId?: string) => ReactNode;
  active?: boolean;
  overlay?: boolean;
  inputPriority?: number;
  guideTarget?: string;
  themedScroll?: boolean;
  game?: Game;
  gameClassName?: string;
  initialId?: string;
  backLabel?: string;
  syncFocus?: boolean;
  focusEmpty?: boolean;
  settingsRows?: boolean;
  /** Andrea, 10 Dec (E79): Settings' own rows, dropdowns, sliders and switches. Only where he asked for them;
   *  the other dialogs keep their look. */
  canonical?: boolean;
  entryAnimation?: boolean;
  embedded?: boolean;
  extraHints?: readonly Hint[];
  closeWithMenu?: boolean;
}) {
  const animateEntry = usePanelEntry() && entryAnimation;
  const page = useScreenEntry<HTMLElement>(entryAnimation && !game && !embedded ? title : null);
  const [selected, setSelected] = useState<string | null>(initialId ?? null);
  const [openChoice, setOpenChoice] = useState<string | null>(null);
  const [optionFocus, setOptionFocus] = useState("");
  const rows: PanelRow[] = search ? [{ id: "search", label: search.label, run: search.edit }, ...items] : items;
  const found = rows.findIndex((row) => row.id === selected && !row.disabled);
  // A focused row that goes away (a folder just removed) hands the focus to its neighbour, not back to the top.
  const lastIndex = useRef(-1);
  let i = found;
  if (i < 0 && selected !== null && lastIndex.current >= 0) {
    const from = Math.min(lastIndex.current, rows.length - 1);
    for (let n = from; n >= 0 && i < 0; n--) if (!rows[n].disabled) i = n;
  }
  if (i < 0) i = rows.findIndex((row) => !row.disabled);
  useEffect(() => { if (found >= 0) lastIndex.current = found; }, [found]);
  const list = useRef<HTMLDivElement>(null);
  const openRow = rows.find((row) => row.id === openChoice && !row.disabled && row.choice);
  useScrollFocus(list, rows[i]?.id, { enabled: active && !openRow });
  const focusedId = rows[i]?.id;
  useEffect(() => { if (focusedId) onFocusRow?.(focusedId); }, [focusedId]); // eslint-disable-line react-hooks/exhaustive-deps
  const canFocusEmptyPanel = (focusEmpty || Boolean(footer)) && overlay && !game && !embedded;
  useLayoutEffect(() => {
    if (!syncFocus || !active || openChoice) return;
    const element = list.current?.querySelector<HTMLElement>("button.is-focused, [data-panel-info].is-focused, .aster-settings-volume.is-focused > button")
      ?? (canFocusEmptyPanel && !focusedId ? page.current : null);
    if (element && element !== document.activeElement) element.focus({ preventScroll: true });
  }, [active, canFocusEmptyPanel, focusedId, openChoice, page, syncFocus]);
  const priority = inputPriority ?? (overlay ? Layer.modal : Layer.view);
  function dismissChoice() {
    setOpenChoice(null);
    const field = Array.from(list.current?.querySelectorAll<HTMLElement>("[data-preference-picker]") ?? [])
      .find((element) => element.dataset.preferencePicker === openChoice);
    field?.querySelector("button")?.focus({ preventScroll: true });
    return "silent" as const;
  }
  function activateRow(row: PanelRow) {
    if (!row.choice) {
      const control = row.checked === undefined ? null : list.current?.querySelector(`[data-guide-target="row-${CSS.escape(row.id)}"]`) ?? null;
      const feedback = prepareControlFeedback(control, "a");
      if (!feedback) return row.run?.();
      row.run?.();
      feedback();
      return "silent" as const;
    }
    if (openChoice === row.id) return dismissChoice();
    const { options, value } = row.choice;
    if (!options.length) return;
    row.choice.onOpen?.();
    setSelected(row.id);
    setOptionFocus(options.some(({ id }) => id === value) ? value : options[0].id);
    setOpenChoice(row.id);
    return "silent" as const;
  }
  function selectChoice(choice: PanelChoice, id: string) {
    if (!choice.options.some((option) => option.id === id && !option.disabled)) return "edge" as const;
    choice.onSelect(id);
    if (!choice.keepOpen) dismissChoice();
    return "silent" as const;
  }
  useInput((a, repeat) => {
    if (openRow?.choice) {
      const choice = openRow.choice;
      if (a === "b" || (a === "menu" && closeWithMenu)) return dismissChoice();
      if (a === "a") return repeat ? "silent" : selectChoice(choice, optionFocus);
      if (a === "up" || a === "down") {
        const next = choice.options[choice.options.findIndex(({ id }) => id === optionFocus) + (a === "up" ? -1 : 1)];
        return next ? setOptionFocus(next.id) : "edge";
      }
      return "silent";
    }
    if ((a === "b" || (a === "menu" && closeWithMenu)) && onClose) return onClose();
    if (a === "y" && search?.pinned) {
      setSelected("search");
      return search.edit();
    }
    if (a === "y" && onSkip) return onSkip();
    if (a === "a") {
      const row = rows[i];
      if (row?.readOnly) return "silent";
      return row && !row.disabled ? row.choice && repeat ? "silent" : activateRow(row) : "edge";
    }
    if ((a === "left" || a === "right") && rows[i]?.adjust) return rows[i].adjust?.(a === "left" ? -1 : 1);
    if (a === "up" || a === "down") {
      const step = a === "up" ? -1 : 1;
      let next = i + step;
      while (rows[next]?.disabled) next += step;
      if (!rows[next]) return "edge";
      if (search && rows[i]?.id === "search") search.field.current?.blur();
      setSelected(rows[next].id);
      return;
    }
    return overlay ? "silent" : false;
  }, priority, active);
  const action = openRow ? "Select" : rows[i]?.hint ?? "Select";
  const hints: Hint[] = onClose ? [["a", action], ["b", backLabel]] : [["a", action]];
  if (!openRow && (!rows[i] || rows[i].disabled || rows[i].readOnly)) hints.shift();
  else if (search && rows[i]?.id === "search") hints[0] = ["a", "Edit"];
  if (search?.pinned) hints.push(["y", "Search"]);
  else if (onSkip && !openRow) hints.push(["y", "Skip"]);
  if (rows[i]?.adjust) hints.unshift(["dpad", "Adjust"]);
  if (!openRow && extraHints) hints.push(...extraHints);
  useHints(hints, priority, active);
  const buttons = rows.map((row, n) => <Fragment key={row.id}>
    {row.sectionTitle && <h2 className={canonical ? "aster-settings-group" : "aster-list-section-title"}>{row.sectionTitle}</h2>}
    {search && row.id === "search" ?
    <div key={row.id} className={`aster-list-search${active && n === i ? " is-focused" : ""}`} data-guide-target="row-search"
      onFocus={() => setSelected(row.id)}>
      <AsterSearchField ref={search.field} aria-label={search.label} placeholder={search.label} focused={active && n === i}
        value={search.value} onChange={(event) => search.change(event.target.value)}
        submitLabel={search.label} submit={() => { search.submit(search.value); search.field.current?.blur(); }} />
    </div>
    : row.choice && !row.disabled ? <PreferenceDropdown key={row.id} id={row.id} label={row.label} detail={row.detail} leading={row.leading}
      selected={row.choice.value} options={row.choice.options} selectedOptions={row.choice.selectedOptions} display={row.choice.display}
      open={active && openRow?.id === row.id} focused={active && n === i && !openRow} optionFocus={optionFocus}
      onFocus={() => setSelected(row.id)} onOpen={() => activateRow(row)} onFocusOption={setOptionFocus}
      onDismiss={dismissChoice} onSelect={(id) => row.choice && selectChoice(row.choice, id)}
      trigger={settingsRows && !canonical ? (attributes) => <PanelRowButton {...attributes} className="setting"
        row={{ ...row, value: <>{row.choice?.display ?? row.choice?.options.find(option => option.id === row.choice?.value)?.label}<svg className="aster-panel-choice-chevron" viewBox="0 0 20 20"
          fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true"><path d="m5 7 5 5 5-5" /></svg></> }}
        focused={active && n === i && !openRow} data-guide-target={`row-${row.id}`} /> : undefined} />
    // Andrea, 10 Dec (E79): dropdowns, sliders and switches are drawn as in Settings, and only so.
    : row.scale && canonical ? <div key={row.id} className={`setting aster-settings-volume${active && n === i && !openRow && !row.scale.editing ? " is-focused" : ""}`} data-ranged>
      <button type="button" className="aster-settings-copy" aria-pressed={row.scale.editing} data-guide-target={`row-${row.id}`}
        onFocus={() => setSelected(row.id)} onClick={() => { setSelected(row.id); activateRow(row); }}>
        {row.leading}<strong>{row.label}</strong>
      </button>
      <VolumeSlider label={row.label} value={row.scale.value} max={row.scale.max} focused={active && row.scale.editing} tabIndex={-1}
        directFocused={active && n === i && !openRow && !row.disabled && !row.readOnly} onDirectChange={row.scale.onDirectChange}
        onChange={(value) => row.scale?.onChange?.(value)} onFocus={() => setSelected(row.id)} />
      <output>{row.scale.text}</output>
    </div>
    : row.readOnly ? <div data-panel-info={row.id} tabIndex={active ? 0 : -1}
      className={`aster-row aster-panel-info${settingsRows ? " setting" : ""}${active && n === i && !openRow ? " is-focused" : ""}`} onFocus={() => setSelected(row.id)}>
      <PanelRowContents row={settingsRows ? row : { label: row.label, detail: row.detail, leading: row.leading, meter: row.meter, value: row.value }} settings={canonical} />
    </div>
    : <PanelRowButton key={row.id} row={row} settings={canonical} className={settingsRows ? "setting" : undefined} focused={active && n === i && !openRow}
      aria-pressed={row.pressed} role={row.checked === undefined ? undefined : "switch"} aria-checked={row.checked}
      data-guide-target={`row-${row.id}`} onFocus={search || syncFocus || context ? () => setSelected(row.id) : undefined}
      onMouseDown={search?.pinned ? (event) => { if (event.button === 0) event.preventDefault(); } : undefined}
      onClick={(event) => {
        if (search?.pinned) event.currentTarget.focus({ preventScroll: true });
        setSelected(row.id);
        activateRow(row);
      }} />}
  </Fragment>);
  const rowButtons = search?.pinned ? buttons.slice(1) : buttons;
  const listContent = <>{rowButtons}{footer}</>;
  const renderedRows = themedScroll || game ? <SetupScroll className="aster-list" frameClassName="is-panel-list" viewportRef={list} label={title}>
      {settingsRows ? <div className={canonical ? "aster-panel-settings-rows aster-settings aster-settings-rows" : "aster-panel-settings-rows"} inert={!active}>{listContent}</div> : listContent}
    </SetupScroll> : <div className="aster-list" ref={list} data-guide-target={guideTarget}>{listContent}</div>;
  const current = items[i];
  const content = <>
    {search?.pinned && buttons[0]}
    {children}
    {context && current ? <div className="aster-settings-nested">
      {renderedRows}
      {context(current, openRow?.choice?.options.find(option => option.id === optionFocus)?.label, openRow ? optionFocus : undefined)}
    </div> : renderedRows}
  </>;
  if (game) return <GameWorkspace game={game} title={title} className={gameClassName}>{content}</GameWorkspace>;
  if (embedded) return content;
  return <section ref={page} className={(overlay ? "aster-modal" : "aster-tab-page") + (animateEntry ? " aster-screen-enter" : "")} role={overlay ? "dialog" : undefined} aria-modal={overlay || undefined} aria-label={title}
    tabIndex={canFocusEmptyPanel ? -1 : undefined}>
    <header className="aster-panel-heading">
      <h1>{titleContent ?? title}</h1>
    </header>
    {content}
  </section>;
}
