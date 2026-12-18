import { holdNewsMusic } from "./gameThemePreviewAudio";

const playing = new Set<string>();

export function setNewsMediaPlaying(key: string, active: boolean) {
  if (active) playing.add(key);
  else playing.delete(key);
  holdNewsMusic(playing.size > 0);
}

export function releaseNewsMediaAudio() {
  playing.clear();
  holdNewsMusic(false);
}
