import { create } from "zustand";

type MusicLink = "spotifyWeb" | "spotifyConnect" | "spotifyProfile" | "youtubeMusic";
export type ServiceLinks = Record<MusicLink, boolean> & { stremio: boolean; cinemaOffline: boolean; stremioProfile: string | null };

export const useServiceLinks = create<ServiceLinks>(() => ({
  cinemaOffline: false, stremio: false, stremioProfile: null, spotifyWeb: false, spotifyConnect: false, spotifyProfile: false, youtubeMusic: false,
}));

const revisions: Record<MusicLink, number> = { spotifyWeb: 0, spotifyConnect: 0, spotifyProfile: 0, youtubeMusic: 0 };
export function setMusicLink(link: MusicLink, linked: boolean) {
  revisions[link]++;
  if (useServiceLinks.getState()[link] !== linked) useServiceLinks.setState({ [link]: linked });
}

export async function observeMusicLink<T>(link: MusicLink, request: Promise<T>, linked: (value: T) => boolean) {
  const revision = ++revisions[link];
  const value = await request;
  if (revisions[link] === revision) setMusicLink(link, linked(value));
  return value;
}
