import { useEffect } from "react";
import { create } from "zustand";
import { listen } from "@tauri-apps/api/event";
import { isTauri } from "./api";
import { mediaSession } from "./asterApi";
import { useMusic } from "./music";
import { createUserMusicTracker, userMusicPlaying, type MusicStartSource, type UserMusicState } from "./userMusicCore";

// One cached view of the user's music for every game sound. Local playback is read from the
// player store as it changes; Spotify and YouTube Music come from the native "started" event at
// once and from one shared reading every two seconds while something that could make sound is
// waiting on it. Nothing reads the native side per hover.

/** The app of the last media session read, for the log (its id only, never what it plays). */
let lastSessionApp = "";
export const externalMediaApp = () => lastSessionApp;

const tracker = createUserMusicTracker({
  // One call: YouTube Music, then the Spotify Connect receiver, then the system session
  // (Spotify desktop), stopping at the first that plays.
  read: () => isTauri ? mediaSession().then((session) => {
    lastSessionApp = session?.playing ? session.app ?? "" : "";
    return session;
  }) : Promise.resolve(null),
  documentTitle: () => document.title,
  hidden: () => document.hidden,
  schedule: (run, ms) => window.setTimeout(run, ms),
  cancel: (handle) => window.clearTimeout(handle as number),
});

const useUserMusic = create<UserMusicState>(() => tracker.get());
tracker.subscribe((next) => useUserMusic.setState(next, true));

tracker.setLocal(useMusic.getState().playing);
const stopLocal = useMusic.subscribe((state) => tracker.setLocal(state.playing));

const refresh = () => { if (!document.hidden) tracker.refresh(); };
document.addEventListener("visibilitychange", refresh);

const unlisten = isTauri
  ? listen<"spotify" | "youtubeMusic">("aster:external-music-playing", ({ payload }) => {
      if (payload === "spotify" || payload === "youtubeMusic") tracker.externalStarted(payload);
    }).catch(() => undefined)
  : undefined;

if (import.meta.hot) import.meta.hot.dispose(() => {
  stopLocal();
  document.removeEventListener("visibilitychange", refresh);
  void unlisten?.then((remove) => remove?.());
});

/** Whether local, Spotify or YouTube Music playback is audible, as last known. Synchronous. */
export const isUserMusicPlaying = () => tracker.playing();

/** Local playback alone; always current. */
export const isLocalMusicPlaying = () => tracker.get().local;

/** Runs when the user starts music while Aster is open. Returns the unsubscribe function. */
export const onUserMusicStarted = (listener: (source: MusicStartSource) => void) => tracker.onStarted(listener);

/** Keeps the shared reading warm while `enabled`. */
export function useUserMusicWatch(enabled: boolean) {
  useEffect(() => enabled ? tracker.watch() : undefined, [enabled]);
}

/**
 * True while game audio must stay quiet for the user's music: it plays, or (while `watch` is
 * on and Spotify or YouTube Music have not been read yet) it might.
 */
export function useUserMusicBlocks(watch: boolean) {
  useUserMusicWatch(watch);
  return useUserMusic((state) => userMusicPlaying(state) || (watch && !state.known));
}

/** The user's music (local, Spotify or YouTube Music) is audible right now; keeps the reading warm. */
export function useUserMusicAudible() {
  useUserMusicWatch(true);
  return useUserMusic((state) => userMusicPlaying(state));
}

/** Any external media session (the user's music or another app) is audible, or not yet read. */
export function useExternalMediaBlocks(watch: boolean) {
  useUserMusicWatch(watch);
  return useUserMusic((state) => watch && (!state.known || state.spotify || state.youtubeMusic || state.other));
}

/** Why [`useExternalMediaBlocks`] holds, for the log. */
export function externalMediaReason() {
  const state = tracker.get();
  return !state.known ? "unread" : state.spotify ? "spotify" : state.youtubeMusic ? "youtube-music"
    : state.other ? `app:${lastSessionApp || "unknown"}` : "none";
}
