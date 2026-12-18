import { language, t } from "../i18n";
import {
  NOTICE_THEMES, NOTIFICATION_CATEGORIES, NOTIFICATION_DURATIONS, NOTIFICATION_LABELS,
  NOTIFICATION_POSITIONS, POSITION_LABELS, previewNotification,
  setNotificationGlobal, setNotificationPreference, useNotifications, type NoticeTheme,
} from "../notifications";
import type { PanelRow } from "./PanelList";

function dropdown<T extends string | number | null>(
  id: string, label: string, value: T, options: readonly T[],
  labelFor: (option: T) => string, select: (option: T) => void,
): PanelRow {
  return {
    id, label, choice: {
      value: String(value),
      options: options.map((option) => ({ id: String(option), label: labelFor(option) })),
      onSelect: (selected) => {
        const option = options.find((entry) => String(entry) === selected);
        if (option !== undefined) select(option);
      },
    },
  };
}

const themes = Object.keys(NOTICE_THEMES) as NoticeTheme[];
type NotificationRow = PanelRow & { slider?: { value: number; set: (volume: number) => void } };

export function useNotificationSettingsRows(): NotificationRow[] {
  const preferences = useNotifications((state) => state.preferences);
  const global = useNotifications((state) => state.global);
  const seconds = (ms: number) => new Intl.NumberFormat(language(), { style: "unit", unit: "second", unitDisplay: "short" }).format(ms / 1000);
  return [
    dropdown("theme", t("Notification theme"), global.theme, themes, (theme) => NOTICE_THEMES[theme], (theme) => {
      setNotificationGlobal({ theme });
      previewNotification("achievements");
    }),
    { id: "global-volume", label: t("Global notification volume"), slider: { value: global.volume, set: (volume) => setNotificationGlobal({ volume }) } },
    dropdown("position", t("Banner position"), global.position, NOTIFICATION_POSITIONS, (position) => t(POSITION_LABELS[position]),
      (position) => setNotificationGlobal({ position })),
    ...NOTIFICATION_CATEGORIES.flatMap((category) => [
      { ...dropdown(category + "-delivery", t("Notification delivery"),
        !preferences[category].showBanner ? "history" : preferences[category].keepHistory ? "banner" : "bannerOnly",
        ["banner", "bannerOnly", "history"],
        value => t(value === "banner" ? "Banner and history" : value === "bannerOnly" ? "Banner only" : "History only"),
        value => setNotificationPreference(category, { showBanner: value !== "history", keepHistory: value !== "bannerOnly" })), sectionTitle: t(NOTIFICATION_LABELS[category]) },
      dropdown(category + "-duration", t("Banner duration"), preferences[category].duration, NOTIFICATION_DURATIONS, seconds,
        (duration) => setNotificationPreference(category, { duration })),
      { id: category + "-volume", label: t("Notification sound"), slider: { value: preferences[category].volume ?? global.volume,
        set: (volume: number) => setNotificationPreference(category, { volume }) } },
      { id: category + "-preview", label: t("Test notification"), run: () => previewNotification(category) },
    ]),
  ];
}
