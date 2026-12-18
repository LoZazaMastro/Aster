// Which per-game media "Delete downloaded themes" and "Delete downloaded soundbites"
// act on. Kept free of app state so the rules can be checked on their own:
// deleting themes never touches a Launch Curtain soundbite, and the other way round.

type Track = { src: string; kind?: string; downloaded?: boolean };
type Media = { theme?: Track; curtain?: { track?: Track } };
export type RemovedMedia = Array<{ gameId: string; src: string }>;
export type MediaRemoval = { themes?: RemovedMedia; soundbites?: RemovedMedia };

const slashes = (path: string) => path.replaceAll("\\", "/").toLowerCase();

/** Local theme files Aster downloaded (YouTube streams and the player's own files are excluded). */
export function downloadedThemeSources(gameMedia: Record<string, Media> = {}, gameId?: string) {
  return new Set(Object.entries(gameMedia).flatMap(([id, media]) => {
    const theme = media.theme;
    if ((gameId && gameId !== id) || !theme || theme.kind === "youtube" || theme.downloaded === false) return [];
    return theme.downloaded || /\/game-themes\/[^/]+\/theme-\d+(?:-\d+)?\.[a-z0-9]+$/.test(slashes(theme.src)) ? [theme.src] : [];
  }));
}

/** Launch Curtain soundbites downloaded from iiDB; imported soundbites stay. */
export function downloadedSoundbiteSources(gameMedia: Record<string, Media> = {}) {
  return new Set(Object.values(gameMedia).flatMap((media) => {
    const track = media.curtain?.track;
    if (!track?.src) return [];
    const path = slashes(track.src);
    const iidb = /\/art\/curtain-media\/[0-9a-f]{40}\/iidb-[0-9a-f]{40}\.[a-z0-9]+$/.test(path);
    const restored = track.downloaded === true && /\/art\/portable-backups\/[\w-]+\/[^/]+$/.test(path);
    return iidb || restored ? [track.src] : [];
  }));
}

/** `gameMedia` without the entries the backend cleared, or the same object when nothing changed. */
export function withoutRemovedGameMedia<T extends Media>(gameMedia: Record<string, T>, result: MediaRemoval) {
  const themes = result.themes ?? [];
  const soundbites = result.soundbites ?? [];
  if (!themes.length && !soundbites.length) return gameMedia;
  const next = { ...gameMedia };
  for (const { gameId, src } of themes) {
    const item = next[gameId];
    if (!item?.theme || item.theme.src !== src) continue;
    const { theme: _theme, ...remaining } = item;
    if (Object.keys(remaining).length) next[gameId] = remaining as T;
    else delete next[gameId];
  }
  for (const { gameId, src } of soundbites) {
    const item = next[gameId];
    if (!item?.curtain?.track || item.curtain.track.src !== src) continue;
    const { track: _track, ...curtain } = item.curtain;
    next[gameId] = { ...item, curtain };
  }
  return next;
}
