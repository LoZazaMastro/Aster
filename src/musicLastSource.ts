import { create } from "zustand";
import { useMusic } from "./music";
import { onSpotifyStarted } from "./spotifyNowPlaying";

/**
 * Andrea, 22 Dec: «se ho iniziato ad ascoltare Spotify, quando apro il pannello di controllo è inutile che mi fai
 * vedere che il widget è messo sulla musica in locale». The source that played last (local music or Spotify) is
 * kept here, across restarts and across Aster's windows, and the music widget opens on it.
 */
export type PlayedSource = "local" | "spotify" | "youtubeMusic";
const KEY = "aster.music.lastPlayedSource";

function read(): PlayedSource | null {
  try {
    const kept = localStorage.getItem(KEY);
    return kept === "local" || kept === "spotify" || kept === "youtubeMusic" ? kept : null;
  } catch { return null; }
}

export const useLastMusicSource = create<{ source: PlayedSource | null }>(() => ({ source: read() }));

/** Called when a source really starts playing. */
export function noteMusicSource(source: PlayedSource) {
  if (useLastMusicSource.getState().source === source) return;
  useLastMusicSource.setState({ source });
  try { localStorage.setItem(KEY, source); } catch { /* storage unavailable */ }
}

// Another window of Aster (the Control Center over a game) learns it from the shared storage.
if (typeof window !== "undefined") {
  window.addEventListener("storage", (event) => {
    if (event.key === KEY) useLastMusicSource.setState({ source: read() });
  });
}

onSpotifyStarted(() => noteMusicSource("spotify"));
useMusic.subscribe((now, before) => { if (now.playing && !before.playing) noteMusicSource("local"); });
