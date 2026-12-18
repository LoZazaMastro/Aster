import { useLayoutEffect, useRef, type RefObject } from "react";
import { useInputDevice } from "../input";

export function KeyboardCaret({ field, value, active }: {
  field: RefObject<HTMLInputElement | null>;
  value: string;
  active: boolean;
}) {
  const layer = useRef<HTMLSpanElement>(null);
  const mirror = useRef<HTMLSpanElement>(null);
  const mark = useRef<HTMLSpanElement>(null);
  const device = useInputDevice();
  const show = active && device === "pad";
  useLayoutEffect(() => {
    const input = field.current;
    const scene = layer.current;
    const measure = mirror.current;
    const cursor = mark.current;
    if (!show || !input || !scene || !measure || !cursor) return;
    const doc = input.ownerDocument;
    const range = doc.createRange();
    let frame = 0;
    const hide = () => {
      cursor.hidden = true;
      delete input.dataset.asterPadCaret;
    };
    const sync = () => {
      frame = 0;
      const offset = input.selectionEnd;
      if (doc.activeElement !== input || offset === null || input.selectionStart !== offset) return hide();
      const ownRect = scene.getBoundingClientRect();
      const inputRect = input.getBoundingClientRect();
      if (!ownRect.width || !ownRect.height) return hide();

      const css = getComputedStyle(input);
      measure.style.font = css.font;
      measure.style.letterSpacing = css.letterSpacing;
      measure.style.direction = css.direction;
      measure.style.textTransform = css.textTransform;
      const text = input.type === "password" ? "•".repeat(input.value.length) : input.value;
      if (measure.textContent !== text) measure.textContent = text;
      const scaleX = ownRect.width / scene.offsetWidth;
      const scaleY = ownRect.height / scene.offsetHeight;
      const textRect = measure.getBoundingClientRect();
      range.setStart(measure.firstChild ?? measure, offset);
      range.collapse(true);
      const prefix = text ? (range.getBoundingClientRect().left - textRect.left) / scaleX : 0;
      const border = parseFloat(css.borderLeftWidth) || 0;
      const padding = parseFloat(css.paddingLeft) || 0;
      const available = input.clientWidth - padding - (parseFloat(css.paddingRight) || 0);
      const remaining = Math.max(0, available - textRect.width / scaleX);
      const align = css.textAlign === "center" ? remaining / 2
        : css.textAlign === "right" || (css.textAlign === "start" && css.direction === "rtl") ? remaining : 0;
      const start = (inputRect.left - ownRect.left) / scaleX + border + padding;
      const rawX = start + align + prefix - input.scrollLeft;
      const x = Math.min(start + available, Math.max(start, rawX));
      if (Math.abs(rawX - x) > 1) input.scrollLeft += rawX - x;
      const height = Math.ceil(parseFloat(css.fontSize) || 16);
      cursor.style.left = `${x}px`;
      cursor.style.top = `${(inputRect.top - ownRect.top + inputRect.height / 2) / scaleY - height / 2}px`;
      cursor.style.height = `${height}px`;
      cursor.hidden = false;
      input.dataset.asterPadCaret = "";
    };
    const schedule = () => {
      if (!frame) frame = requestAnimationFrame(sync);
    };
    const resize = new ResizeObserver(schedule);
    resize.observe(input);
    for (const event of ["input", "focus", "scroll"]) input.addEventListener(event, schedule);
    input.addEventListener("blur", hide);
    doc.addEventListener("selectionchange", schedule);
    doc.fonts.addEventListener("loadingdone", schedule);
    sync();
    schedule();
    return () => {
      cancelAnimationFrame(frame);
      resize.disconnect();
      for (const event of ["input", "focus", "scroll"]) input.removeEventListener(event, schedule);
      input.removeEventListener("blur", hide);
      doc.removeEventListener("selectionchange", schedule);
      doc.fonts.removeEventListener("loadingdone", schedule);
      hide();
    };
  }, [field, show, value]);

  return show && <span className="aster-pad-caret" ref={layer} aria-hidden="true">
    <span className="aster-pad-caret-measure" ref={mirror} />
    <span className="aster-pad-caret-mark" ref={mark} hidden />
  </span>;
}
