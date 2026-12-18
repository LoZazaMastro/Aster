import { invoke } from "@tauri-apps/api/core";

type Source = { jobId?: string; url?: string };
export type CinemaEncoder = "hardware-av1" | "hardware-avc" | "software-avc" | "compatibility";
type CinemaHdr = "smpte2084" | "arib-std-b67";
type ConversionInput = Source & { start: number; audioTrack?: number; copyVideo: boolean; copyAudio: boolean; encoder?: CinemaEncoder; hdr?: CinemaHdr };
export type CinemaAudioTrack = { language: string; title: string; codec?: string; layout?: string; default: boolean };
export type CinemaSubtitleTrack = { ordinal: number; bitmap?: boolean; format?: string | null; language: string; title: string };
export type CinemaSourceTracks = { audio: CinemaAudioTrack[]; subtitles: CinemaSubtitleTrack[]; duration?: number | null; hdr?: CinemaHdr | null };
export const probeCinemaTracks = (input: Source) => invoke<CinemaSourceTracks | CinemaAudioTrack[]>("cinema_probe_audio", input);
export const extractCinemaSubtitle = (input: Source, ordinal: number) => invoke<string>("cinema_extract_subtitle", { ...input, ordinal });
export type BitmapFrame = { at: number; image: { png: string; x: number; y: number; width: number; height: number } | null };
export const bitmapSubtitles = (input: Source, ordinal: number, start: number) =>
  invoke<BitmapFrame[]>("cinema_bitmap_subtitles", { ...input, ordinal, start });
type Conversion = { id: number; mime: string };

function waitFor(target: EventTarget, event: string, signal: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    const finish = (error?: Error) => {
      target.removeEventListener(event, complete);
      target.removeEventListener("error", broken);
      signal.removeEventListener("abort", cancelled);
      if (error) reject(error);
      else resolve();
    };
    const complete = () => finish();
    const broken = () => finish(new Error("Could not decode the converted stream"));
    const cancelled = () => finish(new DOMException("Playback ended", "AbortError"));
    if (signal.aborted) { cancelled(); return; }
    target.addEventListener(event, complete, { once: true });
    target.addEventListener("error", broken, { once: true });
    signal.addEventListener("abort", cancelled, { once: true });
  });
}

function waitForBufferProgress(signal: AbortSignal): Promise<void> {
  return new Promise((resolve) => {
    const complete = () => {
      window.clearTimeout(timeout);
      signal.removeEventListener("abort", complete);
      resolve();
    };
    const timeout = window.setTimeout(complete, 350);
    signal.addEventListener("abort", complete, { once: true });
    if (signal.aborted) complete();
  });
}

export function supportsCinemaConversion(source: string | undefined, jobId?: string): boolean {
  if (typeof MediaSource !== "function") return false;
  if (jobId) return true;
  if (!source) return false;
  if (/^https:\/\//i.test(source)) return !/\.(?:m3u8|mpd)(?:[?#]|$)/i.test(source);
  return /^(?:asset:\/\/localhost\/|http:\/\/asset\.localhost\/)/i.test(source);
}

export function playCinemaConversion(video: HTMLVideoElement, input: ConversionInput, onFailure: (code?: string) => void, onFinish: (duration: number) => void): () => void {
  const controller = new AbortController();
  const { signal } = controller;
  let conversion: number | undefined;
  let objectUrl: string | undefined;
  const stop = () => {
    if (conversion == null) return;
    const id = conversion;
    conversion = undefined;
    void invoke("cinema_transcode_stop", { id }).catch(() => {});
  };
  void (async () => {
    try {
      conversion = await invoke<number>("cinema_transcode_reserve");
      if (signal.aborted) return;
      const { id, mime } = await invoke<Conversion>("cinema_transcode_start", { ...input, ticket: conversion });
      if (signal.aborted) return;
      if (!MediaSource.isTypeSupported(mime)) throw new Error("Unsupported converted format");

      const source = new MediaSource();
      objectUrl = URL.createObjectURL(source);
      const opened = waitFor(source, "sourceopen", signal);
      video.src = objectUrl;
      await opened;
      const buffer = source.addSourceBuffer(mime);
      while (!signal.aborted) {
        const range = buffer.buffered;
        const at = video.currentTime;
        if (range.length && at - range.start(0) > 45) {
          buffer.remove(range.start(0), at - 20);
          await waitFor(buffer, "updateend", signal);
        }
        if (range.length && range.end(range.length - 1) - at > 30) {
          await waitForBufferProgress(signal);
          continue;
        }
        const bytes = await invoke<ArrayBuffer>("cinema_transcode_read", { id });
        if (signal.aborted) break;
        if (bytes.byteLength === 0) {
          source.endOfStream();
          if (Number.isFinite(source.duration) && source.duration > 0) onFinish(source.duration);
          break;
        }
        buffer.appendBuffer(bytes);
        await waitFor(buffer, "updateend", signal);
      }
    } catch (error) {
      if (!signal.aborted) onFailure(typeof error === "string" && /^cinema-transcode-[a-z-]+$/.test(error) ? error : undefined);
    } finally {
      stop();
    }
  })();

  return () => {
    controller.abort();
    stop();
    if (objectUrl) {
      if (video.getAttribute("src") === objectUrl) {
        video.removeAttribute("src");
        video.load();
      }
      URL.revokeObjectURL(objectUrl);
    }
  };
}
