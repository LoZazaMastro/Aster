import { t } from "../i18n";

const kinds = [
  ["playlists", "Playlists"], ["tracks", "Tracks"], ["albums", "Albums"], ["artists", "Artists"],
] as const;

export type MusicLibraryKind = typeof kinds[number][0];

export function stepMusicLibraryFilter(current: MusicLibraryKind, direction: -1 | 1): MusicLibraryKind {
  const index = kinds.findIndex(([id]) => id === current);
  return kinds[(index + direction + kinds.length) % kinds.length][0];
}

export function MusicLibraryFilters({ value, onSelect }: { value: MusicLibraryKind; onSelect: (id: MusicLibraryKind) => void }) {
  return <div className="filter-rail spotify-library-filters" role="group" aria-label={t("Library filters")}>
    {kinds.map(([id, label]) => <button key={id} type="button" className={`filter${id === value ? " is-active" : ""}`}
      aria-pressed={id === value} onClick={() => onSelect(id)}>{t(label)}</button>)}
  </div>;
}
