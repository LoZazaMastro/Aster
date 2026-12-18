export const TIME_FORMATS = [["system", "System"], ["12", "12-hour"], ["24", "24-hour"]] as const;
const writtenFormats = {
  monthShort: { day: "numeric", month: "short" },
  monthLong: { day: "numeric", month: "long" },
  shortWithYear: { day: "numeric", month: "short", year: "numeric" },
  longWithYear: { day: "numeric", month: "long", year: "numeric" },
  weekdayNumeric: { weekday: "short", day: "2-digit", month: "2-digit", year: "numeric" },
  weekdayShort: { weekday: "short", day: "numeric", month: "short" },
  weekdayLong: { weekday: "long", day: "numeric", month: "long" },
  weekdayShortYear: { weekday: "short", day: "numeric", month: "short", year: "numeric" },
  weekdayLongYear: { weekday: "long", day: "numeric", month: "long", year: "numeric" },
} satisfies Record<string, Intl.DateTimeFormatOptions>;

export const DATE_FORMATS = [["system", "System"], ["dmy", ""], ["mdy", ""], ["iso", ""],
  ...Object.keys(writtenFormats).map((key) => [key as keyof typeof writtenFormats, ""] as const)] as const;

export type TimeFormat = typeof TIME_FORMATS[number][0];
export type DateFormat = typeof DATE_FORMATS[number][0];

declare module "./types" {
  interface AsterSettings {
    timeFormat?: TimeFormat;
    dateFormat?: DateFormat;
    showDate?: boolean;
    showClockWeather?: boolean;
    showSeconds?: boolean;
  }
}

export function timeText(date: Date, format?: TimeFormat, seconds = false) {
  const hourCycle = format === "12" ? "h12" : format === "24" ? "h23" : undefined;
  return date.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: seconds ? "2-digit" : undefined, hourCycle });
}

/** Preserve locale-specific order, separators and abbreviations when displaying a date. */
export function formatCalendarDate(formatter: Intl.DateTimeFormat, date: Date | number) {
  const parts = formatter.formatToParts(date);
  return parts.map(({ type, value }) => type === "weekday" || type === "month"
    ? value.replace(/^\p{L}/u, first => first.toLocaleUpperCase(formatter.resolvedOptions().locale))
    : value).join("");
}

export function dateText(date: Date, format?: DateFormat, locale?: string) {
  const day = String(date.getDate()).padStart(2, "0");
  const month = String(date.getMonth() + 1).padStart(2, "0");
  const year = date.getFullYear();
  if (format === "dmy") return `${day}/${month}/${year}`;
  if (format === "mdy") return `${month}/${day}/${year}`;
  if (format === "iso") return `${year}-${month}-${day}`;
  if (format && Object.hasOwn(writtenFormats, format)) return formatCalendarDate(new Intl.DateTimeFormat(locale, writtenFormats[format as keyof typeof writtenFormats]), date);
  return formatCalendarDate(new Intl.DateTimeFormat(undefined, { dateStyle: "short" }), date);
}
