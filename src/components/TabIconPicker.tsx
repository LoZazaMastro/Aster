import { backdropDismiss } from "./backdropDismiss";
import { AsterLoader } from "./AsterLoader";
import { panelEntry, usePanelEntry } from "../panelMotion";
import { motion } from "motion/react";
import { useEffect, useId, useMemo, useRef, useState } from "react";
import { t } from "../i18n";
import { Layer, useInput } from "../input";
import { AsterSearchField } from "./AsterSearchField";
import { useHints, type Hint } from "./Hints";
import { HomeMediaIcon } from "./HomeMediaIcon";
import { InlineKeyboard } from "./InlineKeyboard";
import { SHORTCUT_PREFIX, ShortcutGlyph, useShortcutIcons, type ShortcutIcon } from "./ShortcutGlyph";

type Props = { name: string; value: string; defaultIcon: string; onSelect: (value?: string) => void; onClose: () => void };
const priority = Layer.modal + 1;
const rows = 5;
const columnsForViewport = () => window.innerWidth <= 640 ? 4 : window.innerWidth <= 1000 ? 6 : 8;
const normalize = (value: string) => value.toLowerCase().normalize("NFKD").replace(/\p{Diacritic}/gu, "").replace(/[-_.]+/g, " ").trim();
const italianSearch: Record<string, string> = {
  gioco: "game", giochi: "game", musica: "music", libreria: "library", notizie: "news", altoparlante: "speaker",
  stella: "star", cuffie: "headphones", cartella: "folder", casa: "home", chiave: "key", schermo: "screen",
};

export function TabIconPicker({ name, value, defaultIcon, onSelect, onClose }: Props) {
  const title = useId();
  const icons = useShortcutIcons(true);
  const animateEntry = usePanelEntry();
  const [query, setQuery] = useState("");
  const [index, setIndex] = useState<number>();
  const [searchOrigin, setSearchOrigin] = useState(0);
  const [columns, setColumns] = useState(columnsForViewport);
  const [keyboard, setKeyboard] = useState(false);
  const search = useRef<HTMLInputElement>(null);
  const panel = useRef<HTMLElement>(null);
  const [previousFocus] = useState(() => document.activeElement);
  const selectedId = value.startsWith(SHORTCUT_PREFIX) ? value.slice(SHORTCUT_PREFIX.length) : "";
  const catalog = useMemo(() => Object.entries(icons ?? {}).map(([id, icon]) => ({
    id, icon, label: icon[0], search: normalize(id + " " + icon[0]),
  })), [icons]);
  const words = normalize(query).replace(/\s+svg$/, "").split(/\s+/).filter(Boolean);
  const matches = words.length
    ? catalog.filter((entry) => words.every((word) => entry.search.includes(italianSearch[word] ?? word)))
    : [{ id: "", icon: undefined, label: t("Default icon") }, ...catalog];
  const selected = Math.max(0, matches.findIndex(({ id }) => id === selectedId));
  const at = Math.max(-1, Math.min(index ?? selected, matches.length - 1));
  const target = matches[at];
  const size = columns * rows;
  // Visiting the search field must not turn a page. Only a new query resets it.
  const cursor = at < 0 ? Math.max(0, Math.min(searchOrigin, matches.length - 1)) : at;
  const page = Math.floor(cursor / size);
  const pages = Math.max(1, Math.ceil(matches.length / size));
  const first = page * size;
  const move = (next: number) => {
    if (next < -1 || next >= matches.length || next === at) return "edge" as const;
    setIndex(next);
    if (next === -1) search.current?.focus({ preventScroll: true });
    else if (document.activeElement === search.current) search.current?.blur();
  };
  useEffect(() => {
    const resize = () => setColumns(columnsForViewport());
    window.addEventListener("resize", resize);
    panel.current?.focus({ preventScroll: true });
    return () => {
      window.removeEventListener("resize", resize);
      if (previousFocus instanceof HTMLElement && previousFocus.isConnected) {
        requestAnimationFrame(() => previousFocus.focus({ preventScroll: true }));
      }
    };
  }, [previousFocus]);

  const choose = (id: string) => onSelect(id ? SHORTCUT_PREFIX + id : undefined);
  const change = (value: string) => { setQuery(value); setSearchOrigin(0); setIndex(-1); };
  const turnPage = (direction: -1 | 1, fromEdge = false) => {
    const nextPage = page + direction;
    if (nextPage < 0 || nextPage >= pages) return "edge" as const;
    const start = nextPage * size;
    const length = Math.min(size, matches.length - start);
    const row = Math.min(Math.floor((cursor - first) / columns), Math.floor((length - 1) / columns));
    const col = fromEdge ? (direction > 0 ? 0 : columns - 1) : cursor % columns;
    return move(start + Math.min(row * columns + col, length - 1));
  };
  useInput((action) => {
    if (action === "b") return onClose();
    if (action === "a") return at === -1 ? setKeyboard(true) : target ? choose(target.id) : "edge";
    if (action === "x") return setKeyboard(true);
    if (action === "lb") return turnPage(-1);
    if (action === "rb") return turnPage(1);
    if (action === "down") {
      if (at < 0) return move(cursor);
      const last = Math.min(first + size, matches.length) - 1;
      if (at - at % columns + columns > last) return "edge";
      return move(Math.min(last, at + columns));
    }
    if (action === "up") return move(at < first + columns ? -1 : at - columns);
    if (action === "left" || action === "right") {
      if (at < 0) return "edge";
      if (action === "left") return at % columns === 0 ? turnPage(-1, true) : move(at - 1);
      return at % columns === columns - 1 ? turnPage(1, true) : move(at + 1);
    }
    return "silent";
  }, priority, !keyboard);
  const hints: Hint[] = [["a", "Select"], ["x", "Search"], ...(pages > 1 ? [[["lb", "rb"], "Pages"] as Hint] : []), ["b", "Back"]];
  useHints(hints, priority, !keyboard);

  return <>
    <motion.div className="keyflow tab-icon-overlay" {...panelEntry(animateEntry)} {...backdropDismiss(() => { if (!keyboard) onClose(); })}>
      <section ref={panel} className="keyflow-card tab-icon-picker" tabIndex={-1}
        role="dialog" aria-modal="true" aria-labelledby={title}>
        <header className="tab-icon-header" inert={keyboard}><div>
          <h2 id={title}>{t("Change icon")}</h2><p>{name}</p>
        </div></header>
        <AsterSearchField ref={search} value={query} aria-label={t("Search icons")} placeholder={t("Search icons")}
          focused={at === -1} onFocus={() => { if (at >= 0) setSearchOrigin(at); setIndex(-1); }} onChange={(event) => change(event.currentTarget.value)}
          submit={() => move(cursor)} submitLabel={t("Search")} />
        {!icons ? <div className="tab-icon-empty"><AsterLoader variant="block" delay={200} /></div>
          : !matches.length ? <p className="tab-icon-empty" role="status">{t("No matching icons")}</p> : <>
          <div className="tab-icon-grid" style={{ gridTemplateColumns: `repeat(${columns}, minmax(0, 1fr))` }}
            role="group" aria-label={t("Shortcuts icons")} inert={keyboard}>
            {matches.slice(first, first + size).map((item, tileIndex) =>
              <button key={item.id} type="button" aria-label={item.label} title={item.label} aria-pressed={item.id === selectedId}
                className={first + tileIndex === at ? "is-focused" : ""}
                onFocus={() => setIndex(first + tileIndex)}
                onClick={() => choose(item.id)}>
                {item.icon ? <ShortcutGlyph icon={item.icon as ShortcutIcon} /> : <HomeMediaIcon kind={defaultIcon} />}
              </button>)}
          </div>
          <footer className="tab-icon-footer" inert={keyboard}>
            <span className="tab-icon-label">{target?.label ?? ""}</span>
            {pages > 1 && <div className="tab-icon-pagination">
              <button type="button" className="aster-small-button" disabled={page === 0} aria-label={t("Previous")} onClick={() => turnPage(-1)}>‹</button>
              <span aria-live="polite">{page + 1} / {pages}</span>
              <button type="button" className="aster-small-button" disabled={page + 1 >= pages} aria-label={t("Next")} onClick={() => turnPage(1)}>›</button>
            </div>}
          </footer>
        </>}
      </section>
    </motion.div>
    {keyboard && <InlineKeyboard search field={search} value={query} onChange={change}
      onConfirm={() => { setKeyboard(false); setIndex(cursor); requestAnimationFrame(() => panel.current?.focus({ preventScroll: true })); }}
      onCancel={() => setKeyboard(false)} />}
  </>;
}
