type Direction = "left" | "right" | "up" | "down";
type Rect = Pick<DOMRectReadOnly, "left" | "right" | "top" | "bottom">;

function axisBounds(rect: Rect, horizontal: boolean) {
  return horizontal
    ? { start: rect.left, end: rect.right, crossStart: rect.top, crossEnd: rect.bottom }
    : { start: rect.top, end: rect.bottom, crossStart: rect.left, crossEnd: rect.right };
}

export function nextNewsCard(root: ParentNode, selectedId: string, direction: Direction): string | null {
  const cards = Array.from(root.querySelectorAll<HTMLElement>("[data-news-card]"))
    .filter((card) => card.getClientRects().length > 0 && !card.matches(':disabled, [aria-disabled="true"]'));
  const selected = cards.find((card) => card.dataset.newsCard === selectedId);
  if (!selected) return null;

  const horizontal = direction === "left" || direction === "right";
  const forward = direction === "right" || direction === "down";
  const source = axisBounds(selected.getBoundingClientRect(), horizontal);
  let best: { id: string; diagonal: boolean; gap: number; offset: number; overlap: number } | null = null;

  for (const card of cards) {
    const id = card.dataset.newsCard;
    if (!id || card === selected) continue;
    const target = axisBounds(card.getBoundingClientRect(), horizontal);
    const signedDistance = (target.start + target.end - source.start - source.end) * (forward ? 1 : -1);
    if (signedDistance <= 2) continue;
    const edge = forward ? target.start - source.end : source.start - target.end;
    const overlap = Math.min(source.crossEnd, target.crossEnd) - Math.max(source.crossStart, target.crossStart);
    const diagonal = overlap <= 1;
    const gap = diagonal ? Math.max(0, edge) + signedDistance / 2 : Math.max(0, edge);

    const offset = Math.abs((target.crossStart + target.crossEnd - source.crossStart - source.crossEnd) / 2);
    const sameRow = best && Math.abs(gap - best.gap) <= 1;
    if (!best || (best.diagonal && !diagonal) || (
      best.diagonal === diagonal && (gap < best.gap - 1 ||
        (sameRow && (offset < best.offset - 1 || (Math.abs(offset - best.offset) <= 1 && overlap > best.overlap + 1))))
    )) best = { id, diagonal, gap, offset, overlap };
  }
  return best?.id ?? null;
}
