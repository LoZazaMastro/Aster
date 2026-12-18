import { t } from "../i18n";
import { resetLibraryView, setLibraryView, type LibraryShow, type LibrarySort, type LibraryView, type LibraryViewOptions } from "../views/libraryView";
import type { PanelRow } from "./PanelList";
import { SettingsPopup } from "./SettingsPopup";
import { SettingsShortcutIcon } from "./SettingsShortcutIcon";

const SORTS: Record<LibrarySort, string> = {
  az: "Title A–Z",
  za: "Title Z–A",
  newest: "Release year (newest first)",
  oldest: "Release year (oldest first)",
  played: "Recently played",
  playtime: "Most played",
  added: "Recently added",
  size: "Largest first",
  smallest: "Smallest first",
};
const SHOWS: Record<LibraryShow, string> = {
  installed: "Installed games",
  uninstalled: "Games not installed",
  favorites: "Favorites only",
};

const toggle = (on: boolean) => <span aria-hidden="true" className={`switch${on ? " on" : ""}`}><span /></span>;

/**
 * Andrea, 10 Dec (E79): X in the Library opens a pop-up, with no title: «Sort by» and its dropdown,
 * «Installed first», then «Show» with installed, not installed and favorites only, then Reset.
 * Emulation leaves out what belongs to PC games only (libraryViewOptions). Every change applies at once.
 */
export function LibraryViewPanel({ id, view, options, onClose }: {
  id: string; view: LibraryView; options: LibraryViewOptions; onClose: () => void;
}) {
  const rows: PanelRow[] = [
    {
      id: "library-sort", label: t("Sort by"), leading: <SettingsShortcutIcon id="library-sort-az" />,
      choice: {
        value: view.sort, options: options.sorts.map(sort => ({ id: sort, label: t(SORTS[sort]) })),
        onSelect: choice => {
          const sort = options.sorts.find(option => option === choice);
          if (sort) setLibraryView(id, { sort, ...(options.first ? { first: view.first } : {}) });
        },
      },
    },
    ...(options.first ? [{
      id: "library-first", label: t("Installed first"), leading: <SettingsShortcutIcon id="library-sort-installed" />,
      checked: view.first, value: toggle(view.first), run: () => setLibraryView(id, { first: !view.first }),
    }] : []),
    ...options.shows.map((show, index): PanelRow => ({
      id: "library-show-" + show, label: t(SHOWS[show]), sectionTitle: index === 0 ? t("Show") : undefined,
      leading: <SettingsShortcutIcon id={"library-show-" + show} />,
      checked: view.show[show], value: toggle(view.show[show]), run: () => setLibraryView(id, { show: { [show]: !view.show[show] } }),
    })),
    { id: "library-view-reset", label: t("Reset"), leading: <SettingsShortcutIcon id="library-view-reset" />, run: () => resetLibraryView(id) },
  ];
  return <SettingsPopup label={t("Sort and filter")} rows={rows} onClose={onClose} initialId="library-sort" className="library-view-popup" />;
}
