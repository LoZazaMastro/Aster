import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { isTauri } from "../api";
import { invoke } from "../asterApi";
import { language, locale } from "../i18n";
import { playtimeLabels } from "../locales/playtime";
import { AccountCard } from "./AccountCard";
import "./playtime.css";

type Estimate = { hours: number; reports: number };
type Result = { estimates: (Estimate | null)[] };
type Row = { category: number; label: string; duration: string };

export const howLongToBeatIcon = <path stroke="none" fill="currentColor"
  d="M5.55 0H11v14.2h2V0h5.45v24H13v-5h-2v5H5.55Z" />;

function labels() {
  const id = language();
  return playtimeLabels[id] ?? playtimeLabels[id.split("-")[0]] ?? playtimeLabels.en;
}

export function playtimeRows(data: Result): Row[] {
  const names = labels();
  const hours = new Intl.NumberFormat(locale(), { style: "unit", unit: "hour", unitDisplay: "long", maximumFractionDigits: 1 });
  const minutes = new Intl.NumberFormat(locale(), { style: "unit", unit: "minute", unitDisplay: "long" });
  return data.estimates.flatMap((item, category) => item ? [{
    category, label: names[category],
    duration: item.hours < 1 ? minutes.format(Math.max(1, Math.round(item.hours * 60))) : hours.format(item.hours),
  }] : []);
}

export function usePlaytime(title?: string, releaseDate?: string | null) {
  const year = Number(releaseDate?.match(/\b(?:19|20)\d{2}\b/)?.[0]) || null;
  const [result, setResult] = useState<{ title: string; year: number | null; data: Result }>();
  useEffect(() => {
    if (!isTauri || !title) return;
    let active = true;
    void invoke<Result | null>("game_playtime", { title, year }).then(data => {
      if (active && data) setResult({ title, year, data });
    }).catch(() => {});
    return () => { active = false; };
  }, [title, year]);
  const lang = language();
  return useMemo(() => result && result.title === title && (result.year === year || result.year === null)
    ? playtimeRows(result.data) : [], [result, title, year, lang]);
}

export function PlaytimeLabel({ rows, active, paused }: { rows: Row[]; active: boolean; paused: boolean }) {
  const count = rows.filter(row => row.category < 3).length || 1;
  const [index, setIndex] = useState(0);
  const [width, setWidth] = useState<number>();
  const measurement = useRef<HTMLSpanElement>(null);
  const row = rows[index % count];
  useEffect(() => {
    if (!active) setIndex(0);
    if (!active || paused || count < 2) return;
    const timer = window.setInterval(() => setIndex(i => (i + 1) % count), 4000);
    return () => window.clearInterval(timer);
  }, [active, paused, count]);
  useLayoutEffect(() => {
    const node = measurement.current;
    if (!node) return;
    const measure = () => setWidth(node.offsetWidth);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(node);
    return () => observer.disconnect();
  }, [row]);
  return <span className="btn-label playtime-label" data-expanded={active || undefined} data-cycle={active && !paused && count > 1 || undefined} aria-hidden="true">
    <span><span className="playtime-width" style={{ width }}>
      <span className="playtime-value" key={row.category} ref={measurement}>
        <span>{row.label}</span><strong>{row.duration}</strong>
      </span>
    </span></span>
  </span>;
}

export function PlaytimeDialog({ rows, game, close }: { rows: Row[]; game: string; close: () => void }) {
  return createPortal(<AccountCard compact immediate title="HowLongToBeat" intro={game} introScroll
    actions={[]} className="playtime-card" onClose={close}>
    <dl className="playtime-list">
      {rows.map(row => <div key={row.category}>
        <dt>{row.label}</dt>
        <dd><strong>{row.duration}</strong></dd>
      </div>)}
    </dl>
  </AccountCard>, document.querySelector(".app") ?? document.body);
}
