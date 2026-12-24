import { useEffect, useRef } from "react";
import { useReducedMotion } from "motion/react";
import { t } from "../i18n";

export function ScrollingDescription({ text, className }: { text: string; className: string }) {
  const viewport = useRef<HTMLDivElement>(null);
  const content = useRef<HTMLParagraphElement>(null);
  const reduced = useReducedMotion();
  useEffect(() => {
    const frame = viewport.current, paragraph = content.current;
    if (!frame || !paragraph || reduced) return;
    let animation: Animation | undefined;
    let visible = true;
    const syncPlayback = () => {
      if (!animation) return;
      if (visible && !document.hidden) animation.play();
      else animation.pause();
    };
    const measure = () => {
      animation?.cancel();
      animation = undefined;
      const overflow = paragraph.offsetHeight - frame.clientHeight;
      if (overflow < 2) return;
      const pause = 3000;
      const line = parseFloat(getComputedStyle(paragraph).lineHeight);
      const travel = overflow / (line * .65) * 1000;
      // At the end the text fades out, goes back to the top while unseen and fades in from its start:
      // never a jump back to the top in view.
      // Still at the end for 2 s, so the last lines can be read, before it fades out.
      const fade = 600, rest = 2000;
      const duration = fade + pause + travel + rest + fade;
      const top = "translateY(0)", end = "translateY(-" + overflow + "px)";
      const at = (ms: number) => ms / duration;
      animation = paragraph.animate([
        { transform: top, opacity: 0, offset: 0 },
        { transform: top, opacity: 1, offset: at(fade), easing: "linear" },
        { transform: top, opacity: 1, offset: at(fade + pause) },
        { transform: end, opacity: 1, offset: at(fade + pause + travel) },
        { transform: end, opacity: 1, offset: at(fade + pause + travel + rest), easing: "ease-in" },
        { transform: end, opacity: 0, offset: 1 },
      ], { duration, iterations: Infinity, easing: "linear" });
      // The first time it is simply there, already faded in.
      animation.currentTime = fade;
      syncPlayback();
    };
    const size = new ResizeObserver(measure);
    size.observe(frame);
    size.observe(paragraph);
    const intersection = new IntersectionObserver(([entry]) => { visible = entry.isIntersecting; syncPlayback(); });
    intersection.observe(frame);
    document.addEventListener("visibilitychange", syncPlayback);
    return () => {
      size.disconnect(); intersection.disconnect(); animation?.cancel();
      document.removeEventListener("visibilitychange", syncPlayback);
    };
  }, [text, reduced]);
  return <div ref={viewport} className={className} tabIndex={reduced ? 0 : undefined}
    role={reduced ? "region" : undefined} aria-label={reduced ? t("Description") : undefined}><p ref={content}>{text}</p></div>;
}
