import { useEffect } from "react";
import { create } from "zustand";
import { DEFAULT_ACCENT } from "./aster";
import { useStore, type View } from "./store";
import { accentForImage } from "./util";

type ActiveArtwork = { view: View; request: symbol; color: string };
const useArtwork = create<{ selected: ActiveArtwork | null }>(() => ({ selected: null }));
const samples = new Map<string, Promise<string | null>>();
// Andrea, 10 Dec: in automatic colour only these tabs keep their brand's colour; every other tab takes the
// colour of the game or item in focus.
const mediaServiceAccent: Partial<Record<View, string>> = {
  discord: "#5865f2",
  gamepass: "#107c10",
  xboxstore: "#107c10",
  steam: "#2a475e",
};

function sample(source: string) {
  const previous = samples.get(source);
  if (previous) return previous;
  const pending = accentForImage(source).catch(() => null);
  samples.set(source, pending);
  if (samples.size > 96) {
    const oldest = samples.keys().next().value;
    if (oldest !== undefined) samples.delete(oldest);
  }
  return pending;
}

export function useAutomaticAccent() {
  const view = useStore((state) => state.view);
  const gameColor = useStore((state) => state.accent);
  const mediaColor = useArtwork(({ selected }) => selected?.view === view ? selected.color : null);
  return mediaServiceAccent[view] ?? (mediaColor || gameColor);
}

export function useInterfaceAccent() {
  const preference = useStore((state) => state.settings?.aster?.accent) ?? DEFAULT_ACCENT;
  const palette = useAutomaticAccent();
  return preference || palette;
}

export function useMediaAccent(view: View, color: string, active: boolean) {
  const automatic = useStore((state) => state.settings?.aster?.accent === "");
  useEffect(() => {
    if (!active || !automatic) return;
    const request = Symbol();
    useArtwork.setState({ selected: { request, view, color } });
    return () => {
      if (useArtwork.getState().selected?.request === request) useArtwork.setState({ selected: null });
    };
  }, [active, automatic, color, view]);
}

export function useVisibleArtworkAccent(view: View, source: string | null | undefined, active: boolean) {
  const automatic = useStore((state) => state.settings?.aster?.accent === "");
  useEffect(() => {
    if (!active || !automatic || !source) return;
    let current = true;
    const request = Symbol();
    const timer = window.setTimeout(() => {
      void sample(source).then((color) => { if (current && color) useArtwork.setState({ selected: { request, view, color } }); });
    }, 90);
    return () => {
      current = false;
      window.clearTimeout(timer);
      if (useArtwork.getState().selected?.request === request) useArtwork.setState({ selected: null });
    };
  }, [active, automatic, source, view]);
}

/**
 * Andrea, 10 Dec: in the tabs of content (Apps, Music, Spotify, YouTube Music, Stremio) the automatic accent
 * is the colour of the picture in focus. The shared tiles all mark the focus with «is-focused»: the picture
 * inside the focused tile of the visible tab is sampled; a focused row without a picture keeps the last colour.
 */
export function useFocusedTileAccent(view: View, active: boolean) {
  const automatic = useStore((state) => state.settings?.aster?.accent === "");
  useEffect(() => {
    if (!active || !automatic) return;
    const root = document.querySelector<HTMLElement>(".view.is-active");
    if (!root) return;
    const request = Symbol();
    let source = "";
    let timer = 0;
    let current = true;
    const read = () => {
      window.clearTimeout(timer);
      timer = window.setTimeout(() => {
        const focused = root.querySelector<HTMLElement>(".is-focused");
        const image = focused?.matches("img") ? focused as HTMLImageElement : focused?.querySelector<HTMLImageElement>("img");
        const next = image?.currentSrc || image?.src || "";
        if (!next || next === source) return;
        source = next;
        void sample(next).then((color) => {
          if (current && color && source === next) useArtwork.setState({ selected: { request, view, color } });
        });
      }, 90);
    };
    read();
    const observer = new MutationObserver(read);
    observer.observe(root, { subtree: true, attributes: true, attributeFilter: ["class", "src"] });
    return () => {
      current = false;
      window.clearTimeout(timer);
      observer.disconnect();
      if (useArtwork.getState().selected?.request === request) useArtwork.setState({ selected: null });
    };
  }, [active, automatic, view]);
}