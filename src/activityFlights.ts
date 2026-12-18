export interface ActivityOrigin {
  x: number;
  y: number;
  modal: boolean;
  at: number;
}

const pending = new Map<string, ActivityOrigin>();
const listeners = new Set<() => void>();
let version = 0;

export const activityOriginVersion = () => version;
export function subscribeActivityOrigins(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

// Some Aster screens keep pad focus in state rather than placing DOM focus on the row.
function focusedControl(): Element | null {
  const layer = document.querySelector("dialog:modal") ?? document.querySelector(".app");
  const active = document.activeElement?.closest("button,[role=button]");
  if (active && layer?.contains(active)) return active;
  return layer?.querySelector("button.is-focused, [role=button].is-focused") ?? null;
}

export function activityOrigin(origin = focusedControl()): ActivityOrigin | undefined {
  const box = origin?.getBoundingClientRect();
  if (!box?.width || !box.height) return undefined;
  return { x: box.x + box.width / 2, y: box.y + box.height / 2, modal: !!origin?.closest("[role=dialog],dialog"), at: performance.now() };
}

export function rememberActivityOrigin(id: string, origin?: Element | DOMRectReadOnly | ActivityOrigin | null) {
  const source = origin === undefined ? activityOrigin() : origin instanceof Element ? activityOrigin(origin)
    : origin && "at" in origin ? origin
    : origin && origin.width && origin.height ? { x: origin.x + origin.width / 2, y: origin.y + origin.height / 2, modal: false, at: performance.now() } : undefined;
  if (!source) return;
  const at = performance.now();
  for (const [key, previous] of pending) if (at - previous.at > 2500) pending.delete(key);
  const entry = { ...source, at };
  pending.set(id, entry);
  version++;
  for (const listener of listeners) listener();
  window.setTimeout(() => { if (pending.get(id) === entry) pending.delete(id); }, 2500);
}

export function takeActivityOrigin(id: string): ActivityOrigin | undefined {
  const origin = pending.get(id);
  pending.delete(id);
  return origin && performance.now() - origin.at <= 2500 ? origin : undefined;
}
