import { useEffect, useRef, type RefObject } from "react";
import { api } from "./api";
import { AUDIO_ENDPOINT_CHANGE } from "./interfaceMusic";

type ThemeMix = { local: boolean; source?: string | null; normalize?: boolean; surround?: boolean };
type Mixer = {
  context: AudioContext;
  gain: GainNode;
  route: AudioNode[];
};
type Analysis = { channels: number; gain: number; lead: number };
type SurroundChannels = 0 | 6 | 8;

const analysed = new Map<string, Promise<Analysis>>();
const audioLimit = 48 * 1024 * 1024;

function startMixer(audio: HTMLAudioElement, context: AudioContext): Mixer {
  const gain = context.createGain();
  context.createMediaElementSource(audio).connect(gain);
  gain.connect(context.destination);
  return { context, gain, route: [] };
}

export async function surroundChannels(destination: AudioDestinationNode): Promise<SurroundChannels> {
  if (destination.maxChannelCount < 6) return 0;
  const format = await api.audioEndpoints().catch(() => null);
  // Windows endpoint layouts differ even at the same channel count.
  if (destination.maxChannelCount >= 8 && format?.outputChannels === 8 && format.outputChannelMask === 0x63f) return 8;
  if (format?.outputChannels === 6 && (format.outputChannelMask === 0x3f || format.outputChannelMask === 0x60f)) return 6;
  return 0;
}

function routeMixer({ context, gain, route }: Mixer, channels: SurroundChannels, originalChannels: number) {
  const destination = context.destination;
  destination.channelCount = channels || Math.min(originalChannels, destination.maxChannelCount);
  destination.channelInterpretation = channels ? "discrete" : "speakers";
  gain.disconnect();
  route.splice(0).forEach((node) => node.disconnect());
  if (!channels) {
    gain.connect(destination);
    return;
  }
  const { output, nodes } = stereoSurround(context, gain, channels);
  route.push(...nodes);
  output.connect(destination);
}

export function stereoSurround(context: BaseAudioContext, input: AudioNode, channels: 6 | 8 = 8) {
  const stereoInput = context.createGain();
  stereoInput.channelCount = 2;
  stereoInput.channelCountMode = "explicit";
  const stereo = context.createChannelSplitter(2);
  const outputs = context.createChannelMerger(channels);
  const lowPass = context.createBiquadFilter();
  lowPass.type = "lowpass";
  lowPass.frequency.value = 112;
  // Andrea, 10 Dec: the bass under the subwoofer's crossover goes to the subwoofer and stays in the front pair as
  // in the original; the centre, rear and side copies are high-passed at the same 112 Hz, so the bass is not
  // copied onto every speaker, where it piled up and muddied the sound.
  const highPass = context.createBiquadFilter();
  highPass.type = "highpass";
  highPass.frequency.value = 112;
  const upper = context.createChannelSplitter(2);
  const nodes: AudioNode[] = [stereoInput, stereo, outputs, lowPass, highPass, upper];
  input.connect(stereoInput).connect(stereo);
  stereoInput.connect(highPass).connect(upper);
  stereo.connect(outputs, 0, 0);
  stereo.connect(outputs, 1, 1);
  const send = (from: 0 | 1, to: number, level: number, end: AudioNode = outputs, source: AudioNode = upper) => {
    const branch = context.createGain();
    branch.gain.value = level;
    nodes.push(branch);
    source.connect(branch, from);
    branch.connect(end, 0, to);
  };
  send(0, 2, .5);
  send(1, 2, .5);
  send(0, 0, .35, lowPass, stereo);
  send(1, 0, .35, lowPass, stereo);
  lowPass.connect(outputs, 0, 3);
  send(0, 4, channels === 6 ? .9 : .75);
  send(1, 5, channels === 6 ? .9 : .75);
  if (channels === 8) {
    send(0, 6, .9);
    send(1, 7, .9);
  }
  return { output: outputs, nodes };
}

async function analyse(context: BaseAudioContext, url: string): Promise<Analysis> {
  const response = await fetch(url);
  if (!response.ok || Number(response.headers.get("content-length")) > audioLimit || !response.body) {
    throw new Error("Audio analysis unavailable");
  }
  const chunks: Uint8Array[] = [];
  let size = 0;
  const reader = response.body.getReader();
  try {
    for (;;) {
      const { value, done } = await reader.read();
      if (done) break;
      size += value.length;
      if (size > audioLimit) { await reader.cancel(); throw new Error("Audio analysis limit"); }
      chunks.push(value);
    }
  } finally {
    reader.releaseLock();
  }
  const bytes = new Uint8Array(size);
  let offset = 0;
  for (const chunk of chunks) { bytes.set(chunk, offset); offset += chunk.length; }
  const decoded = await context.decodeAudioData(bytes.buffer);
  let squared = 0;
  let peak = 0;
  let count = 0;
  for (let channel = 0; channel < decoded.numberOfChannels; channel++) {
    const samples = decoded.getChannelData(channel);
    for (let i = 0; i < samples.length; i += 32) {
      const level = Math.abs(samples[i]);
      squared += level * level;
      peak = Math.max(peak, level);
      count++;
    }
  }
  const rms = Math.sqrt(squared / Math.max(count, 1));
  const factor = rms > .001 ? Math.max(.15, Math.min(3.2, .12 / rms, .83 / Math.max(peak, .001))) : 1;
  // The silence a track opens with: up to the first sample that can be heard (about -48 dB) on any channel.
  let first = decoded.length;
  for (let channel = 0; channel < decoded.numberOfChannels; channel++) {
    const samples = decoded.getChannelData(channel);
    for (let i = 0; i < first; i++) if (Math.abs(samples[i]) > .004) { first = i; break; }
  }
  const quiet = first / decoded.sampleRate - .03;
  const lead = quiet >= .2 && quiet < decoded.duration - 2 ? Math.round(quiet * 100) / 100 : 0;
  return { channels: decoded.numberOfChannels, gain: factor, lead };
}

// Andrea, 22 Dec: a theme that opens with silence starts where its sound starts. Measured once for each
// local track and kept, so the next time the theme starts there at once.
const LEADS = "aster.themeLead";
function savedLeads(): Record<string, number> {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(LEADS) ?? "{}");
    return saved && typeof saved === "object" && !Array.isArray(saved) ? saved as Record<string, number> : {};
  } catch { return {}; }
}
/** The seconds of silence this track is known to open with; 0 when none or not measured yet. */
export function knownThemeLead(track: string) {
  const lead = savedLeads()[track];
  return typeof lead === "number" && lead > 0 && lead < 600 ? lead : 0;
}
/** Measures it (offline, no audio device) and keeps it under the track's own path. */
export async function themeLead(url: string, track: string) {
  const { lead } = await audioAnalysis(new OfflineAudioContext(2, 1, 48000), url);
  try {
    const saved = savedLeads();
    if ((saved[track] ?? 0) !== lead) {
      const kept = Object.entries(saved).filter(([key]) => key !== track).slice(-399);
      localStorage.setItem(LEADS, JSON.stringify(Object.fromEntries(lead > 0 ? [...kept, [track, lead]] : kept)));
    }
  } catch { /* Full or unavailable: measured again next time. */ }
  return lead;
}

function audioAnalysis(context: BaseAudioContext, path: string) {
  const previous = analysed.get(path);
  if (previous) return previous;
  const work = analyse(context, path).catch((error) => {
    analysed.delete(path);
    throw error;
  });
  const oldest = analysed.keys().next().value;
  if (analysed.size >= 16 && oldest) analysed.delete(oldest);
  analysed.set(path, work);
  return work;
}

/**
 * Reads a local theme ahead of playback, so the player can attach it to the mixer the moment it
 * starts (while it is still fading in) instead of a second later, with a jump in level. Decodes
 * offline: no audio device is opened for it.
 */
export function prepareThemeAnalysis(path: string) {
  const offline = new OfflineAudioContext(2, 1, 48000);
  return audioAnalysis(offline, path).then(() => undefined);
}

export async function decodedChannelCount(context: AudioContext, url: string) {
  return (await audioAnalysis(context, url)).channels;
}

export function useLocalThemeMixer(audio: RefObject<HTMLAudioElement | null>, { local, source, normalize, surround }: ThemeMix) {
  const graph = useRef<Mixer | null>(null);
  const context = useRef<AudioContext | null>(null);
  useEffect(() => () => {
    const current = context.current;
    context.current = null;
    graph.current = null;
    if (current) void current.close().catch(() => {});
  }, []);
  useEffect(() => {
    const element = audio.current;
    if (!element || !local || !source) return;
    let cancelled = false;
    let revision = 0;
    const apply = async () => {
      if (element.paused || !graph.current && !normalize && !surround) return;
      const request = ++revision;
      const current = () => !cancelled && request === revision && !element.paused;
      try {
        const processing = context.current ?? (context.current = new AudioContext());
        const channels = surround ? await surroundChannels(processing.destination) : 0;
        if (!current() || (!graph.current && !normalize && !channels)) return;
        // Analyse the source before attaching it to WebAudio. If it cannot be
        // decoded, the browser keeps playing through its ordinary audio path.
        const details = await audioAnalysis(processing, source);
        if (!current()) return;
        const expansion = details.channels <= 2 ? channels : 0;
        if (!graph.current && !normalize && !expansion) return;
        if (processing.state !== "running") await processing.resume();
        if (!current() || processing.state !== "running") return;
        const mixer = graph.current ?? (graph.current = startMixer(element, processing));
        routeMixer(mixer, expansion, details.channels);
        mixer.gain.gain.setTargetAtTime(normalize ? details.gain : 1, processing.currentTime, .1);
      } catch {
        if (!current() || !graph.current) return;
        const mixer = graph.current;
        mixer.gain.disconnect();
        mixer.route.splice(0).forEach((node) => node.disconnect());
        mixer.gain.connect(mixer.context.destination);
        mixer.gain.gain.setTargetAtTime(1, mixer.context.currentTime, .1);
      }
    };
    const onPlay = () => { void apply(); };
    if (!element.paused) onPlay();
    element.addEventListener("play", onPlay);
    window.addEventListener(AUDIO_ENDPOINT_CHANGE, onPlay);
    navigator.mediaDevices?.addEventListener("devicechange", onPlay);
    return () => {
      cancelled = true;
      element.removeEventListener("play", onPlay);
      window.removeEventListener(AUDIO_ENDPOINT_CHANGE, onPlay);
      navigator.mediaDevices?.removeEventListener("devicechange", onPlay);
    };
  }, [audio, local, source, normalize, surround]);
}
