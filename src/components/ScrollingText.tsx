import { useReducedMotion } from "motion/react";
import { useLayoutEffect, useRef } from "react";
import "./scrolling-text.css";

/** One line that slides to show its end when it is wider than its box, then fades back to the start:
 *  the same pace and pauses as an activity's title. Still with reduced motion. */
export function ScrollingText({ text, className }: { text: string; className?: string }) {
  const clip = useRef<HTMLSpanElement>(null);
  const line = useRef<HTMLSpanElement>(null);
  const reduced = useReducedMotion();
  useLayoutEffect(() => {
    const viewport = clip.current;
    const content = line.current;
    if (!viewport || !content || reduced) return;
    let animation: Animation | undefined;
    const position = () => {
      animation?.cancel();
      const pixels = content.offsetWidth - viewport.clientWidth;
      viewport.toggleAttribute("data-overflow", pixels > 1);
      if (pixels <= 1) return;
      const distance = pixels + 14;
      const travel = Math.max(850, distance / 0.052);
      const startHold = 1000;
      const arrival = startHold + travel;
      const fadeStart = arrival + 1500;
      const reset = fadeStart + 160;
      const total = reset + 180;
      const end = `translateX(${-distance}px)`;
      animation = content.animate([
        { transform: "translateX(0)", opacity: 1, offset: 0 },
        { transform: "translateX(0)", opacity: 1, offset: startHold / total },
        { transform: end, opacity: 1, offset: arrival / total },
        { transform: end, opacity: 1, offset: fadeStart / total },
        { transform: end, opacity: 0, offset: reset / total - 0.0001 },
        { transform: "translateX(0)", opacity: 0, offset: reset / total },
        { transform: "translateX(0)", opacity: 1, offset: 1 },
      ], { duration: total, iterations: Infinity });
    };
    position();
    const resize = new ResizeObserver(position);
    resize.observe(viewport);
    resize.observe(content);
    return () => { resize.disconnect(); animation?.cancel(); viewport.removeAttribute("data-overflow"); };
  }, [text, reduced]);
  return <span ref={clip} className={"scrolling-text" + (className ? " " + className : "")} title={text}>
    <span ref={line}>{text}</span>
  </span>;
}
