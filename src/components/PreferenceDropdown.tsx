import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useEffect, useId, useLayoutEffect, useRef, useState, type ComponentPropsWithoutRef, type CSSProperties, type ReactNode, type RefObject } from "react";
import { createPortal } from "react-dom";
import { navigationScrollBehavior } from "../input";
import { ease } from "../motion";
import { sound } from "../sound";
import { SetupAction } from "./SetupAction";
import { SetupScroll } from "./SetupScroll";
import "./setup-news.css";

export type PreferenceOption = { id: string; label: ReactNode; disabled?: boolean };
export type PreferenceTrigger = Pick<ComponentPropsWithoutRef<"button">,
  "aria-expanded" | "aria-haspopup" | "aria-controls" | "tabIndex" | "onClick" | "onFocus">;

type Props = {
  id: string;
  label: string;
  detail?: ReactNode;
  leading?: ReactNode;
  selected: string;
  options: readonly PreferenceOption[];
  selectedOptions?: readonly string[];
  display?: ReactNode;
  open: boolean;
  focused: boolean;
  optionFocus: string;
  onOpen: () => void;
  onFocus?: () => void;
  onFocusOption: (id: string) => void;
  onSelect: (id: string) => void;
  onDismiss?: () => void;
  trigger?: (attributes: PreferenceTrigger) => ReactNode;
  popupHost?: RefObject<HTMLElement | null>;
};

export function PreferenceDropdown({ id, label, detail, leading, selected, options, selectedOptions, display, open, focused, optionFocus, onOpen, onFocus, onFocusOption, onSelect, onDismiss, trigger, popupHost }: Props) {
  const token = useId();
  const root = useRef<HTMLDivElement>(null);
  const field = useRef<HTMLDivElement>(null);
  const popover = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const wasOpen = useRef(open);
  const reduced = !!useReducedMotion();
  const [position, setPosition] = useState<{ top: boolean; space: number; left: number; edge: number; width: number }>();
  const layer = popupHost?.current;
  const selectedLabel = display ?? options.find((option) => option.id === selected)?.label ?? selected;
  const labelId = `${token}-label`;
  const valueId = `${token}-value`;
  const detailId = `${token}-detail`;
  const listId = `${token}-list`;
  const attributes: PreferenceTrigger = {
    "aria-expanded": open, "aria-haspopup": "listbox", "aria-controls": open ? listId : undefined,
    tabIndex: open ? -1 : undefined, onFocus, onClick: onOpen,
  };

  useLayoutEffect(() => {
    if (wasOpen.current === open) return;
    wasOpen.current = open;
    if (open) sound.dropdownOpen();
    else sound.dropdownClose();
  }, [open]);

  useEffect(() => {
    if (!open || !onDismiss) return;
    const doc = root.current?.ownerDocument ?? document;
    const outside = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (target && !root.current?.contains(target) && !popover.current?.contains(target)) onDismiss();
    };
    doc.addEventListener("pointerdown", outside);
    return () => doc.removeEventListener("pointerdown", outside);
  }, [open, onDismiss]);

  useLayoutEffect(() => {
    const anchor = field.current;
    if (!open || !anchor) return;
    const doc = anchor.ownerDocument;
    const win = doc.defaultView ?? window;
    const clips: { element: HTMLElement; x: boolean; y: boolean }[] = [];
    for (let parent = anchor.parentElement; parent && parent !== doc.body; parent = parent.parentElement) {
      const { overflowX, overflowY } = win.getComputedStyle(parent);
      const x = !layer && /auto|scroll|hidden|clip/.test(overflowX);
      const y = /auto|scroll|hidden|clip/.test(overflowY);
      if (x || y) clips.push({ element: parent, x, y });
    }
    const measure = () => {
      const bounds = anchor.getBoundingClientRect();
      let top = 0;
      let bottom = win.innerHeight;
      let inlineStart = 0;
      let inlineEnd = win.innerWidth;
      for (const clip of clips) {
        const rect = clip.element.getBoundingClientRect();
        if (clip.y) {
          top = Math.max(top, rect.top);
          bottom = Math.min(bottom, rect.bottom);
        }
        if (clip.x) {
          inlineStart = Math.max(inlineStart, rect.left);
          inlineEnd = Math.min(inlineEnd, rect.right);
        }
      }
      const rem = parseFloat(win.getComputedStyle(doc.documentElement).fontSize);
      const below = bottom - bounds.top - 4;
      const above = bounds.bottom - top - 4;
      const content = list.current?.scrollHeight ?? options.length * Math.max(32, 3.35 * rem);
      const needed = Math.min(content, .4 * win.innerHeight, Math.max(150, 22 * rem)) + 1.2 * rem + 2;
      const opensUp = below < needed && above > below;
      const space = Math.max(0, Math.floor(opensUp ? above : below));
      const maxWidth = Math.max(0, inlineEnd - inlineStart - 24);
      const width = Math.min(maxWidth, Math.max(bounds.width, 220));
      const viewportLeft = Math.min(Math.max(inlineStart + 12, bounds.left), inlineEnd - width - 12);
      const left = layer ? viewportLeft : viewportLeft - bounds.left;
      const edge = opensUp ? win.innerHeight - bounds.bottom : bounds.top;
      setPosition((previous) => previous?.top === opensUp && previous.space === space &&
        previous.left === left && previous.edge === edge && previous.width === width
        ? previous : { top: opensUp, space, left, edge, width });
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(anchor);
    clips.forEach((clip) => observer.observe(clip.element));
    win.addEventListener("resize", measure);
    win.addEventListener("scroll", measure, true);
    // Andrea, 22 Dec: while the RS menu changes width the open list follows its row, frame by frame. A row
    // that only moves (the menu around it growing or shrinking) is reported by none of the observers above.
    let at = anchor.getBoundingClientRect();
    let frame = win.requestAnimationFrame(function follow() {
      const now = anchor.getBoundingClientRect();
      if (now.left !== at.left || now.top !== at.top || now.width !== at.width || now.height !== at.height) { at = now; measure(); }
      frame = win.requestAnimationFrame(follow);
    });
    return () => {
      win.cancelAnimationFrame(frame);
      observer.disconnect();
      win.removeEventListener("resize", measure);
      win.removeEventListener("scroll", measure, true);
    };
  }, [open, options.length, layer]);

  useLayoutEffect(() => {
    if (!list.current) return;
    const doc = list.current.ownerDocument;
    const win = doc.defaultView ?? window;
    if (!open) {
      if (list.current.contains(doc.activeElement)) field.current?.querySelector("button")?.focus({ preventScroll: true });
      return;
    }
    const target = [...list.current.querySelectorAll<HTMLButtonElement>("[data-preference-option]")].find((item) => item.dataset.preferenceOption === optionFocus);
    target?.focus({ preventScroll: true });
    if (!target) return;
    const box = list.current.getBoundingClientRect();
    const item = target.getBoundingClientRect();
    const gutter = parseFloat(win.getComputedStyle(list.current).scrollPaddingBlockStart) || 0;
    const top = box.top + gutter;
    const bottom = box.bottom - gutter;
    const offset = item.top < top ? item.top - top : item.bottom > bottom ? item.bottom - bottom : 0;
    if (offset) list.current.scrollBy({ top: offset, behavior: navigationScrollBehavior(reduced) });
  }, [open, optionFocus, position, reduced]);

  const popup = <AnimatePresence>{open && <motion.div ref={popover} className={`setup-news-picker-popover${position?.top ? " opens-up" : ""}`}
        style={{ ...(position && { "--preference-space": `${position.space}px`,
          left: position.left, right: "auto", width: position.width }),
          ...(layer && !position && { visibility: "hidden" }), ...(layer && position && {
          position: "fixed", top: position.top ? "auto" : position.edge, bottom: position.top ? position.edge : "auto",
        }) } as CSSProperties}
        initial={reduced ? false : { opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0, pointerEvents: "none" }}
        transition={{ duration: reduced ? 0 : .17, ease }}>
        <SetupScroll label={label} className="setup-news-picker-scroll" viewportRef={list}>
          <div id={listId} role="listbox" aria-labelledby={trigger ? undefined : labelId} aria-label={trigger ? label : undefined}
            aria-multiselectable={selectedOptions ? true : undefined} className="setup-news-picker-options">
            {options.map(({ id: option, label: text, disabled }) => {
              const checked = selectedOptions ? selectedOptions.includes(option) : option === selected;
              return <SetupAction compact key={option} role="option" data-preference-option={option}
                focused={optionFocus === option} aria-selected={checked} aria-disabled={disabled || undefined}
                onFocus={() => onFocusOption(option)} onClick={disabled ? undefined : () => onSelect(option)}>
                <span className="setup-news-tick" aria-hidden="true">{checked ? "✓" : ""}</span>
                <span>{text}</span>
              </SetupAction>;
            })}
          </div>
        </SetupScroll>
      </motion.div>}</AnimatePresence>;

  return <div className={trigger ? `preference-custom${open ? " is-open" : ""}` : "setup-input-row setup-news-region-row"} data-preference-picker={id} ref={root}>
    {!trigger && <span className="setup-input-label"><span id={labelId} className={leading ? "settings-label-with-icon" : undefined}>{leading}{label}</span>{detail && <small className="aster-preference-detail" id={detailId}>{detail}</small>}</span>}
    <div className={`setup-input-field preference-field${open ? " is-open" : ""}`} ref={field}>
      {trigger ? trigger(attributes) : <button type="button" className={`prompt-input setup-input setup-news-select${focused && !open ? " is-focused" : ""}`}
        aria-labelledby={`${labelId} ${valueId}`} aria-describedby={detail ? detailId : undefined} {...attributes}>
        <span id={valueId}>{selectedLabel}</span><svg viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true"><path d="m5 7 5 5 5-5" /></svg>
      </button>}
      {layer ? createPortal(popup, layer) : popup}
    </div>
  </div>;
}
