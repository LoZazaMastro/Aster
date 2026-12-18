export type MusicRepeat = "off" | "all" | "one";
export type MusicTransport = "toggle" | "previous" | "next";

export type MusicOptions = { volume: number; shuffle: boolean; repeat: MusicRepeat };

export type MusicQueueEntry = { id: string; uri: string; title: string; artist?: string | null; art?: string | null; canRemove: boolean; canPlay?: boolean };
export type MusicQueueSnapshot = { current: MusicQueueEntry | null; next: MusicQueueEntry[] };
export type MusicQueueChange = { action: "jump" | "remove"; id: string; uri: string };

type RemoteMusicSource = "spotify" | "youtubeMusic";
type VolumeListener = (source: RemoteMusicSource, volume: number) => void;
const volumeListeners = new Set<VolumeListener>();

export function observeRemoteVolume(listener: VolumeListener) {
  volumeListeners.add(listener);
  return () => { volumeListeners.delete(listener); };
}

export function publishRemoteVolume<T extends { volume: number }>(source: RemoteMusicSource, requested: number | undefined, player: T | null) {
  if (requested !== undefined && player && Number.isFinite(player.volume)) {
    for (const update of volumeListeners) update(source, player.volume);
  }
  return player;
}

const repeatLabels: Record<MusicRepeat, string> = { off: "Off", all: "Repeat all", one: "Repeat one" };

export const musicRepeatLabel = (repeat: MusicRepeat) => repeatLabels[repeat];
export const nextMusicRepeat = (repeat: MusicRepeat): MusicRepeat => repeat === "off" ? "all" : repeat === "all" ? "one" : "off";

export function musicTimeLabel(seconds: number) {
  const safe = Number.isFinite(seconds) ? Math.max(0, Math.floor(seconds)) : 0;
  const secs = String(safe % 60).padStart(2, "0");
  return `${Math.floor(safe / 60)}:${secs}`;
}
