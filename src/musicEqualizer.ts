import { patchAster } from "./aster";
import { useStore } from "./store";

export const EQUALIZER_FREQUENCIES = [63, 125, 250, 500, 1000, 2000, 4000, 8000, 12000] as const;
export const EQUALIZER_MIN_DB = -12;
export const EQUALIZER_MAX_DB = 12;
const QUALITY = 1.4;
const FLAT = EQUALIZER_FREQUENCIES.map(() => 0);
type Gains = readonly number[];
export type MusicEqualizer = { enabled: boolean; gains: number[] };
const DEFAULT: MusicEqualizer = { enabled: false, gains: FLAT };

// Each curve follows the same low-to-high order as EQUALIZER_FREQUENCIES.
export const EQUALIZER_PRESETS = [
  { id: "flat", label: "Flat EQ", gains: [0, 0, 0, 0, 0, 0, 0, 0, 0] },
  { id: "acoustic", label: "Acoustic", gains: [2, 1, 0, -1, 1, 2, 3, 2, 1] },
  { id: "blues", label: "Blues", gains: [2, 3, 1, 0, -1, 1, 2, 0, -1] },
  { id: "classical", label: "Classical", gains: [4, 3, 2, 1, 0, 1, 2, 3, 4] },
  { id: "country", label: "Country", gains: [1, 2, 2, 0, 1, 3, 2, 1, 0] },
  { id: "dance", label: "Dance", gains: [5, 6, 3, 0, 0, -2, 1, 3, 2] },
  { id: "electronic", label: "Electronic", gains: [6, 4, 2, -2, -3, 1, 3, 4, 5] },
  { id: "folk", label: "Folk", gains: [-1, 1, 2, 1, 0, 2, 3, 1, -1] },
  { id: "funk", label: "Funk", gains: [3, 5, 2, -2, -1, 2, 3, 0, 1] },
  { id: "hip-hop", label: "Hip Hop", gains: [6, 5, 2, 0, -1, 1, 2, 0, 1] },
  { id: "jazz", label: "Jazz", gains: [4, 3, 1, 0, -2, -1, 2, 3, 2] },
  { id: "latin", label: "Latin", gains: [3, 4, 1, -1, 0, 2, 4, 3, 0] },
  { id: "metal", label: "Metal", gains: [5, 4, 1, -3, -2, 2, 5, 4, 3] },
  { id: "pop", label: "Pop", gains: [1, 2, 3, 4, 3, 1, 0, 1, 2] },
  { id: "rnb", label: "R&B", gains: [5, 4, 1, -2, -1, 2, 1, 2, 3] },
  { id: "reggae", label: "Reggae", gains: [6, 5, 3, -1, -2, 1, 2, 0, -1] },
  { id: "rock", label: "Rock", gains: [5, 4, 2, 0, -2, 0, 3, 4, 4] },
  { id: "soul", label: "Soul", gains: [2, 3, 2, 1, 1, 3, 2, 0, -1] },
  { id: "bass-boost", label: "Bass boost", gains: [7, 5, 2, 0, 0, 0, 0, 0, 0] },
  { id: "treble-boost", label: "Treble boost", gains: [0, 0, 0, 0, 0, 1, 3, 5, 6] },
  { id: "voice", label: "Clear vocals", gains: [-3, -2, -1, 1, 3, 4, 3, 0, -1] },
] as const;

function normalized(preference: MusicEqualizer | undefined): MusicEqualizer {
  if (!preference || !Array.isArray(preference.gains)) return DEFAULT;
  // R157 stored the 12 kHz band immediately after 4 kHz.
  const saved = preference.gains.length === 8
    ? [...preference.gains.slice(0, 7), 0, preference.gains[7]]
    : preference.gains;
  if (saved.length !== FLAT.length) return DEFAULT;
  const enabled = preference.enabled === true;
  if (saved === preference.gains && preference.enabled === enabled && saved.every(gain =>
    Number.isInteger(gain) && gain >= EQUALIZER_MIN_DB && gain <= EQUALIZER_MAX_DB)) return preference;
  const gains = EQUALIZER_FREQUENCIES.map((_, i) => {
    const gain = saved[i];
    return Number.isFinite(gain) ? Math.min(EQUALIZER_MAX_DB, Math.max(EQUALIZER_MIN_DB, Math.round(gain))) : 0;
  });
  return { enabled, gains };
}

export const useMusicEqualizer = () => normalized(useStore(state => state.settings?.aster?.musicEqualizer));
export const getMusicEqualizer = () => normalized(useStore.getState().settings?.aster?.musicEqualizer);
export async function setMusicEqualizer(preference: MusicEqualizer) {
  return patchAster({ musicEqualizer: normalized(preference) });
}

function headroom(gains: Gains) {
  return 10 ** (-Math.max(0, ...gains) / 20);
}

export function connectMusicEqualizer(context: BaseAudioContext, input: AudioNode, output: AudioNode, initial: MusicEqualizer) {
  const settings = normalized(initial);
  const gains = settings.enabled ? settings.gains : FLAT;
  const preamp = context.createGain();
  preamp.gain.value = headroom(gains);
  const filters = EQUALIZER_FREQUENCIES.map((frequency, index) => {
    const filter = context.createBiquadFilter();
    filter.type = "peaking";
    filter.frequency.value = frequency;
    filter.Q.value = QUALITY;
    filter.gain.value = gains[index];
    return filter;
  });
  let upstream: AudioNode = preamp;
  input.connect(preamp);
  for (const filter of filters) {
    upstream.connect(filter);
    upstream = filter;
  }
  upstream.connect(output);
  return (next: MusicEqualizer) => {
    const levels = next.enabled ? next.gains : FLAT;
    const now = context.currentTime;
    const apply = (param: AudioParam, value: number) => {
      param.cancelAndHoldAtTime(now);
      param.setTargetAtTime(value, now, .012);
    };
    apply(preamp.gain, headroom(levels));
    filters.forEach((filter, index) => apply(filter.gain, levels[index]));
  };
}
