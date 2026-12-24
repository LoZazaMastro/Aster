import { t } from "../i18n";
import { dispatch } from "../input";
import { HintGlyphButton } from "./Hints";

const kinds = [
  ["playlists", "Playlists"], ["tracks", "Tracks"], ["albums", "Albums"], ["artists", "Artists"],
] as const;

export type MusicLibraryKind = typeof kinds[number][0];

/** `hidden` leaves out filters a source doesn't have: local music shows no Playlists (Andrea, 19 Dec). */
const shown = (hidden: readonly MusicLibraryKind[]) => kinds.filter(([id]) => !hidden.includes(id));

export function stepMusicLibraryFilter(current: MusicLibraryKind, direction: -1 | 1, hidden: readonly MusicLibraryKind[] = []): MusicLibraryKind {
  const list = shown(hidden);
  const index = list.findIndex(([id]) => id === current);
  if (index < 0) return list[0][0];
  return list[(index + direction + list.length) % list.length][0];
}

export function MusicLibraryFilters({ value, onSelect, hidden = [] }: { value: MusicLibraryKind; onSelect: (id: MusicLibraryKind) => void; hidden?: readonly MusicLibraryKind[] }) {
  return <div className="filter-rail spotify-library-filters" role="group" aria-label={t("Library filters")}>
    <HintGlyphButton button="lt" label={t("Library filters") + " ←"} onActivate={() => dispatch("lt")} />
    {shown(hidden).map(([id, label]) => <button key={id} type="button" className={`filter${id === value ? " is-active" : ""}`}
      aria-pressed={id === value} onClick={() => onSelect(id)}>{t(label)}</button>)}
    <HintGlyphButton button="rt" label={t("Library filters") + " →"} onActivate={() => dispatch("rt")} />
  </div>;
}
