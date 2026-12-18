import { invoke } from "./asterApi";
import { gameThemeEffects } from "./gameMedia";
import { useStore } from "./store";
import { surroundChannels } from "./themeMix";

export type IidbSoundbite = {
  id: string;
  title: string;
  gameTitle: string;
  url: string;
  previewUrl: string;
  durationMs?: number | null;
};

type SavedSoundbite = { path: string; title: string };
type SoundbiteMix = { normalize: boolean; channels: 0 | 6 | 8 };

export const searchCurtainSoundbites = (query: string, automatic = false) =>
  invoke<IidbSoundbite[]>("search_curtain_soundbites", { query, automatic });

let speakers: { checked: number; channels: Promise<0 | 6 | 8> } | undefined;

// The same 5.1/7.1 detection the theme mixer uses, remembered briefly so a batch
// of downloads does not open an audio context for every clip.
function outputChannels() {
  const now = Date.now();
  if (speakers && now - speakers.checked < 30_000) return speakers.channels;
  const channels = (async () => {
    const context = new AudioContext();
    try { return await surroundChannels(context.destination); }
    finally { void context.close().catch(() => {}); }
  })().catch(() => 0 as const);
  speakers = { checked: now, channels };
  return channels;
}

/** Game theme normalization and upmix, applied by the backend while the soundbite is saved. */
async function soundbiteMix(): Promise<SoundbiteMix> {
  const { normalize, surround } = gameThemeEffects(useStore.getState().settings?.aster);
  return { normalize, channels: surround ? await outputChannels() : 0 };
}

export const downloadCurtainSoundbite = async (gameId: string, soundbite: IidbSoundbite, requestId?: string) =>
  invoke<SavedSoundbite>("download_curtain_soundbite", { gameId, url: soundbite.url, title: soundbite.title, mix: await soundbiteMix(), requestId });

export const cancelCurtainSoundbite = (requestId: string) => invoke<boolean>("cancel_curtain_soundbite", { requestId });

export const importCurtainSoundbite = (gameId: string, path: string) =>
  invoke<SavedSoundbite>("import_curtain_soundbite", { gameId, path });
