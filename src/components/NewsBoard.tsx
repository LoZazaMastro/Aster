import { formatCalendarDate } from "../clock";
import { useEffect, useRef, useState, type CSSProperties, type RefObject } from "react";
import { useScrollFocus } from "../hooks";
import { locale, t } from "../i18n";
import { useScreenEntry } from "../motion";
import { useInput } from "../input";
import { useHints, type Hint } from "./Hints";
import { FilterRibbon } from "./FilterRibbon";
import { SectionRibbon } from "./SectionRibbon";
import { AsterLoader } from "./AsterLoader";
import { Img } from "./Img";
import { artEdge } from "../artLoader";
import { SetupScroll } from "./SetupScroll";
import { FailedArticlePicture, useArticlePicture, type Headline } from "./controlCenterNews";
import { nextNewsCard } from "./newsSpatialFocus";
import "./control-center-news.css";

type NewsBoardProps = {
  headlines: Headline[];
  categories: { id: string; label: string }[];
  category: string;
  onCategory: (id: string) => void;
  selected: string | null;
  onSelect: (id: string) => void;
  onOpen: (headline: Headline) => void;
  onRefresh: () => void;
  onBack: () => void;
  status: string;
  priority: number;
  primary?: boolean;
  loading: boolean;
};

const spans = [
  [6, 2], [3, 1], [3, 1], [3, 1], [3, 1], [4, 1], [4, 1],
  [4, 1], [5, 2], [7, 2], [3, 1], [3, 1], [3, 1], [3, 1],
];

function NewsTile({ item, index, active, scroller, date, onFocus, onOpen }: {
  item: Headline;
  index: number;
  active: boolean;
  scroller: RefObject<HTMLDivElement | null>;
  date: Intl.DateTimeFormat;
  onFocus: () => void;
  onOpen: () => void;
}) {
  const [columns, rows] = spans[index % spans.length];
  const tile = useRef<HTMLButtonElement>(null);
  const [visible, setVisible] = useState(index < 5);
  const [broken, setBroken] = useState<readonly string[]>([]);
  const { image, settled } = useArticlePicture(visible ? item : undefined, broken);

  useEffect(() => {
    const node = tile.current;
    if (!node || visible) return;
    const observer = new IntersectionObserver(([entry]) => {
      if (!entry.isIntersecting) return;
      setVisible(true);
      observer.disconnect();
    }, { root: scroller.current, rootMargin: "96px 0px" });
    observer.observe(node);
    return () => observer.disconnect();
  }, [scroller, visible]);

  return <button type="button" ref={tile} data-news-card={item.key}
    className={`cover cc-news-tile ${rows === 2 ? "is-lead" : ""} ${settled && !image ? "is-plain" : ""} ${active ? "is-focused" : ""}`}
    style={{ "--news-columns": columns, "--news-rows": rows } as CSSProperties}
    onFocus={onFocus} onClick={onOpen}>
    <span className="cover-frame cc-news-card-frame">
      {/* Andrea, 17 Dec: some publishers (NPR) serve pictures several thousand pixels wide, and
          decoding them made moving through the board crawl. Each picture comes as a copy scaled to
          what its tile shows (a lead tile: about the screen's height; the others: a cover's size). */}
      {image && <Img key={image} className="cc-news-tile-image" srcs={[image]} cacheLocalCover edge={rows === 2 ? artEdge.large() : artEdge.cover()}
        fallback={<FailedArticlePicture src={image} record={setBroken} />} />}
      <span className="cc-news-story">
        <strong>{item.title}</strong>
        <span>{item.source}{item.date > 0 && <> · <time dateTime={new Date(item.date).toISOString()}>{formatCalendarDate(date, item.date)}</time></>}</span>
      </span>
      {image && <><span className="cover-gloss" aria-hidden="true" /><span className="cover-shine" aria-hidden="true" /></>}
    </span>
  </button>;
}

export function NewsBoard({
  headlines, categories, category, onCategory, selected, onSelect, onOpen, onRefresh, onBack, status, priority, primary = false, loading,
}: NewsBoardProps) {
  const wall = useRef<HTMLDivElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const [direction, setDirection] = useState<string>();
  const activeArticle = headlines.find((entry) => entry.key === selected) ?? headlines[0];
  const activeKey = activeArticle?.key;
  const date = new Intl.DateTimeFormat(locale(), { month: "short", day: "numeric" });
  const shoulder = ["lb", "rb"] as const;

  const chooseCategory = (id: string) => {
    if (id !== category) scroller.current?.scrollTo(0, 0);
    setDirection(undefined);
    onCategory(id);
  };

  useScreenEntry(category, scroller);
  useScrollFocus(scroller, activeKey ?? null, { retarget: true });

  useInput((action) => {
    if (action === "home") return false;
    if (action === "b") return primary ? false : onBack();
    if (action === "x") return onRefresh();
    if (action === shoulder[0] || action === shoulder[1]) {
      if (categories.length < 2) return "edge";
      const current = Math.max(0, categories.findIndex((entry) => entry.id === category));
      const offset = action === shoulder[0] ? -1 : 1;
      return chooseCategory(categories[(current + offset + categories.length) % categories.length].id);
    }
    if (!activeArticle) return "edge";
    if (action === "a") {
      onSelect(activeArticle.key);
      return onOpen(activeArticle);
    }
    if (action === "up" || action === "down" || action === "left" || action === "right") {
      const next = wall.current && nextNewsCard(wall.current, activeArticle.key, action);
      if (next) { setDirection(action[0]); return onSelect(next); }
      return "edge";
    }
    return "silent";
  }, priority);
  const hints: Hint[] = [[[...shoulder], "Categories"], ["x", "Refresh"]];
  if (!primary) hints.push(["b", "Back"]);
  if (activeArticle) hints.unshift(["a", "Open"]);
  useHints(hints, priority);

  return <section className="cc-news-screen aster-screen-enter" aria-label={t("News")} aria-busy={loading}>
    {primary
      // Every category stays in the row and the row scrolls (Andrea, 17 Dec: moving right hid all but two).
      ? <SectionRibbon active preserveSpace={false} items={categories} value={category} label={t("Categories")} onSelect={chooseCategory} showAll />
      : <header className="cc-news-head">
          <FilterRibbon appearance="text" buttons={[...shoulder]} items={categories} value={category} label={t("Categories")} onSelect={chooseCategory} showAll />
        </header>}
    <SetupScroll className="cc-news-scroll" frameClassName="is-panel-list cc-news-scroll-frame" viewportRef={scroller} label={t("News")}>
      {headlines.length > 0 ? <div className="cc-news-wall" data-count={headlines.length} data-dir={direction} ref={wall}>
        {headlines.map((item, index) => <NewsTile key={item.key} item={item} index={index} scroller={scroller} date={date}
          active={item.key === activeKey}
          onFocus={() => { setDirection(undefined); onSelect(item.key); }}
          onOpen={() => { onSelect(item.key); onOpen(item); }} />)}
      </div> : loading
        // Nothing saved from a previous session yet: Aster waits, after 200 ms, instead of a line of text.
        ? <div className={`cc-news-board-status is-waiting${primary ? " is-page" : ""}`}><AsterLoader variant={primary ? "page" : "block"} delay={200} label={status} /></div>
        : <p className="cc-news-board-status" role="status">{status}</p>}
    </SetupScroll>
  </section>;
}
