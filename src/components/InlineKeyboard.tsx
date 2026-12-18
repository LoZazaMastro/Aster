import { pagePopupHost, useSurfaceSuspended } from "../surface";
import { useLayoutEffect, useRef, type ReactNode, type RefObject } from "react";
import { createPortal } from "react-dom";
import { panelEntry, usePanelEntry } from "../panelMotion";
import { motion } from "motion/react";
import { Layer, useInput, useTextEntry } from "../input";
import { useHints } from "./Hints";
import { focusKeyboardField, repeatKeyboardButton, useKeyboard, useKeyboardHints } from "./Keyboard";
import "./inline-keyboard.css";

type TextField = HTMLInputElement | HTMLTextAreaElement;
type Props = {
  field: RefObject<TextField | null>;
  value: string;
  onChange: (value: string) => void;
  onConfirm: (value: string) => void;
  onCancel: () => void;
  multiline?: boolean;
  maxLength?: number;
  inputPriority?: number;
  restoreOnCancel?: boolean;
  passHome?: boolean;
  onExitUp?: () => boolean;
  allowPointer?: RefObject<HTMLElement | null>;
  /** A search: B and Esc keep what was typed and run it, as Enter does. An empty field just closes. */
  search?: boolean;
  children?: ReactNode;
};

const canScroll = (element: HTMLElement) => /auto|scroll/.test(getComputedStyle(element).overflowY);

function scrollContainer(field: HTMLElement) {
  for (let ancestor = field.parentElement; ancestor && ancestor !== document.body; ancestor = ancestor.parentElement) {
    if (canScroll(ancestor)) return ancestor;
  }
  return null;
}

/** A controller keyboard that edits the field already mounted on the screen. */
export function InlineKeyboard({
  field, value, onChange, onConfirm, onCancel, multiline, maxLength,
  inputPriority = Layer.modal + 5, restoreOnCancel = true, passHome = false, onExitUp, allowPointer, search = false, children,
}: Props) {
  const suspended = useSurfaceSuspended();
  const opening = useRef(value);
  const panel = useRef<HTMLDivElement>(null);
  const animateEntry = usePanelEntry();
  const callbacks = useRef({ value, onChange, onConfirm, onCancel, restoreOnCancel, search });
  callbacks.current = { value, onChange, onConfirm, onCancel, restoreOnCancel, search };
  const confirm = () => callbacks.current.onConfirm(callbacks.current.value);
  const cancel = () => {
    const callbacksAtClose = callbacks.current;
    if (callbacksAtClose.search && callbacksAtClose.value.trim()) return callbacksAtClose.onConfirm(callbacksAtClose.value);
    if (callbacksAtClose.restoreOnCancel) callbacksAtClose.onChange(opening.current);
    callbacksAtClose.onCancel();
  };
  const kb = useKeyboard({ field, value, onChange, onDone: confirm, onExitUp, multiline, maxLength });
  useTextEntry(passHome);
  const initialized = useRef(false);
  const variant = useRef(false);
  variant.current = kb.choosingVariant;

  useInput((action, repeat, phase) => {
    if (action === "b" && !kb.choosingVariant) return cancel();
    if (action === "home" && passHome) return false;
    if (action === "menu" && !kb.choosingVariant) return confirm();
    const result = kb.handle(action, repeat, phase);
    return result === false ? "silent" : result;
  }, inputPriority, true, repeatKeyboardButton);
  const hints = useKeyboardHints(multiline);
  useHints([...hints, ["b", search ? "Done" : "Cancel"]], inputPriority);

  useLayoutEffect(() => {
    const input = field.current;
    const dock = panel.current;
    if (!input || !dock || suspended) return;
    const doc = input.ownerDocument;
    const priorFocus = doc.activeElement instanceof HTMLElement ? doc.activeElement : null;
    const insideDock = dock.contains(input);
    const scrolling = insideDock ? null : scrollContainer(input);
    const owner = insideDock ? null : input.closest<HTMLElement>(".game-workspace-frame, .aster-modal, .aster-tab-page, .setup-weather-screen")
      ?? input.closest<HTMLElement>("[role=dialog]") ?? input.closest<HTMLElement>("form");
    const priorPadding = scrolling?.style.paddingBottom ?? "";
    const normalPadding = scrolling ? parseFloat(getComputedStyle(scrolling).paddingBottom) || 0 : 0;
    const priorTranslate = owner?.style.translate ?? "";
    const inputMode = input.getAttribute("inputmode");
    input.inputMode = "none";
    input.dataset.asterInlineField = "";
    focusKeyboardField(input);
    if (!initialized.current) {
      initialized.current = true;
      input.setSelectionRange(input.value.length, input.value.length);
    }

    const keepVisible = () => {
      if (insideDock) return;
      const boundary = dock.getBoundingClientRect().top - 22;
      if (scrolling) {
        const area = scrolling.getBoundingClientRect();
        const control = input.getBoundingClientRect();
        const lower = Math.min(boundary, area.bottom - 10);
        const upper = Math.max(10, area.top + 10);
        const overlap = Math.ceil(control.bottom - lower);
        if (overlap > 0) {
          const padding = Math.max(normalPadding + overlap, parseFloat(scrolling.style.paddingBottom) || 0);
          scrolling.style.paddingBottom = padding + "px";
          scrolling.scrollTo({ top: scrolling.scrollTop + overlap, behavior: "instant" });
        } else if (control.top < upper) {
          scrolling.scrollTo({ top: scrolling.scrollTop + control.top - upper, behavior: "instant" });
        }
      }
      const overlap = Math.ceil(input.getBoundingClientRect().bottom - boundary);
      if (owner && overlap > 0) {
        const currentShift = owner.style.translate === priorTranslate ? 0 : -(parseFloat(owner.style.translate.split(" ")[1]) || 0);
        owner.style.translate = "0 " + -(currentShift + overlap) + "px";
      }
    };
    keepVisible();
    const observer = new ResizeObserver(keepVisible);
    observer.observe(dock);
    const preventOtherPointerActions = (event: Event) => {
      const target = event.target;
      if (!(target instanceof Node) || dock.contains(target) || input.contains(target) || allowPointer?.current?.contains(target) ||
          (target instanceof Element && input.form?.contains(target.closest("[data-aster-search-submit]"))) ||
          (target instanceof Element && target.closest(".app > .hintbar"))) return;
      event.preventDefault();
      event.stopImmediatePropagation();
    };
    const key = (event: Event) => {
      if (!(event instanceof KeyboardEvent)) return;
      if (event.isComposing || event.keyCode === 229) return;
      const canConfirm = event.key === "Enter" && (!multiline || event.metaKey || event.ctrlKey);
      if (event.key === "Enter" || multiline && (event.key === "ArrowUp" || event.key === "ArrowDown")) event.stopPropagation();
      if (!canConfirm && event.key !== "Escape") return;
      if (event.key === "Escape" && variant.current) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      if (event.repeat) return;
      if (canConfirm) confirm();
      else cancel();
    };
    input.addEventListener("keydown", key, true);
    doc.addEventListener("pointerdown", preventOtherPointerActions, true);
    doc.addEventListener("click", preventOtherPointerActions, true);
    window.addEventListener("resize", keepVisible);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", keepVisible);
      input.removeEventListener("keydown", key, true);
      doc.removeEventListener("pointerdown", preventOtherPointerActions, true);
      doc.removeEventListener("click", preventOtherPointerActions, true);
      if (scrolling) scrolling.style.paddingBottom = priorPadding;
      if (owner) owner.style.translate = priorTranslate;
      if (inputMode === null) input.removeAttribute("inputmode");
      else input.setAttribute("inputmode", inputMode);
      delete input.dataset.asterInlineField;
      if (insideDock && priorFocus?.isConnected && doc.activeElement === input) priorFocus.focus({ preventScroll: true });
    };
  }, [field, multiline, allowPointer, suspended]);

  const overlay = <motion.div className="aster-inline-keyboard" ref={panel}
    {...panelEntry(animateEntry)}>
    {children}
    {kb.view(true)}
  </motion.div>;
  return createPortal(overlay, pagePopupHost());
}
