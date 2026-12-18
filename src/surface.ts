import { createContext, useContext, useLayoutEffect, useRef, type RefObject } from "react";

// React preserves this boundary through portals, including ones in another document.
export const SuspendedSurface = createContext(false);
export const useSurfaceSuspended = () => useContext(SuspendedSurface);

// Page pop-ups travel with the Aster card and inherit its inert state. Standalone
// WebViews (including the separate Control Center) don't have a scene.
export function pagePopupHost() {
  return document.querySelector<HTMLElement>(".app > .aster-scene")
    ?? document.querySelector<HTMLElement>(".app") ?? document.body;
}

// A modal escapes both the stacking context and inert of its ancestors. Release
// the browser's top layer without dispatching Cancel or losing the React state.
export function useSurfaceDialog(dialog: RefObject<HTMLDialogElement | null>, focus?: string) {
  const suspended = useSurfaceSuspended();
  const previous = useRef<HTMLElement | null>(null);
  useLayoutEffect(() => {
    const node = dialog.current;
    if (!node || suspended) return;
    node.showModal();
    const target = previous.current && node.contains(previous.current)
      ? previous.current : node.querySelector<HTMLElement>(focus ?? ".is-focused");
    target?.focus({ preventScroll: true });
    return () => {
      const current = node.ownerDocument.activeElement;
      previous.current = current instanceof HTMLElement && node.contains(current) && current !== node ? current : null;
      node.close();
    };
  }, [dialog, suspended, focus]);
}
