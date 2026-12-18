import { PanelRowAction } from "./PanelList";
import { t } from "../i18n";
import { cinemaText as c } from "../locales/cinema";
import { AsterIcon } from "./AsterIcon";
import type { PanelRow } from "./PanelList";
import { SettingsPopup } from "./SettingsPopup";
import type { PreferenceOption } from "./PreferenceDropdown";

type Field = { id: string; label: string; value: string; options: readonly PreferenceOption[]; onSelect: (value: string) => void };
type Folder = { path?: string; onPick: () => void };
const fieldIcons: Record<string, string> = {
  type: "video",
  catalog: "collection",
  genre: "search",
  sort: "collection",
};

export function CinemaTabOptions({ title, fields, folder, onClose }: { title: string; fields: Field[]; folder?: Folder; onClose: () => void }) {
  const rows: PanelRow[] = fields.map(field => ({
    id: field.id, label: field.label, leading: <AsterIcon name={fieldIcons[field.id]} />,
    choice: { value: field.value, options: field.options, onSelect: field.onSelect },
  }));
  if (folder) rows.unshift({
    id: "folder", label: c("Download folder"), detail: folder.path, leading: <AsterIcon name="collection" />,
    value: <PanelRowAction label={folder.path ? c("Change download folder action") : t("Choose folder")} />, run: folder.onPick,
  });

  return <SettingsPopup label={title} heading={title} rows={rows} onClose={onClose} className="cinema-filter-options" closeWithMenu />;
}
