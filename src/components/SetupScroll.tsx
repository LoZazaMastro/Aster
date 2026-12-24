import { useEffect, useRef, useState, type PointerEvent, type ReactNode, type RefObject } from "react";
import { motion } from "motion/react";
import "./setup-scroll.css";

type Props = {
  children: ReactNode; label: string; className?: string; frameClassName?: string;
  viewportRef?: RefObject<HTMLDivElement | null>;
  layoutScroll?: boolean;
};

export function SetupScroll({ children, label, className = "", frameClassName = "", viewportRef, layoutScroll = false }: Props) {
  const localViewport = useRef<HTMLDivElement>(null);
  const viewport = viewportRef ?? localViewport;
  const thumb = useRef<HTMLSpanElement>(null);
  const grab = useRef(0);
  const [scroll, setScroll] = useState({ before: false, after: false, size: 100, top: 0 });

  const update = (node: HTMLDivElement) => {
    const max = Math.max(0, node.scrollHeight - node.clientHeight);
    const size = max > 1 ? Math.max(15, 100 * node.clientHeight / node.scrollHeight) : 100;
    const top = max > 1 ? (100 - size) * Math.min(1, Math.max(0, node.scrollTop / max)) : 0;
    const before = node.scrollTop > 1;
    const after = node.scrollTop < max - 1;
    setScroll((old) => old.before === before && old.after === after && old.size === size && old.top === top
      ? old : { before, after, size, top });
  };

  useEffect(() => {
    const node = viewport.current;
    if (!node) return;
    // Andrea, 22 Dec: rows that leave while the RS menu is open take the scroll bar with them. A row leaves
    // with an animation, and its room is given back only at the end of it: the size is read again then, and
    // once more a little later for the animations that report no end.
    let settled = [0, 0];
    const refresh = () => {
      update(node);
      settled.forEach((timer) => window.clearTimeout(timer));
      settled = [350, 800].map((wait) => window.setTimeout(() => update(node), wait));
    };
    const ended = () => update(node);
    node.addEventListener("transitionend", ended);
    node.addEventListener("animationend", ended);
    const observer = new ResizeObserver(refresh);
    observer.observe(node);
    // A reader article can grow when an image decodes or its font size changes; a list can lose rows.
    let content: Element[] = [];
    const refreshContent = () => {
      const next = Array.from(node.children).slice(0, 64);
      if (next.length !== content.length || next.some((child, index) => child !== content[index])) {
        content.forEach((child) => observer.unobserve(child));
        next.forEach((child) => observer.observe(child));
        content = next;
      }
      refresh();
    };
    // Pictures mounting in a long page (Stremio's rows) change the tree many times a second: read the
    // layout once per frame, when it is computed anyway, instead of forcing it after every change.
    let frame = 0;
    const changes = new MutationObserver(() => {
      if (!frame) frame = requestAnimationFrame(() => { frame = 0; refreshContent(); });
    });
    changes.observe(node, { childList: true, subtree: true });
    refreshContent();
    return () => {
      observer.disconnect(); changes.disconnect(); cancelAnimationFrame(frame);
      settled.forEach((timer) => window.clearTimeout(timer));
      node.removeEventListener("transitionend", ended);
      node.removeEventListener("animationend", ended);
    };
  }, [viewport]);

  const move = (event: PointerEvent<HTMLDivElement>) => {
    const node = viewport.current;
    const thumbBounds = thumb.current?.getBoundingClientRect();
    if (!node || !thumbBounds) return;
    const track = event.currentTarget.getBoundingClientRect();
    const position = (event.clientY - track.top - grab.current) / Math.max(1, track.height - thumbBounds.height);
    node.scrollTo({ top: Math.max(0, Math.min(1, position)) * (node.scrollHeight - node.clientHeight), behavior: "instant" });
  };

  const Viewport = layoutScroll ? motion.div : "div";
  return <div className={`setup-scroll-frame ${frameClassName}`}>
    <Viewport {...(layoutScroll ? { layoutScroll: true } : {})}
      className={`setup-scroll-viewport ${className} ${scroll.before ? "has-before" : ""} ${scroll.after ? "has-after" : ""}`}
      ref={viewport} role="group" aria-label={label} onScroll={(event) => update(event.currentTarget)}>
      {children}
    </Viewport>
    {scroll.size < 100 && <div className="setup-scroll-track" aria-hidden="true"
      onPointerDown={(event) => {
        if (event.button !== 0) return;
        const bounds = thumb.current?.getBoundingClientRect();
        if (!bounds) return;
        event.preventDefault();
        grab.current = event.target === thumb.current ? event.clientY - bounds.top : bounds.height / 2;
        event.currentTarget.setPointerCapture(event.pointerId);
        move(event);
      }}
      onPointerMove={(event) => { if (event.currentTarget.hasPointerCapture(event.pointerId)) move(event); }}>
      <span ref={thumb} className="setup-scroll-thumb" style={{ height: `${scroll.size}%`, top: `${scroll.top}%` }} />
    </div>}
  </div>;
}
