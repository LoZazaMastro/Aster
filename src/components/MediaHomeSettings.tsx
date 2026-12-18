import { useState } from "react";
import { patchAster } from "../aster";
import { HOME_MEDIA, MEDIA_ICONS, musicFolders } from "../homeMedia";
import { t } from "../i18n";
import { useStore } from "../store";
import type { HomeMedia } from "../types";
import { HomeMediaIcon } from "./HomeMediaIcon";
import { PanelList } from "./PanelList";

type Selection = { source: HomeMedia } | { folder: string };

function iconValue(icon: string, text?: string) {
  return <span className="aster-media-icon-value"><HomeMediaIcon kind={icon} />{text}</span>;
}

export function MediaHomeSettings({ onClose }: { onClose: () => void }) {
  const prefs = useStore((s) => s.settings?.aster);
  const [selection, setSelection] = useState<Selection | null>(null);
  const folders = musicFolders(prefs);
  const source = selection && "source" in selection ? HOME_MEDIA.find((entry) => entry.id === selection.source) : null;
  const folder = selection && "folder" in selection ? folders.find((entry) => entry.id === selection.folder) : null;
  const defaultIcon = source?.icon ?? "music";
  const currentIcon = folder?.icon ?? (source && prefs?.homeMedia?.[source.id]?.icon) ?? defaultIcon;
  const change = (icon?: string) => {
    const current = useStore.getState().settings?.aster;
    if (folder) {
      void patchAster({ musicFolders: musicFolders(current).map((entry) => entry.id === folder.id ? { ...entry, icon } : entry) });
    } else if (source) {
      const saved = current?.homeMedia?.[source.id];
      void patchAster({ homeMedia: { ...current?.homeMedia, [source.id]: { shown: saved?.shown ?? false, icon } } });
    }
    setSelection(null);
  };
  if (source || folder) return <PanelList key="icons" title={t("Card icon")} onClose={() => setSelection(null)} rows={[
    { id: "default", label: t("Default icon"), value: iconValue(defaultIcon), run: () => change() },
    ...MEDIA_ICONS.map(([id, label]) => ({
      id, label: t(label), value: iconValue(id, currentIcon === id ? t("Selected") : undefined),
      run: () => change(id),
    })),
  ]} />;
  return <PanelList key="media" title={t("Media icons")} onClose={onClose} rows={[
    ...HOME_MEDIA.map((entry) => ({
      id: entry.id, label: t(entry.label), value: iconValue(prefs?.homeMedia?.[entry.id]?.icon || entry.icon),
      run: () => setSelection({ source: entry.id }),
    })),
    ...folders.map((entry) => ({
      id: `folder:${entry.id}`, label: entry.name, detail: entry.path,
      value: iconValue(entry.icon || "music"), run: () => setSelection({ folder: entry.id }),
    })),
  ]} />;
}
