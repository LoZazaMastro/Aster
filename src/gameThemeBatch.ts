import { searchYouTubeAudio, type YouTubeResult } from "./asterApi";
import { soundtrackTitle } from "./gameThemeMatch";

export { knownThemeMiss, rankGameThemes, rememberThemeMiss } from "./gameThemeMatch";

const cache = new Map<string, { until: number; items: Promise<YouTubeResult[]> }>();

export function findGameThemes(name: string) {
  const clean = soundtrackTitle(name).replace(/[\p{Cc}]+/gu, " ").trim();
  const suffix = " official soundtrack main theme";
  const base = Array.from(clean).slice(0, 160 - suffix.length).join("");
  const query = base + suffix;
  const now = Date.now();
  const previous = cache.get(query);
  if (previous && previous.until > now) return previous.items;
  const items = searchYouTubeAudio(query).catch((error) => {
    if (cache.get(query)?.items === items) cache.delete(query);
    throw error;
  });
  cache.set(query, { until: now + 30 * 60 * 1000, items });
  if (cache.size > 256) {
    const oldest = cache.keys().next().value;
    if (oldest !== undefined) cache.delete(oldest);
  }
  return items;
}
