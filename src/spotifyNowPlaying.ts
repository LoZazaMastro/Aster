import type { MediaSession } from "./asterApi";

/* The track the player just asked Spotify to play. Spotify Connect reports the change a
   second or two later; until it does, every player in Aster shows the chosen track at once
   (title, artist, cover), and then takes Spotify's own state as soon as it names that track. */

type Announced = { session: MediaSession; at: number };
let announced: Announced | undefined;
/** The cover of the confirmed track, while Spotify's own report has none yet. */
let confirmed: { title: string; artist: string; cover: string } | undefined;
const listeners = new Set<(session: MediaSession) => void>();
/** Longest wait for Spotify to report the new track before trusting it again. */
const PATIENCE = 8000;

const same = (a: { title: string; artist: string }, b: { title: string; artist: string }) =>
  a.title.trim().toLowerCase() === b.title.trim().toLowerCase()
  && (!a.artist || !b.artist || a.artist.split(",")[0].trim().toLowerCase() === b.artist.split(",")[0].trim().toLowerCase());

/** Called with the chosen track right when the play command leaves. */
export function announceSpotifyTrack(track: { title: string; artist: string; album?: string | null; cover?: string | null; duration?: number }) {
  const session: MediaSession = {
    app: "Spotify Connect", title: track.title, artist: track.artist, album: track.album ?? undefined,
    cover: track.cover ?? null, playing: true, elapsed: 0, duration: track.duration,
  };
  announced = { session, at: Date.now() };
  lastSession = session;
  confirmed = undefined;
  listeners.forEach((listener) => listener(session));
}

/** Forgets a choice whose play command failed. */
export function withdrawSpotifyTrack() {
  announced = undefined;
}

/* Play and pause the same way: the button shows the new state on the press, and a report
   that still carries the old state does not bounce it back. Spotify's state takes over when
   it agrees, or after a while if the command did not take; a failed command restores it. */
let shownPlaying: boolean | undefined;
let lastSession: MediaSession | null = null;
/** What Spotify Connect last reported, for a player that appears before its first poll. */
export const lastSpotifySession = () => lastSession;
let pendingPlay: { playing: boolean; before: boolean | undefined; at: number } | undefined;
const playingListeners = new Set<(playing: boolean) => void>();
const PLAY_PATIENCE = 4000;

/** Called synchronously when a play, pause or toggle command leaves. */
export function announceSpotifyPlaying(action: "toggle" | "play" | "pause") {
  if (action === "toggle" && shownPlaying === undefined) return;
  const playing = action === "toggle" ? !shownPlaying : action === "play";
  pendingPlay = { playing, before: shownPlaying, at: Date.now() };
  shownPlaying = playing;
  playingListeners.forEach((listener) => listener(playing));
}
/** The command failed: back to what was shown before the press. */
export function withdrawSpotifyPlaying() {
  if (!pendingPlay) return;
  const before = pendingPlay.before;
  pendingPlay = undefined;
  if (before === undefined) return;
  shownPlaying = before;
  playingListeners.forEach((listener) => listener(before));
}
export function onSpotifyPlayingAnnounced(listener: (playing: boolean) => void) {
  playingListeners.add(listener);
  return () => { playingListeners.delete(listener); };
}

/** Spotify's report, or the chosen track while Spotify has not caught up yet. */
export function reconcileSpotifySession(reported: MediaSession | null): MediaSession | null {
  const session = reconcileTrack(reported);
  if (session && pendingPlay) {
    if (session.playing === pendingPlay.playing || Date.now() - pendingPlay.at >= PLAY_PATIENCE) pendingPlay = undefined;
    else { shownPlaying = pendingPlay.playing; return { ...session, playing: pendingPlay.playing }; }
  }
  shownPlaying = session?.title ? session.playing : undefined;
  lastSession = session;
  return session;
}

function reconcileTrack(reported: MediaSession | null): MediaSession | null {
  if (announced) {
    const fresh = Date.now() - announced.at < PATIENCE;
    if (reported?.title && same(reported, announced.session)) {
      const cover = announced.session.cover;
      if (cover) confirmed = { title: reported.title, artist: reported.artist, cover };
      announced = undefined;
    } else if (fresh) {
      const elapsed = (Date.now() - announced.at) / 1000;
      return { ...announced.session, elapsed: Math.min(elapsed, announced.session.duration ?? elapsed) };
    } else {
      announced = undefined;
    }
  }
  // Keep the cover that was already shown while Spotify's report brings none.
  if (reported?.title && !reported.cover && confirmed && same(reported, confirmed)) return { ...reported, cover: confirmed.cover };
  return reported;
}

/** Tells a player at once when a track is chosen, without waiting for its next poll. */
export function onSpotifyTrackAnnounced(listener: (session: MediaSession) => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

/** The native Spotify player reports a new track, play, pause or seek the moment it happens (spotify_connect.rs):
 *  views that show the player refresh on it instead of waiting for their next poll. */
const mediaChangeListeners = new Set<() => void>();
let mediaChangeBound = false;
export function onSpotifyMediaChanged(listener: () => void) {
  mediaChangeListeners.add(listener);
  if (!mediaChangeBound && typeof window !== "undefined" && "__TAURI_INTERNALS__" in window) {
    mediaChangeBound = true;
    void import("@tauri-apps/api/event").then(({ listen }) => listen("spotify-media-changed", () => {
      for (const notify of [...mediaChangeListeners]) notify();
    })).catch(() => { mediaChangeBound = false; });
  }
  return () => { mediaChangeListeners.delete(listener); };
}
