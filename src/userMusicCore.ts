// Tracks whether the user's own music (local library, Spotify, YouTube Music) is audible, so
// game themes, trailers and the interface soundtrack can stay quiet instead of playing on top.
// Pure logic without imports, so it can be exercised outside the app.

export type MediaLike = { app?: string; title?: string; artist?: string; playing?: boolean; starting?: boolean } | null | undefined;
export type ExternalSource = "spotify" | "youtubeMusic" | "other";
export type MusicStartSource = "local" | "spotify" | "youtubeMusic";

export type UserMusicState = {
  local: boolean;
  spotify: boolean;
  youtubeMusic: boolean;
  /** Another app's media session is playing (not the user's music, but still audible). */
  other: boolean;
  /** The external sources reflect a recent reading or event rather than a stale guess. */
  known: boolean;
};

export const userMusicPlaying = (state: UserMusicState) => state.local || state.spotify || state.youtubeMusic;

/** Which source a native media session belongs to; null when it is silent or is Aster itself. */
export function classifySession(media: MediaLike, documentTitle = ""): ExternalSource | null {
  const title = media?.title?.trim();
  // Between two tracks the player is silent but not paused: it still counts as the user's music.
  if (media?.starting && media.app === "YouTube Music") return "youtubeMusic";
  if (!(media?.playing || media?.starting) || !title) return null;
  const app = media.app ?? "";
  if (/\baster\b|webview[.\s_-]*2/i.test(app)) return null;
  if (!media.artist && title.toLowerCase() === documentTitle.trim().toLowerCase()) return null;
  if (app === "YouTube Music") return "youtubeMusic";
  if (/spotify/i.test(app)) return "spotify";
  return "other";
}

export interface TrackerDeps {
  read: () => Promise<MediaLike>;
  documentTitle: () => string;
  hidden: () => boolean;
  schedule: (run: () => void, ms: number) => unknown;
  cancel: (handle: unknown) => void;
  /** Delay between native readings while someone is watching. */
  interval?: number;
  /** How long readings continue after the last watcher leaves, so quick hovers stay warm. */
  grace?: number;
}

export function createUserMusicTracker(deps: TrackerDeps) {
  const interval = deps.interval ?? 2000;
  const grace = deps.grace ?? 15000;
  let state: UserMusicState = { local: false, spotify: false, youtubeMusic: false, other: false, known: false };
  const listeners = new Set<(next: UserMusicState, previous: UserMusicState) => void>();
  const starts = new Set<(source: MusicStartSource) => void>();
  let watchers = 0;
  let polling = false;
  let timer: unknown;
  let idle: unknown;
  /** Epoch of the reading in flight; readings from an older epoch never block a new one. */
  let reading: number | undefined;
  // Bumped by events; a reading that began before one is older than the event and is dropped.
  let epoch = 0;

  function set(patch: Partial<UserMusicState>) {
    const next = { ...state, ...patch };
    if ((Object.keys(next) as (keyof UserMusicState)[]).every(key => next[key] === state[key])) return;
    const previous = state;
    state = next;
    listeners.forEach(listener => listener(next, previous));
  }

  function started(source: MusicStartSource) {
    starts.forEach(listener => listener(source));
  }

  function arm(ms: number) {
    if (timer !== undefined) deps.cancel(timer);
    timer = deps.schedule(() => { timer = undefined; void poll(); }, ms);
  }

  async function poll() {
    if (!polling) return;
    if (reading !== epoch && !deps.hidden()) {
      const at = epoch;
      reading = at;
      try {
        const media = await deps.read();
        if (polling && at === epoch) {
          const kind = classifySession(media, deps.documentTitle());
          set({ spotify: kind === "spotify", youtubeMusic: kind === "youtubeMusic", other: kind === "other", known: true });
        }
      } catch {
        // Keep the last known sources through a transient provider error.
        if (polling && at === epoch) set({ known: true });
      } finally {
        if (reading === at) reading = undefined;
      }
    }
    if (polling && timer === undefined) arm(interval);
  }

  function stop() {
    idle = undefined;
    if (watchers) return;
    polling = false;
    if (timer !== undefined) deps.cancel(timer);
    timer = undefined;
    epoch++;
    set({ known: false });
  }

  return {
    get: () => state,
    playing: () => userMusicPlaying(state),
    subscribe(listener: (next: UserMusicState, previous: UserMusicState) => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    /** Runs when the user starts music: local playback begins or a provider reports that it started. */
    onStarted(listener: (source: MusicStartSource) => void) {
      starts.add(listener);
      return () => { starts.delete(listener); };
    },
    /** Keeps native readings going until the returned function is called. */
    watch() {
      watchers++;
      if (idle !== undefined) { deps.cancel(idle); idle = undefined; }
      if (!polling) {
        polling = true;
        void poll();
      }
      let done = false;
      return () => {
        if (done) return;
        done = true;
        watchers--;
        if (!watchers && idle === undefined) idle = deps.schedule(stop, grace);
      };
    },
    /** Reads again now, e.g. when the window becomes visible. */
    refresh() {
      if (!polling) return;
      if (timer !== undefined) deps.cancel(timer);
      timer = undefined;
      void poll();
    },
    setLocal(playing: boolean) {
      if (playing === state.local) return;
      if (playing) {
        // The native coordinator pauses Spotify and YouTube Music when local playback starts.
        epoch++;
        set({ local: true, spotify: false, youtubeMusic: false });
        started("local");
      } else set({ local: false });
    },
    externalStarted(source: "spotify" | "youtubeMusic") {
      epoch++;
      set({ spotify: source === "spotify", youtubeMusic: source === "youtubeMusic", known: true });
      started(source);
    },
  };
}

export type UserMusicTracker = ReturnType<typeof createUserMusicTracker>;
