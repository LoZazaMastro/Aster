import { mediaLanguageTag } from "./views/cinemaStreamDetails";
import { language, locale, t } from "./i18n";
import { baseLanguage, languageMatch, languageName, STREMIO_LANGUAGES, stremioLanguageCode, stremioLanguageOptions } from "./languageCodes";
import { cinemaText as c } from "./locales/cinema";
import type { CSSProperties } from "react";

export const captionSizes = [85, 100, 120, 140] as const;
export const captionBackgrounds = Array.from({ length: 21 }, (_, index) => index * 5);
export const captionColors = ["white", "yellow", "green", "cyan"] as const;
export const captionEdges = ["none", "shadow", "outline", "emboss", "engrave"] as const;
export type CaptionEdge = typeof captionEdges[number];
export const captionFonts = ["sans", "serif", "mono"] as const;
type CaptionFont = typeof captionFonts[number];
/**
 * Preferred languages: "system" (Aster's interface language), then every language Stremio offers, as Stremio's
 * own codes ("ita", "eng", "pob"…, see languageCodes.ts). The audio list also has "original" (the film's main track).
 */
export const captionLanguages: readonly string[] = ["system", ...STREMIO_LANGUAGES];
export const audioLanguages: readonly string[] = ["original", ...captionLanguages];
export const captionDelayStep = .25;
export const maxCaptionDelay = 10;

type CaptionPrefs = {
  size: typeof captionSizes[number];
  background: typeof captionBackgrounds[number];
  color: typeof captionColors[number];
  edge: CaptionEdge;
  font: CaptionFont;
  /** "system" or a Stremio language code. */
  language: string;
  /** "original", "system" or a Stremio language code. */
  audio: string;
  automatic: boolean;
  /** Bottom of the subtitles above the bottom of the screen, in % of its height. */
  position: number;
  /** When subtitles turn on by themselves: never, always, or only when no audio track speaks the preferred language.
   *  Optional and never filled in by cinemaCaptions, so saving another preference can't freeze a value derived from `automatic`. */
  automaticMode?: CaptionAutoMode;
  delay: number;
};
export type CaptionAutoMode = "off" | "always" | "foreign";

type CinemaCaptionStyle = CSSProperties & {
  "--cinema-caption-size": string;
  "--cinema-caption-color": string;
  "--cinema-caption-background": string;
  "--cinema-caption-edge": string;
  "--cinema-caption-font": string;
};

const ink = { white: "#fff", yellow: "#ffe25b", green: "#9dff82", cyan: "#9af4ff" };
const edgeLabels: Record<CaptionEdge, string> = {
  none: "No edge", shadow: "Drop shadow", outline: "Outline", emboss: "Embossed", engrave: "Engraved",
};
const edgeShadow: Record<CaptionEdge, string> = {
  none: "none",
  shadow: ".08em .09em .12em #000, .05em .09em .25em #000",
  outline: ".045em 0 #000, -.045em 0 #000, 0 .045em #000, 0 -.045em #000, .035em .035em #000, -.035em .035em #000, .035em -.035em #000, -.035em -.035em #000",
  emboss: "-.042em -.042em .024em #fff9, .055em .055em .036em #000, .10em .10em .09em #000b",
  engrave: "-.055em -.055em .036em #000, .042em .042em .024em #fff9",
};
export const captionEdgeLabel = (edge: CaptionEdge) => c(edgeLabels[edge]);
const colorLabels = { white: "White", yellow: "Yellow", green: "Green", cyan: "Cyan" } as const;
export const captionColorLabel = (color: typeof captionColors[number]) => c(colorLabels[color]);
const fontLabels = { sans: "Sans serif", serif: "Serif", mono: "Monospace" };
const fontFamilies = { sans: '"Segoe UI", sans-serif', serif: 'Georgia, serif', mono: 'Consolas, monospace' };
export const captionFontLabel = (font: CaptionFont) => c(fontLabels[font]);

export function cinemaCaptionStyle(prefs: CaptionPrefs): CinemaCaptionStyle {
  return {
    "--cinema-caption-size": String(prefs.size / 100),
    "--cinema-caption-color": ink[prefs.color],
    "--cinema-caption-background": String(prefs.background / 100),
    "--cinema-caption-edge": edgeShadow[prefs.edge],
    "--cinema-caption-font": fontFamilies[prefs.font],
  };
}

const defaults: CaptionPrefs = { size: 100, background: 75, color: "white", edge: "none", font: "sans", language: "system", audio: "original", automatic: false, position: 15, delay: 0 };

declare module "./types" {
  interface AsterSettings {
    cinemaCaptions?: Partial<CaptionPrefs>;
  }
}

/** A saved language preference as a Stremio code; older settings saved two-letter codes ("it"). */
function preferredLanguage(value: unknown, keywords: string[]) {
  if (typeof value !== "string") return undefined;
  return keywords.includes(value) ? value : stremioLanguageCode(value) || undefined;
}

export function cinemaCaptions(value?: Partial<CaptionPrefs>): CaptionPrefs {
  return {
    size: value?.size && captionSizes.includes(value.size) ? value.size : defaults.size,
    background: value?.background != null && captionBackgrounds.includes(value.background) ? value.background : defaults.background,
    color: value?.color && captionColors.includes(value.color) ? value.color : defaults.color,
    edge: value?.edge && captionEdges.includes(value.edge) ? value.edge : defaults.edge,
    font: value?.font && captionFonts.includes(value.font) ? value.font : defaults.font,
    language: preferredLanguage(value?.language, ["system"]) ?? defaults.language,
    audio: preferredLanguage(value?.audio, ["original", "system"]) ?? defaults.audio,
    automatic: value?.automatic === true,
    position: typeof value?.position === "number" && Number.isFinite(value.position) ? Math.max(0, Math.min(40, value.position)) : defaults.position,
    // Kept only when it was saved, as saved: see CaptionPrefs.automaticMode.
    ...(value?.automaticMode === "off" || value?.automaticMode === "always" || value?.automaticMode === "foreign" ? { automaticMode: value.automaticMode } : {}),
    delay: value?.delay && Number.isFinite(value.delay) ? clampCaptionDelay(value.delay) : defaults.delay,
  };
}

/**
 * The primary language of a preference or a track, for comparisons: "it" for "ita", "it", "ITA" and "Italian",
 * "pt" for both "pob" and "por". "system" is Aster's interface language. "" when there is none.
 */
export function audioOrCaptionLanguage(value?: string): string {
  if (typeof value !== "string" || !value.trim() || value === "original") return "";
  const resolved = value === "system" ? language() : value;
  return baseLanguage(resolved) || mediaLanguageTag(resolved, locale());
}

/** The Stremio code a preference stands for: "system" becomes the interface language ("ita"), "original" stays "". */
export function preferredLanguageCode(value?: string): string {
  if (!value || value === "original") return "";
  return stremioLanguageCode(value === "system" ? language() : value);
}

/** A language's name in the interface language, with a capital initial. */
export function playbackLanguageName(value: string) {
  if (stremioLanguageCode(value)) return languageName(value, locale());
  try {
    const name = new Intl.DisplayNames(locale(), { type: "language", fallback: "none" }).of(audioOrCaptionLanguage(value));
    return name ? name.charAt(0).toLocaleUpperCase(locale()) + name.slice(1) : value;
  } catch { return value; }
}

/** The choices of a language preference: its keywords first, then Stremio's languages in alphabetical order. */
export function languagePreferenceOptions(keywords: readonly ("original" | "system")[]) {
  return [...keywords, ...stremioLanguageOptions(locale()).map(({ code }) => code)];
}

/**
 * Order subtitle tracks for the player's list: tracks in the preferred subtitle language first (the exact
 * variant before the others, "pob" before "por"), then the rest in their original order. The player puts
 * "Off" above them.
 */
export function orderSubtitleTracks<T>(tracks: readonly T[], preferred: string, languageOf: (track: T) => string | undefined): T[] {
  const code = preferredLanguageCode(preferred);
  return tracks.map((track, index) => ({ track, index, score: code ? languageMatch(code, languageOf(track)) : 0 }))
    .sort((a, b) => b.score - a.score || a.index - b.index).map(({ track }) => track);
}

export function clampCaptionDelay(value: number) {
  return Math.max(-maxCaptionDelay, Math.min(maxCaptionDelay, Math.round(value / captionDelayStep) * captionDelayStep));
}

export function captionDelayText(delay: number) {
  return t("{n} s", { n: new Intl.NumberFormat(locale(), { signDisplay: "exceptZero", maximumFractionDigits: 2 }).format(delay) });
}

function milliseconds(value: string) {
  return value.split(":").reduce((acc, piece) => acc * 60 + Number(piece.replace(",", ".")), 0) * 1000;
}

function timestamp(value: number) {
  const time = Math.max(0, Math.round(value));
  const pad = (segment: number, length = 2) => String(segment).padStart(length, "0");
  return [pad(Math.floor(time / 3600000)), pad(Math.floor(time / 60000) % 60), pad(Math.floor(time / 1000) % 60)].join(":") + "." + pad(time % 1000, 3);
}

/** Default distance of the bottom of the subtitles from the bottom of the screen, in % of its height: clear of
 *  the controls and the hint bar when they show (at 2560×1440 the last row ends near y 1220). */
export const defaultCaptionPosition = 15;
export const captionPositions = [5, 8, 10, 12, 15, 18, 20, 25] as const;

/**
 * Lays a cue out where the user wants subtitles: its bottom `bottomPercent` above the bottom of the video box,
 * always there, whether the controls show or not (they used to push the lines up and let them fall back).
 * SSA overrides (they also occur in SRT downloads and embedded text tracks) are read for alignment and dropped;
 * spaces at the end of a line go too, since Chromium paints the cue background under them as a loose patch.
 */
export function prepareCaptionCue(cue: VTTCue, bottomPercent = defaultCaptionPosition, _size = 100) {
  const alignment = cue.text.match(/\{[^{}]*?\\an([1-9])(?=\\|\})/i);
  // An explicit override identifies ASS syntax inside otherwise plain SRT/VTT text.
  const hasOverrides = /\{\s*\\[^{}]*\}/.test(cue.text);
  let wrap = 0;
  const clean = cue.text.replace(/\{\s*\\[^{}]*\}|\\[Nnh]/g, token => {
    if (token[0] === "{") {
      for (const match of token.matchAll(/\\q([0-3])(?=\\|\s*\})/g)) wrap = Number(match[1]);
      return "";
    }
    if (token === "\\N") return "\n";
    if (!hasOverrides) return token;
    if (token === "\\h") return "\u00a0";
    return wrap === 2 ? "\n" : " ";
  }).split("\n").map((line) => line.replace(/[ \t]+$/, "")).filter((line, index, lines) => line || index < lines.length - 1).join("\n");
  if (clean !== cue.text) cue.text = clean;
  if (cue.vertical) return;
  const n = alignment ? Number(alignment[1]) : 2;
  const bottom = Math.max(0, Math.min(60, bottomPercent));
  const line = n >= 7 ? 6 : n >= 4 ? 50 : 100 - bottom;
  const lineAlign: LineAlignSetting = n >= 7 ? "start" : n >= 4 ? "center" : "end";
  if (cue.snapToLines) cue.snapToLines = false;
  if (cue.line !== line) cue.line = line;
  if (cue.lineAlign !== lineAlign) cue.lineAlign = lineAlign;
  if (alignment) {
    cue.align = ["start", "center", "end"][(n - 1) % 3] as AlignSetting;
    cue.position = [6, 50, 94][(n - 1) % 3];
  }
}

/**
 * Subtitles as WebVTT, from SRT, WebVTT or ASS/SSA text, shifted by `delay` seconds.
 *
 * A cue that the shift moves wholly before 0 is dropped. It used to become a zero-length cue at
 * 00:00:00.000, and Chromium's cue timeline treats both ends of a cue as inclusive: while the clock sat at 0,
 * every one of those cues was "active". After a seek through the converted stream (which restarts the clock at
 * 0 from the seek point, so `delay` is minus the seek time) every line already spoken piled up on screen, from
 * the top down past the controls, until the picture started moving again.
 */
export function captionText(raw: string, delay = 0) {
  let text = raw.replace(/^﻿/, "").replace(/\r\n?/g, "\n").trimStart();
  if (/^\[Script Info\]/i.test(text) || /^Dialogue:/m.test(text) && !/-->/.test(text)) {
    const converted = assToVtt(text);
    if (!converted) return null;
    text = converted;
  }
  const vtt = /^WEBVTT(?:[\t \n]|$)/.test(text);
  const cueLine = /^((?:\d+:)?\d{1,2}:\d{2}[.,]\d{1,3})\s*-->\s*((?:\d+:)?\d{1,2}:\d{2}[.,]\d{1,3})([^\n]*)$/;
  const kept: string[] = [];
  let cues = 0;
  for (const block of text.split(/\n[\t ]*\n+/)) {
    const lines = block.split("\n");
    const at = lines.findIndex((line) => cueLine.test(line.trim()));
    if (at < 0) {
      // The WebVTT header and its NOTE, STYLE and REGION blocks stay; SRT has none.
      if (vtt && (kept.length === 0 || /^(NOTE|STYLE|REGION)\b/.test(block))) kept.push(block);
      continue;
    }
    const [, start, end, settings] = cueLine.exec(lines[at].trim())!;
    const from = milliseconds(start) + delay * 1000;
    const to = milliseconds(end) + delay * 1000;
    if (!(to > Math.max(0, from))) continue;
    cues++;
    lines[at] = timestamp(from) + " --> " + timestamp(to) + settings;
    // An SRT counter on the line before the times reads as a WebVTT cue identifier.
    kept.push(lines.slice(Math.max(0, at - 1)).join("\n"));
  }
  if (!cues) return null;
  return (vtt ? "" : "WEBVTT\n\n") + kept.join("\n\n") + "\n";
}

/** ASS/SSA to WebVTT: the Dialogue lines and their times. Override tags stay: prepareCaptionCue reads \an and drops the rest. */
function assToVtt(text: string) {
  let format: string[] | null = null;
  let events = true;
  const cues: { start: number; end: number; text: string }[] = [];
  const time = (value = "") => {
    const match = /^(\d+):(\d{1,2}):(\d{1,2})[.,](\d{1,3})$/.exec(value.trim());
    return match ? ((Number(match[1]) * 60 + Number(match[2])) * 60 + Number(match[3])) * 1000 + Number(match[4].padEnd(3, "0")) : NaN;
  };
  for (const line of text.split("\n")) {
    const trimmed = line.trim();
    if (/^\[.*\]$/.test(trimmed)) { events = /^\[Events\]$/i.test(trimmed); format = null; continue; }
    if (!events) continue;
    if (/^Format:/i.test(trimmed)) { format = trimmed.slice(7).split(",").map((field) => field.trim().toLowerCase()); continue; }
    if (!/^Dialogue:/i.test(trimmed)) continue;
    const fields = format ?? ["layer", "start", "end", "style", "name", "marginl", "marginr", "marginv", "effect", "text"];
    const values = trimmed.slice(9).trim().split(",");
    const body = values.slice(Math.max(0, fields.indexOf("text"))).join(",").trim();
    const start = time(values[fields.indexOf("start")]), end = time(values[fields.indexOf("end")]);
    // Drawings (\p1…) are vector shapes, not words.
    if (!body || !(end > start) || /\{[^}]*\\p[1-9]/.test(body)) continue;
    cues.push({ start, end, text: body.replace(/&/g, "&amp;").replace(/</g, "&lt;") });
  }
  if (!cues.length) return null;
  cues.sort((a, b) => a.start - b.start);
  return "WEBVTT\n\n" + cues.map(({ start, end, text }) => `${timestamp(start)} --> ${timestamp(end)}\n${text}`).join("\n\n") + "\n";
}


/**
 * Whether subtitles start on by themselves, in the preferred caption language: always, or (foreign mode) only
 * when none of the audio tracks speaks the preferred audio language.
 */
export function captionAutoMode(saved?: Partial<CaptionPrefs>): CaptionAutoMode {
  const mode = saved?.automaticMode;
  return mode === "off" || mode === "always" || mode === "foreign" ? mode : saved?.automatic === true ? "always" : "off";
}

export function automaticCaptions(saved: Partial<CaptionPrefs> | undefined, audioLanguages: readonly (string | undefined)[]) {
  const mode = captionAutoMode(saved);
  if (mode === "always") return true;
  if (mode !== "foreign") return false;
  const prefs = cinemaCaptions(saved);
  const wanted = audioOrCaptionLanguage(prefs.audio === "original" ? prefs.language : prefs.audio);
  return !audioLanguages.some((language) => language && audioOrCaptionLanguage(language) === wanted);
}
