import { api, isTauri } from "../api";
import type { AudioEndpoints } from "../types";
import { connectSpeakerOutput, readSpeakerLevels } from "../speakerCalibration";

export type Layout = 2 | 6 | 8;
export type TestSound = "Tone" | "Pulse" | "Chime";
/** The one test failure the panel shows as it is; it carries `code: "audio.layout_unsupported"`. */
export const LAYOUT_UNSUPPORTED = "The current device cannot output this speaker layout";

export const SPEAKERS: Record<Layout, string[]> = {
  2: ["Front left", "Front right"],
  6: ["Front left", "Front right", "Center", "Subwoofer", "Surround left", "Surround right"],
  8: ["Front left", "Front right", "Center", "Subwoofer", "Rear left", "Rear right", "Surround left", "Surround right"],
};

let context: AudioContext | undefined;
let contextFormat: string | undefined;
let bus: ChannelMergerNode | undefined;
let master: GainNode | undefined;
let disconnectOutput: (() => void) | undefined;
const voices = new Set<OscillatorNode>();
let generation = 0;
let frame = 0;
let activity: ((channel: number | null, running: boolean) => void) | undefined;

type OutputFormat = Pick<AudioEndpoints, "outputChannels" | "outputChannelMask" | "currentOutput">;

function supportedOutput(maxChannels: number, format: OutputFormat | null | undefined): Layout | 0 {
  // Without native endpoints (the browser preview), use only standard Web Audio channel counts.
  if (format === undefined && (maxChannels === 6 || maxChannels === 8)) return maxChannels;
  if (maxChannels >= 8 && format?.outputChannels === 8 && format.outputChannelMask === 0x63f) return 8;
  if (maxChannels >= 6 && format?.outputChannels === 6 &&
      (format.outputChannelMask === 0x3f || format.outputChannelMask === 0x60f)) return 6;
  return maxChannels >= 2 && (format?.outputChannels ?? 2) >= 2 ? 2 : 0;
}

export function stopSpeakerTest() {
  generation++;
  window.cancelAnimationFrame(frame);
  frame = 0;
  bus?.disconnect();
  for (const voice of voices) {
    voice.stop();
    voice.disconnect();
  }
  voices.clear();
  bus = undefined;
  disconnectOutput?.();
  disconnectOutput = undefined;
  master?.disconnect();
  master = undefined;
  const notify = activity;
  activity = undefined;
  notify?.(null, false);
}

export function setSpeakerTestVolume(volume: number) {
  if (master && context) master.gain.setTargetAtTime(Math.max(0, Math.min(100, volume)) / 100, context.currentTime, .016);
}

export async function playSpeakerTest(layout: Layout, channels: number[], volume: number, sound: TestSound,
  onActivity?: (channel: number | null, running: boolean) => void) {
  stopSpeakerTest();
  const request = generation;
  const [format, calibration] = await Promise.all([
    isTauri ? api.audioEndpoints().catch(() => null) : undefined,
    isTauri ? readSpeakerLevels().catch(() => undefined) : undefined,
  ]);
  if (request !== generation) return false;
  const formatKey = `${format?.currentOutput ?? ""}:${format?.outputChannels ?? ""}:${format?.outputChannelMask ?? ""}`;
  if (context && contextFormat !== formatKey) {
    void context.close().catch(() => {});
    context = undefined;
  }
  contextFormat = formatKey;
  const audio = (context ??= new AudioContext());
  await audio.resume();
  if (request !== generation) return false;

  const output = audio.destination;
  const outputChannels = supportedOutput(output.maxChannelCount, format);
  if (outputChannels < layout) throw Object.assign(Error(LAYOUT_UNSUPPORTED), { code: "audio.layout_unsupported" });
  // Keep the speaker stream on the device's supported surround format, even for a stereo test.
  // On HDMI this also avoids switching formats when the test layout changes.
  if (output.channelCount !== outputChannels) output.channelCount = outputChannels;
  output.channelInterpretation = "discrete";
  const merger = audio.createChannelMerger(outputChannels);
  bus = merger;
  merger.channelInterpretation = "discrete";
  const gain = audio.createGain();
  gain.channelCount = outputChannels;
  gain.channelCountMode = "explicit";
  gain.channelInterpretation = "discrete";
  gain.gain.value = Math.max(0, Math.min(100, volume)) / 100;
  merger.connect(gain);
  disconnectOutput = connectSpeakerOutput(audio, gain, output, outputChannels,
    format?.currentOutput === calibration?.endpointId ? calibration : undefined);
  master = gain;

  const notes = sound === "Tone" ? [523] : sound === "Pulse" ? [392, 392] : [523, 659, 784];
  const length = sound === "Tone" ? .65 : .16;
  let start = audio.currentTime + Math.max(.12, (audio.baseLatency || 0) * 2);
  const interval = .9;
  const activeLength = length + (notes.length - 1) * .2;
  activity = onActivity;
  activity?.(null, true);
  let previous: number | null = null;
  const follow = () => {
    if (request !== generation) return;
    const elapsed = audio.currentTime - start;
    const index = Math.floor(elapsed / interval);
    const channel = elapsed >= 0 && elapsed - index * interval < activeLength ? channels[index] ?? null : null;
    if (channel !== previous) {
      previous = channel;
      activity?.(channel, true);
    }
    frame = window.requestAnimationFrame(follow);
  };
  if (activity) frame = window.requestAnimationFrame(follow);
  const schedule = () => channels.forEach((channel, index) => {
    // In the room’s 5.1 arrangement, the surround pair occupies the rear positions.
    // Their indices stay 4/5 in both a six-channel stream and the standard 7.1 format.
    notes.forEach((frequency, step) => {
      const voice = audio.createOscillator();
      const envelope = audio.createGain();
      const at = start + index * interval + step * .2;
      const amplitude = .6;
      voice.type = sound === "Pulse" ? "triangle" : "sine";
      voice.frequency.value = channel === 3 ? 66 : frequency;
      envelope.gain.setValueAtTime(0, at);
      envelope.gain.linearRampToValueAtTime(amplitude, at + .018);
      envelope.gain.setValueAtTime(amplitude, at + length - .045);
      envelope.gain.linearRampToValueAtTime(0, at + length);
      voice.connect(envelope).connect(merger, 0, channel);
      voices.add(voice);
      voice.start(at);
      voice.stop(at + length + .01);
      voice.onended = () => {
        voices.delete(voice);
        voice.disconnect();
        envelope.disconnect();
        if (index === channels.length - 1 && step === notes.length - 1 && request === generation) {
          if (channels.length === 1) { stopSpeakerTest(); return; }
          start = Math.max(start + interval * channels.length, audio.currentTime + .02);
          schedule();
        }
      };
    });
  });
  schedule();
  return true;
}
