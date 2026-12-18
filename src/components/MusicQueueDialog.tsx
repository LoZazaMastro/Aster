import { backdropDismiss } from "./backdropDismiss";
import { motion, useReducedMotion } from "motion/react";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useScrollFocus } from "../hooks";
import { t } from "../i18n";
import { Layer, useInput } from "../input";
import { requestLocalTrackCover } from "../nowPlaying";
import { AsterIcon } from "./AsterIcon";
import { useHints, type Hint } from "./Hints";
import { Img } from "./Img";
import { PanelRowButton } from "./PanelList";
import { SetupScroll } from "./SetupScroll";
import { AsterLoader } from "./AsterLoader";

export type QueueEntry = {
  id: string; title: string; subtitle?: string | null; cover?: string | null;
  path?: string; canPlay?: boolean;
};

function QueueArtwork({ cover, path }: { cover?: string | null; path?: string }) {
  const tile = useRef<HTMLSpanElement>(null);
  const [visible, setVisible] = useState(false);
  const [resolved, setResolved] = useState<{ path: string; cover: string | null }>();
  useEffect(() => {
    const node = tile.current;
    if (!node || cover || !path || visible) return;
    const observer = new IntersectionObserver(([entry]) => {
      if (entry.isIntersecting) setVisible(true);
    }, { rootMargin: "96px" });
    observer.observe(node);
    return () => observer.disconnect();
  }, [cover, path, visible]);
  useEffect(() => {
    if (cover || !path || !visible) return;
    let active = true;
    void requestLocalTrackCover(path).then((cover) => { if (active) setResolved({ path, cover }); });
    return () => { active = false; };
  }, [cover, path, visible]);
  const image = cover || (resolved?.path === path ? resolved?.cover : null);
  return <span ref={tile} className="cc-music-art" aria-hidden="true">
    <AsterIcon name="music" />{image && <Img srcs={[image]} lazy />}
  </span>;
}

export function MusicQueueDialog({ items, source, close, select, priority, loading = false, failure = false, page = document }: {
  items: QueueEntry[];
  source: string;
  close: () => void;
  select: (id: string) => void;
  priority: number;
  loading?: boolean;
  failure?: boolean;
  page?: Document;
}) {
  const dialogPriority = Math.max(priority, Layer.modal + 1);
  const [selection, setSelection] = useState<string>();
  const [limit, setLimit] = useState(80);
  const i = Math.max(0, items.findIndex((entry) => entry.id === selection));
  const current = items[i];
  const shown = Math.max(limit, i + 1);
  const more = useRef<HTMLDivElement>(null);
  const viewport = useRef<HTMLDivElement>(null);
  const card = useRef<HTMLDivElement>(null);
  useScrollFocus(viewport, `${i}:${current?.id}`);
  useLayoutEffect(() => {
    if (card.current?.contains(page.activeElement) && page.activeElement !== card.current) return;
    const preferred = viewport.current?.querySelector<HTMLElement>('[data-music-queue-entry][tabindex="0"]');
    (preferred ?? card.current)?.focus({ preventScroll: true });
  }, [current?.id]);
  useEffect(() => {
    const tail = more.current;
    const root = viewport.current;
    if (!tail || !root) return;
    const observer = new IntersectionObserver(([entry]) => {
      if (entry.isIntersecting) setLimit((old) => Math.max(old, shown + 80));
    }, { root, rootMargin: "100px" });
    observer.observe(tail);
    return () => observer.disconnect();
  }, [shown, items.length]);
  const focusRow = (index: number) => {
    const id = items[index]?.id;
    if (!id) return;
    setSelection(id);
    page.defaultView?.requestAnimationFrame(() => {
      viewport.current?.querySelector<HTMLElement>('[data-music-queue-entry="' + CSS.escape(id) + '"]')?.focus({ preventScroll: true });
    });
  };
  const play = (entry: QueueEntry) => {
    if (entry.canPlay === false) return;
    setSelection(undefined);
    select(entry.id);
  };

  useInput((action) => {
    if (action === "b") return close();
    if (action === "a" && current) return play(current);
    if (action === "up" || action === "down") {
      const next = i + (action === "up" ? -1 : 1);
      if (!items[next]) return "edge";
      focusRow(next);
      return;
    }
    return "silent";
  }, dialogPriority);
  const hints: Hint[] = [
    ...(current && current.canPlay !== false ? [["a", "Play music"] as Hint] : []),
    ["b", "Back"],
  ];
  useHints(hints, dialogPriority);

  const reduced = useReducedMotion();
  const title = t("Playback queue");
  const host = page.querySelector(".cc-fullscreen") ?? page.querySelector(".app") ?? page.body;
  return createPortal(<motion.div className="cc-music-queue-shade" initial={reduced ? false : { opacity: 0 }} animate={{ opacity: 1 }} transition={{ duration: reduced ? 0 : .17 }}
    {...backdropDismiss(close)}>
    <div className="cc-music-queue-card aster-screen-enter" role="dialog" aria-label={title} aria-modal="true" tabIndex={-1} ref={card}>
      <header><h2>{title}</h2><p>{source}</p></header>
      {items.length > 0 ? <SetupScroll layoutScroll className="cc-music-queue-list" frameClassName="is-panel-list" viewportRef={viewport} label={title}>
        {items.slice(0, shown).map((item, position) => <div key={item.id} className="cc-music-queue-entry">
          <PanelRowButton data-music-queue-entry={item.id} tabIndex={position === i ? 0 : -1}
            row={{ label: item.title, detail: item.subtitle, disabled: item.canPlay === false }} focused={position === i}
            leading={<QueueArtwork cover={item.cover} path={item.path} />}
            onFocus={() => setSelection(item.id)} onClick={() => play(item)} />
        </div>)}
        {items.length > shown && <div ref={more} aria-hidden="true" />}
      </SetupScroll> : <p className="cc-music-queue-status" role={failure ? "alert" : "status"} aria-label={loading ? t("Loading…") : undefined}>{loading ? <AsterLoader decorative delay={200} /> : t(failure ? "Playback queue unavailable" : "The queue is empty")}</p>}
    </div>
  </motion.div>, host);
}
