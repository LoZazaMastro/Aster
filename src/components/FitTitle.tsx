import { useLayoutEffect, useRef } from "react";

/**
 * A hero title that never cuts a word: when it would need more than `lines` lines at its full
 * size, the type steps down (to `floor` of the size at most) until it fits. Measured before
 * paint, so the first frame already has the final size.
 */
export function FitTitle({ text, lines = 2, floor = .55, className }: { text: string; lines?: number; floor?: number; className?: string }) {
  const ref = useRef<HTMLHeadingElement>(null);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const fit = () => {
      el.style.removeProperty("--fit");
      const count = () => {
        const style = getComputedStyle(el);
        const lineHeight = parseFloat(style.lineHeight) || parseFloat(style.fontSize) * 1.1;
        const inner = el.clientHeight - parseFloat(style.paddingTop) - parseFloat(style.paddingBottom);
        return Math.round(inner / lineHeight);
      };
      let scale = 1;
      while (count() > lines && scale > floor) {
        scale = Math.max(floor, +(scale - .04).toFixed(2));
        el.style.setProperty("--fit", String(scale));
      }
    };
    fit();
    const observer = new ResizeObserver(() => fit());
    if (el.parentElement) observer.observe(el.parentElement);
    void document.fonts?.ready.then(fit);
    return () => observer.disconnect();
  }, [text, lines, floor]);
  return <h1 ref={ref} className={className}>{text}</h1>;
}
