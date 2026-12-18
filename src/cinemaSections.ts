// Andrea, 14 Dec: Settings → Stremio → «Manage sections» lists the rows Stremio's Home has right now, to hide
// and reorder them. The Stremio tab knows those rows (they come from the add-ons); it publishes them here, and
// the last list is kept so that Settings can show it before the tab has been opened.
import { useSyncExternalStore } from "react";

export type CinemaSection = { id: string; label: string };

const KEY = "aster.cinema.sections";
const listeners = new Set<() => void>();
let sections: CinemaSection[] = (() => {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(KEY) ?? "[]");
    return Array.isArray(saved) ? saved.filter((entry): entry is CinemaSection =>
      !!entry && typeof entry.id === "string" && typeof entry.label === "string").slice(0, 400) : [];
  } catch { return []; }
})();

export function publishCinemaSections(next: CinemaSection[]) {
  if (next.length === sections.length && next.every((entry, index) => entry.id === sections[index].id && entry.label === sections[index].label)) return;
  sections = next;
  try { localStorage.setItem(KEY, JSON.stringify(next)); } catch { /* the list is rebuilt when the tab opens */ }
  listeners.forEach((tell) => tell());
}

export function useCinemaSections() {
  return useSyncExternalStore((tell) => { listeners.add(tell); return () => { listeners.delete(tell); }; }, () => sections);
}

/** The chosen order first, then whatever is new in its own order; hidden ones are left out unless asked for. */
export function arrangeCinemaSections<T>(items: readonly T[], id: (item: T) => string, order: readonly string[] = [], hidden: readonly string[] = [], withHidden = false): T[] {
  const place = new Map(order.map((entry, index) => [entry, index]));
  const out = new Set(withHidden ? [] : hidden);
  return items.map((item, index) => ({ item, index, at: place.get(id(item)) }))
    .filter(({ item }) => !out.has(id(item)))
    .sort((a, b) => (a.at ?? order.length) - (b.at ?? order.length) || a.index - b.index)
    .map(({ item }) => item);
}