import { create } from "zustand";
import { useCallback, useEffect, useRef, useState } from "react";
import { api, isTauri, type FullScreenMode } from "./api";

export const useRuntimeMode = create<{ mode: FullScreenMode | null }>(() => ({ mode: null }));

export const canQuitAster = (mode: FullScreenMode | null) => mode?.active === false;

let revision = 0;
let request = 0;

export function publishRuntimeMode(active: boolean) {
  revision++;
  const canSwitch = useRuntimeMode.getState().mode?.canSwitch ?? true;
  useRuntimeMode.setState({ mode: { active, canSwitch } });
}

export async function refreshRuntimeMode(): Promise<FullScreenMode> {
  const observed = revision;
  const pending = ++request;
  const mode = await api.fullScreenMode();
  if (observed !== revision) return useRuntimeMode.getState().mode ?? mode;
  if (pending === request) useRuntimeMode.setState({ mode });
  return mode;
}

type WindowsStartupMode = { enabled?: boolean; reading: boolean; failed: boolean };

export function useWindowsStartupMode(active: boolean, browserDefault: boolean) {
  const [status, setStatus] = useState<WindowsStartupMode>({ reading: true, failed: false });
  const latest = useRef(0);
  const refresh = useCallback(async () => {
    if (!isTauri) return;
    const request = ++latest.current;
    setStatus((previous) => ({ ...previous, reading: true }));
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      const enabled = await invoke<boolean>("shell_mode_status");
      if (typeof enabled !== "boolean") throw new Error("Missing startup mode");
      if (latest.current === request) setStatus({ enabled, reading: false, failed: false });
    } catch {
      if (latest.current === request) setStatus((previous) => ({ ...previous, reading: false, failed: true }));
    }
  }, []);
  useEffect(() => {
    if (!active || !isTauri) return;
    void refresh();
    return () => { latest.current++; };
  }, [active, refresh]);
  return { ...(isTauri ? status : { enabled: browserDefault, reading: false, failed: false }), refresh };
}
