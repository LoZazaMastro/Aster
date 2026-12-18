import type { MouseEvent, PointerEvent } from "react";

const pressed = new WeakMap<EventTarget, number>();
const released = new WeakSet<EventTarget>();

function outside(event: MouseEvent) {
  const surface = event.currentTarget;
  if (event.target !== surface) return false;
  if (!(surface instanceof HTMLDialogElement)) return true;
  const bounds = surface.getBoundingClientRect();
  return event.clientX < bounds.left || event.clientX >= bounds.right
    || event.clientY < bounds.top || event.clientY >= bounds.bottom;
}

/** Bind to the backdrop itself so a drag out of a dialog never dismisses it. */
export function backdropDismiss(dismiss: () => void) {
  return {
    onPointerDownCapture(event: PointerEvent) {
      if (!event.isPrimary || event.button !== 0) return;
      released.delete(event.currentTarget);
      if (outside(event)) pressed.set(event.currentTarget, event.pointerId);
      else pressed.delete(event.currentTarget);
    },
    onPointerUpCapture(event: PointerEvent) {
      if (!event.isPrimary || event.button !== 0) return;
      if (pressed.get(event.currentTarget) === event.pointerId && outside(event)) released.add(event.currentTarget);
      pressed.delete(event.currentTarget);
    },
    onPointerCancel(event: PointerEvent) {
      pressed.delete(event.currentTarget);
      released.delete(event.currentTarget);
    },
    onClick(event: MouseEvent) {
      if (!released.delete(event.currentTarget) || !outside(event)) return;
      event.stopPropagation();
      dismiss();
    },
  };
}
