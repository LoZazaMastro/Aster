import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useRef } from "react";
import { isTauri } from "./api";
import type { VisualLevels } from "./components/nowPlayingVisualInput";

const quiet: VisualLevels = { energy: 0, bass: 0, mid: 0, treble: 0 };

type Meter = "spotifyConnect" | "spotifyDesktop" | "youtubeMusic";

export function useProviderVisualLevels(provider: Meter | undefined, active: boolean) {
  const current = useRef<VisualLevels>(quiet);
  const sampledAt = useRef(0);
  useEffect(() => {
    current.current = quiet;
    sampledAt.current = 0;
    if (!active || !isTauri || !provider) return;
    let alive = true;
    let pending = false;
    const update = async () => {
      if (pending || document.hidden) return;
      pending = true;
      try {
        const levels = provider === "spotifyConnect"
          ? await invoke<VisualLevels>("spotify_connect_levels")
          : await invoke<VisualLevels>("provider_visual_levels", { provider });
        if (alive) {
          current.current = levels ?? quiet;
          sampledAt.current = performance.now();
        }
      } catch {
        if (alive) current.current = quiet;
      } finally {
        pending = false;
      }
    };
    void update();
    const timer = window.setInterval(update, 32);
    return () => {
      alive = false;
      current.current = quiet;
      window.clearInterval(timer);
    };
  }, [provider, active]);
  return useCallback(() => performance.now() - sampledAt.current < 450 ? current.current : quiet, []);
}
