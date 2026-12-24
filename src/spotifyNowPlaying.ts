import type { MediaSession } from "./asterApi";

type Announced = { session: MediaSession; startedAt?: number };
type Identity = Pick<MediaSession, "uri" | "title" | "artist" | "album">;
let announced: Announced | undefined;
/** The cover of the confirmed track, while Spotify's own report has none yet. */
let confirmed: (Identity & { cover: string }) | undefined;
const listeners = new Set<(session: MediaSession) => void>();
/** Allow a late media poll after the native player confirms the selection. */
const PATIENCE = 8000;

// The transport shows Play until the first matching report, even when the
// receiver has already accepted the load and is about to start the track.
/** Spotify starting to play, however it was started: the music widget opens on the source that played last. */
const startListeners = new Set<() => void>();
export function onSpotifyStarted(listener: () => void) {
  startListeners.add(listener);
  return () => { startListeners.delete(listener); };
}
function spotifyStarted() { startListeners.forEach((listener) => listener()); }

export const spotifyTrackStarting = () => announced !== undefined;

const normalized = (name: string) => name.trim().toLowerCase();
function same(a: Identity, b: Identity) {
  if (a.uri && b.uri) return a.uri === b.uri;
  return normalized(a.title) === normalized(b.title)
    && (!a.album || !b.album || normalized(a.album) === normalized(b.album))
    && (!a.artist || !b.artist || normalized(a.artist.split(",")[0]) === normalized(b.artist.split(",")[0]));
}

/** Called with the chosen track right when the play command leaves. */
export function announceSpotifyTrack(track: { uri?: string; title: string; artist: string; album?: string | null; cover?: string | null; duration?: number }) {
  const session: MediaSession = {
    app: "Spotify Connect", uri: track.uri, title: track.title, artist: track.artist, album: track.album ?? undefined,
    cover: track.cover ?? null, playing: false, elapsed: 0, duration: track.duration,
  };
  spotifyStarted();
  appliedReport = issuedReport;
  pendingPlay = undefined;
  shownPlaying = false;
  announced = { session };
  lastSession = session;
  confirmed = undefined;
  listeners.forEach((listener) => listener(session));
}

/** A poll from the previous play can even name the same song. Only the matching
 *  native request can confirm that this play has started. */
export function confirmSpotifyTrack() {
  if (!announced) return;
  announced.startedAt = Date.now();
  for (const notify of [...mediaChangeListeners]) notify();
}

/** Forgets a choice whose play command failed. */
export function withdrawSpotifyTrack() {
  if (announced) clearSpotifySession();
}

export function clearSpotifySession() {
  appliedReport = issuedReport;
  announced = undefined;
  confirmed = undefined;
  pendingPlay = undefined;
  lastSession = null;
  shownPlaying = undefined;
  for (const notify of [...mediaChangeListeners]) notify();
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
  if (playing) spotifyStarted();
  pendingPlay = { playing, before: shownPlaying, at: Date.now() };
  shownPlaying = playing;
  const pending = pendingPlay;
  playingListeners.forEach((listener) => listener(playing));
  return pending;
}
/** The command failed: back to what was shown before the press. */
export function withdrawSpotifyPlaying(expected?: typeof pendingPlay) {
  if (!pendingPlay || (expected && expected !== pendingPlay)) return;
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

let issuedReport = 0;
let appliedReport = 0;

/** Ignore a delayed poll after a newer report, track selection or disconnect. */
export function beginSpotifyReport() {
  const request = ++issuedReport;
  return (reported: MediaSession | null) => {
    if (request <= appliedReport) return lastSession;
    appliedReport = request;
    return reconcileSpotifySession(reported);
  };
}

/** Spotify's report, or the chosen track while Spotify has not caught up yet. */
/** Whether Spotify was playing at its last report: the widget follows the source that starts, not one that goes on. */
let reportedPlaying = false;

export function reconcileSpotifySession(reported: MediaSession | null): MediaSession | null {
  if (reported?.playing && !reportedPlaying) spotifyStarted();
  reportedPlaying = !!reported?.playing;
  const session = reconcileTrack(reported);
  // A transfer can end the session before Play/Pause is acknowledged.
  if (pendingPlay && (!session?.title || !lastSession || !same(session, lastSession))) pendingPlay = undefined;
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
    if (announced.startedAt === undefined) return announced.session;
    if (reported?.title && same(reported, announced.session)) {
      const cover = announced.session.cover;
      if (cover) confirmed = { ...announced.session, cover };
      announced = undefined;
    } else if (Date.now() - announced.startedAt < PATIENCE) {
      return announced.session;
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
