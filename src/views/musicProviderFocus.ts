import { navigationScrollBehavior } from "../input";
import { nextCinemaFocus, type CinemaDirection } from "./cinemaFocus";

export function moveMusicFocus(items: HTMLElement[], current: HTMLElement | undefined, direction: CinemaDirection,
  field: HTMLElement | null, viewport: HTMLElement | null, select: (item: HTMLElement) => void, scrollPastLast = true) {
  const nearest = current && nextCinemaFocus(items, current, direction);
  const enteringShelf = direction === "down" && current?.hasAttribute("data-music-control")
    && nearest?.classList.contains("music-provider-item");
  const next = enteringShelf ? items.find(item => item.classList.contains("music-provider-item")) ?? nearest : nearest;
  if (next) {
    if (current === field) field?.blur();
    if (next !== field) next.focus({ preventScroll: true });
    select(next);
    return;
  }
  if (viewport && (direction === "up" || (direction === "down" && scrollPastLast))) {
    const top = direction === "up" ? 0 : viewport.scrollHeight - viewport.clientHeight;
    if (Math.abs(viewport.scrollTop - top) > 1) {
      viewport.scrollTo({ top, behavior: navigationScrollBehavior(matchMedia("(prefers-reduced-motion: reduce)").matches) });
      return;
    }
  }
  return "edge" as const;
}
