import { patchAster } from "./aster";
import { useStore } from "./store";

/**
 * How Stremio content is played. "mpv" is the native engine (libmpv, the core of Stremio desktop and of
 * players like Kodi/MPC): every container, video and audio codec, HDR, bitstream to an AV receiver,
 * ASS/PGS/VobSub subtitles drawn natively. "web" is the WebView's <video> with the ffmpeg conversion, kept
 * as a fallback when the native engine cannot start.
 */
export type CinemaEngineName = "mpv" | "web";
export type Passthrough = "ac3" | "eac3" | "dts" | "dts-hd" | "truehd";
export type CinemaEngineSettings = {
  engine: CinemaEngineName;
  /** Hardware decoding: "auto-safe" (GPU when it's reliable), "auto-copy" (GPU, read back), "no". */
  hwdec: "auto-safe" | "auto-copy" | "no";
  /** Speaker layout sent to Windows: auto follows the device, or force a layout. */
  channels: "auto" | "stereo" | "5.1" | "7.1";
  /** Formats sent untouched to the receiver over HDMI/S/PDIF (Kodi's "passthrough"). Empty: decode everything. */
  passthrough: Passthrough[];
  /** Exclusive WASAPI output: needed by some receivers for TrueHD/DTS-HD, mutes other apps meanwhile. */
  exclusive: boolean;
  /** Night mode: compress loud scenes and lift dialogue. */
  nightMode: boolean;
  /** Mix the dialogue channel louder (centre boost) when downmixing. */
  dialogue: boolean;
  /** Allow volume above 100% (up to 150%), like Kodi's amplification. */
  boost: boolean;
  /** HDR: "auto" sends HDR to an HDR display and tone-maps on SDR ones; "tonemap" always tone-maps. */
  hdr: "auto" | "tonemap";
  /** Video quality: "balanced" (default scalers) or "high" (mpv's high-quality profile). */
  quality: "balanced" | "high";
  /** Smooth motion: resample to the display refresh and interpolate (reduces 24p judder). */
  smoothMotion: boolean;
  /** Deinterlace: "auto" only on interlaced sources. */
  deinterlace: "auto" | "yes" | "no";
  /** Audio offset in seconds (positive: audio later). */
  audioDelay: number;
  /** Read-ahead cache for network streams, in seconds. */
  cacheSeconds: 30 | 60 | 120 | 300;
};

export const passthroughFormats: Passthrough[] = ["ac3", "eac3", "dts", "dts-hd", "truehd"];
export const audioDelayStep = .05;

const defaults: CinemaEngineSettings = {
  engine: "mpv", hwdec: "auto-safe", channels: "auto", passthrough: [], exclusive: false, nightMode: false, dialogue: false,
  boost: false, hdr: "auto", quality: "balanced", smoothMotion: false, deinterlace: "auto", audioDelay: 0, cacheSeconds: 300,
};

declare module "./types" {
  interface AsterSettings {
    cinemaEngine?: Partial<CinemaEngineSettings>;
  }
}

const one = <T extends string | number>(value: unknown, allowed: readonly T[], fallback: T): T =>
  allowed.includes(value as T) ? value as T : fallback;

export function cinemaEngineSettings(value?: Partial<CinemaEngineSettings>): CinemaEngineSettings {
  return {
    engine: one(value?.engine, ["mpv", "web"] as const, defaults.engine),
    hwdec: one(value?.hwdec, ["auto-safe", "auto-copy", "no"] as const, defaults.hwdec),
    channels: one(value?.channels, ["auto", "stereo", "5.1", "7.1"] as const, defaults.channels),
    passthrough: Array.isArray(value?.passthrough) ? passthroughFormats.filter((format) => value.passthrough!.includes(format)) : [],
    exclusive: value?.exclusive === true,
    nightMode: value?.nightMode === true,
    dialogue: value?.dialogue === true,
    boost: value?.boost === true,
    hdr: one(value?.hdr, ["auto", "tonemap"] as const, defaults.hdr),
    quality: one(value?.quality, ["balanced", "high"] as const, defaults.quality),
    smoothMotion: value?.smoothMotion === true,
    deinterlace: one(value?.deinterlace, ["auto", "yes", "no"] as const, defaults.deinterlace),
    audioDelay: Number.isFinite(value?.audioDelay) ? Math.max(-5, Math.min(5, Math.round(value!.audioDelay! / audioDelayStep) * audioDelayStep)) : 0,
    // Until Dec 2026 every save wrote the old 1-minute default too: that value counts only if the user picked it.
    cacheSeconds: value?.cacheSeconds === 60 && !(value as { cacheChosen?: boolean } | undefined)?.cacheChosen
      ? defaults.cacheSeconds : one(value?.cacheSeconds, [30, 60, 120, 300] as const, defaults.cacheSeconds),
  };
}

export function useCinemaEngine() {
  return cinemaEngineSettings(useStore((state) => state.settings?.aster?.cinemaEngine));
}

export function saveCinemaEngine(update: Partial<CinemaEngineSettings>) {
  // Only what the user actually set is stored, so a changed default (cache: 5 min) still reaches everyone else.
  const stored = useStore.getState().settings?.aster?.cinemaEngine ?? {};
  return patchAster({ cinemaEngine: { ...stored, ...update, ...("cacheSeconds" in update ? { cacheChosen: true } : {}) } });
}

/** The audio filter chain for night mode and dialogue boost (ffmpeg filters through mpv's lavfi bridge). */
function audioFilters(settings: CinemaEngineSettings) {
  const chain: string[] = [];
  if (settings.dialogue) chain.push("lavfi=[pan=stereo|FL<FL+1.6*FC+0.5*BL+0.5*SL|FR<FR+1.6*FC+0.5*BR+0.5*SR]");
  if (settings.nightMode) chain.push("lavfi=[acompressor=threshold=-24dB:ratio=4:attack=10:release=250:makeup=6dB]");
  // Films are mastered far quieter than music and games: twice the level (+6 dB) at 100 %, with a limiter after it
  // so that the loudest moments are held under full scale instead of clipping.
  chain.push("lavfi=[volume=6dB,alimiter=limit=0.95:level=false]");
  return chain.join(",");
}

/**
 * mpv options for these settings. Passthrough and filters can't work together: when a passthrough format is
 * selected, filters only apply to the tracks mpv decodes itself (mpv skips them for bitstreamed audio).
 */
export function mpvOptions(settings: CinemaEngineSettings, captions: { size: number; delay: number; languages: string[]; audioLanguages: string[] }): Record<string, string> {
  const options: Record<string, string> = {
    "vo": "gpu-next",
    "gpu-api": "d3d11",
    "hwdec": settings.hwdec,
    "keep-open": "yes",
    "force-window": "yes",
    "idle": "yes",
    // Never a helper process: on a URL it cannot open, mpv's ytdl hook would start yt-dlp. Aster resolves streams itself.
    "ytdl": "no",
    "input-default-bindings": "no",
    "input-vo-keyboard": "no",
    "osc": "no",
    "osd-level": "0",
    "cursor-autohide": "always",
    "audio-channels": settings.channels === "auto" ? "auto-safe" : settings.channels,
    "audio-spdif": settings.passthrough.join(","),
    // Exclusive output exists only in WASAPI, and mpv reads it when it opens the output: it is passed here, at
    // start, and a change during playback reopens the output (ao-reload, see MpvPlayback). The trailing comma
    // lets mpv fall back to another output if WASAPI itself cannot open.
    "ao": "wasapi,",
    "audio-exclusive": settings.exclusive ? "yes" : "no",
    "volume-max": settings.boost ? "150" : "100",
    "audio-delay": String(settings.audioDelay),
    "target-colorspace-hint": settings.hdr === "auto" ? "yes" : "no",
    "tone-mapping": "bt.2446a",
    "hdr-compute-peak": "yes",
    "deinterlace": settings.deinterlace,
    "video-sync": settings.smoothMotion ? "display-resample" : "audio",
    "interpolation": settings.smoothMotion ? "yes" : "no",
    "tscale": "oversample",
    "cache": "yes",
    "demuxer-readahead-secs": String(settings.cacheSeconds),
    "cache-secs": String(settings.cacheSeconds),
    // Room for the chosen look-ahead even on 4K remuxes (~55 Mbit/s): about 7 MiB per second, capped at 2 GiB.
    "demuxer-max-bytes": `${Math.min(2048, Math.max(256, settings.cacheSeconds * 7))}MiB`,
    "network-timeout": "30",
    "sub-auto": "fuzzy",
    "sub-scale": String(captions.size / 100),
    "sub-delay": String(captions.delay),
    "sub-ass-override": "scale",
    "sub-font": "Google Sans Flex",
    "sub-border-size": "2.4",
    "sub-shadow-offset": "1",
    "slang": captions.languages.join(","),
    "alang": captions.audioLanguages.join(","),
    "screenshot-format": "png",
  };
  if (settings.quality === "high") options.profile = "high-quality";
  const filters = audioFilters(settings);
  if (filters) options.af = filters;
  return options;
}
