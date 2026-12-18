import { applyNativePadState, setNativeNavigation, type NativeNavigationSample } from "./input";
import type { NativePadState } from "./padProfiles";

export function syncNativePadIdentity(target: string, observe?: (state: NativePadState) => void) {
  let cancelled = false;
  let removePadListener: (() => void) | undefined;
  const update = (state: NativePadState, activity = false) => {
    if (cancelled) return;
    applyNativePadState(state, activity);
    observe?.(state);
  };
  void (async () => {
    const { listen } = await import("@tauri-apps/api/event");
    const stop = await listen<NativePadState>("aster-pad-state", ({ payload }) => update(payload, true), { target });
    if (cancelled) { stop(); return; }
    removePadListener = stop;
    if (target === "main") {
      const stopNav = await listen<NativeNavigationSample[]>("aster-navigation-pads", ({ payload }) => {
        if (!cancelled) setNativeNavigation(payload);
      }, { target }).catch(() => undefined);
      if (cancelled) { stopNav?.(); return; }
      removePadListener = () => { stop(); stopNav?.(); setNativeNavigation([]); };
    }
    const { invoke } = await import("@tauri-apps/api/core");
    const initial = await invoke<NativePadState>("guide_pad_state");
    update(initial);
  })().catch(() => {});
  return () => { cancelled = true; removePadListener?.(); };
}
