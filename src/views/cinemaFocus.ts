export type CinemaDirection = "left" | "right" | "up" | "down";

export function nextCinemaFocus(items: HTMLElement[], current: HTMLElement, direction: CinemaDirection) {
  items = items.filter((item) => item.checkVisibility({ visibilityProperty: true }) && !item.closest("[hidden], [inert]") && !item.matches(":disabled"));
  const origin = current.getBoundingClientRect();
  const horizontal = direction === "left" || direction === "right";
  const sign = direction === "left" || direction === "up" ? -1 : 1;
  const rail = current.closest(".cinema-rail");
  if (horizontal && rail) {
    const cards = items.filter((item) => item.parentElement === rail);
    const index = cards.indexOf(current);
    if (index >= 0) return cards[index + sign];
  }

  const visibleRails = new Map<Element, DOMRect>();
  const x = origin.left + origin.width / 2;
  const y = origin.top + origin.height / 2;
  let nearest: HTMLElement | undefined;
  let bestScore = Infinity;
  let nearestRow = Infinity;
  for (const item of items) {
    if (item === current) continue;
    const rect = item.getBoundingClientRect();
    const itemRail = item.closest(".cinema-rail");
    if (itemRail) {
      let bounds = visibleRails.get(itemRail);
      if (!bounds) {
        bounds = itemRail.getBoundingClientRect();
        visibleRails.set(itemRail, bounds);
      }
      if (rect.right <= bounds.left || rect.left >= bounds.right) continue;
    }
    const dx = rect.left + rect.width / 2 - x;
    const dy = rect.top + rect.height / 2 - y;
    const distance = (horizontal ? dx : rect.top - origin.top) * sign;
    const cross = Math.abs(horizontal ? dy : dx);
    if (distance < 5 || (horizontal && Math.abs(dy) > Math.min(origin.height, rect.height) / 2)) continue;
    // Andrea, 21 Dec: a smaller button beside a row (the trash next to «Game theme enabled») starts a
    // little lower but sits on the same line. Up and down only go to another line; it is reached with
    // left and right, by the rule above.
    if (!horizontal && Math.abs(dy) < Math.min(origin.height, rect.height) / 2) continue;
    if (!horizontal) {
      if (distance > nearestRow + 3) continue;
      if (distance < nearestRow - 3 || cross < bestScore) {
        nearestRow = distance;
        bestScore = cross;
        nearest = item;
      }
      continue;
    }
    const score = distance + cross * 2.2;
    if (score < bestScore) {
      bestScore = score;
      nearest = item;
    }
  }
  return nearest;
}
