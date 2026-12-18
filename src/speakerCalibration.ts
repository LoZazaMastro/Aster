import { invoke } from "@tauri-apps/api/core";

export type SpeakerOutput = { endpointId: string; name: string; mask: number | null; levels: number[]; software: boolean };
export type SpeakerAdjustment = { endpointId: string; mask: number | null; channels: number; channel: number; level: number };
const changed = "aster-speaker-calibration";
const keyFor = (output: SpeakerOutput) => `aster.speakerLevels.${output.endpointId}.${output.mask ?? 0}.${output.levels.length}`;

function storedLevels(output: SpeakerOutput) {
  try {
    const values: unknown = JSON.parse(localStorage.getItem(keyFor(output)) ?? "null");
    if (Array.isArray(values) && values.length === output.levels.length &&
      values.every(value => Number.isInteger(value) && value >= 0 && value <= 100)) return values as number[];
  } catch { /* A new endpoint starts with unity gain. */ }
  return undefined;
}

export async function readSpeakerLevels(adjustment?: SpeakerAdjustment, software = false): Promise<SpeakerOutput> {
  const output = await invoke<SpeakerOutput>("speaker_levels", { adjustment: software ? undefined : adjustment });
  if (software && adjustment && (!output.software || output.endpointId !== adjustment.endpointId ||
    output.mask !== adjustment.mask || output.levels.length !== adjustment.channels)) throw Error("The audio device is no longer available");
  if (!output.software) return output;
  const levels = [...(storedLevels(output) ?? output.levels)];
  if (adjustment) {
    levels[adjustment.channel] = adjustment.level;
    localStorage.setItem(keyFor(output), JSON.stringify(levels));
    window.dispatchEvent(new Event(changed));
  }
  return { ...output, levels };
}

/** Reapply the same device calibration when a native player opens a new audio session. */
export function syncProviderSpeakerLevels() {
  let active = true;
  let reading = false;
  let repeat = false;
  const sync = async () => {
    if (!active) return;
    if (reading) { repeat = true; return; }
    try {
      if (!Object.keys(localStorage).some(key => key.startsWith("aster.speakerLevels."))) return;
      reading = true;
      const output = await readSpeakerLevels();
      const levels = storedLevels(output);
      if (!active || !output.software || !levels) return;
      await invoke("sync_provider_speaker_levels", { endpointId: output.endpointId, mask: output.mask, levels });
    } catch { /* A disconnected endpoint will be looked up again on the next pass. */ }
    finally {
      reading = false;
      if (repeat) { repeat = false; void sync(); }
    }
  };
  void sync();
  const timer = window.setInterval(sync, 4000);
  window.addEventListener(changed, sync);
  return () => {
    active = false;
    window.clearInterval(timer);
    window.removeEventListener(changed, sync);
  };
}

export function watchAsterWebviewAudio() {
  let active = true;
  let attempt = 0;
  let timer: number | undefined;
  let running = false;
  const recover = async () => {
    if (!active || document.hidden || running || attempt >= 6) return;
    attempt += 1;
    running = true;
    try {
      if (await invoke<boolean>("recover_aster_webview_audio")) attempt = 6;
    } catch { /* Audio continues through the current Windows session. */ }
    finally { running = false; }
    if (active && attempt < 6) timer = window.setTimeout(recover, 3000);
  };
  timer = window.setTimeout(recover, 1500);
  const resumed = () => {
    window.clearTimeout(timer);
    if (document.hidden) return;
    attempt = 0;
    timer = window.setTimeout(recover, 1500);
  };
  document.addEventListener("visibilitychange", resumed);
  return () => {
    active = false;
    window.clearTimeout(timer);
    document.removeEventListener("visibilitychange", resumed);
  };
}

/** Split after any surround processing so changing a gain affects exactly one output. */
export function connectSpeakerOutput(context: BaseAudioContext, source: AudioNode, destination: AudioNode,
  channels: number, output?: SpeakerOutput) {
  if (!output?.software) {
    source.connect(destination);
    return () => source.disconnect(destination);
  }
  const splitter = context.createChannelSplitter(channels);
  const merger = context.createChannelMerger(channels);
  const gains = Array.from({ length: channels }, (_, index) => {
    const gain = context.createGain();
    gain.gain.value = (output.levels[index] ?? 100) / 100;
    splitter.connect(gain, index);
    gain.connect(merger, 0, index);
    return gain;
  });
  source.connect(splitter);
  merger.connect(destination);
  const update = () => {
    const levels = storedLevels(output) ?? output.levels;
    gains.forEach((gain, index) => gain.gain.setTargetAtTime((levels[index] ?? 100) / 100, context.currentTime, .012));
  };
  window.addEventListener(changed, update);
  update();
  return () => {
    window.removeEventListener(changed, update);
    source.disconnect(splitter);
    splitter.disconnect();
    gains.forEach(gain => gain.disconnect());
    merger.disconnect();
  };
}
