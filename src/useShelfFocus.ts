import { useCallback } from "react";

// The controller owns selection and scrolling. Only mirror that selection to
// accessibility clients once the active screen has committed.
export function useShelfFocus(active: boolean) {
  return useCallback((tile: HTMLDivElement | null) => {
    if (!active || !tile) return;
    const frame = requestAnimationFrame(() => {
      if (!tile.isConnected || !tile.matches(".is-focused") || !tile.closest(".view.is-active")) return;
      if (tile.closest('[inert], [aria-hidden="true"]') || document.querySelector('dialog[open], [aria-modal="true"]:not([hidden]), .aster-modal')) return;
      const current = document.activeElement;
      if (current === tile || current?.matches('input, textarea, select, [contenteditable="true"]')) return;
      tile.focus({ preventScroll: true });
    });
    return () => cancelAnimationFrame(frame);
  }, [active]);
}
