import type { AsterSettings } from "./types";

export type InterfaceTrack = { path: string; folder?: string; title: string };
export type Soundtrack = { track?: InterfaceTrack; volume?: number; start?: number; loop?: boolean; surround?: boolean };
export type InterfaceMusicSettings = Soundtrack & { enabled?: boolean };

export const DEFAULT_INTERFACE_VOLUME = 28;
export const AUDIO_ENDPOINT_CHANGE = "aster-audio-endpoint-change";

export function soundtrackVolume(value = DEFAULT_INTERFACE_VOLUME) {
  return Number.isFinite(value) ? Math.max(0, Math.min(100, value)) : DEFAULT_INTERFACE_VOLUME;
}

export function interfaceSoundtrack(settings: AsterSettings | undefined) {
  const music = settings?.interfaceMusic;
  return music?.enabled === false ? null : music ?? {};
}
