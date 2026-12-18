import type { SpeakerOutput } from "./speakerCalibration";

/** Brief confirmation on the physical channel whose setting just changed. */
export function createSpeakerLevelPreview() {
  let context: AudioContext | undefined;
  let device = "";
  let revision = 0;
  let sounding: { voice: OscillatorNode; gain: GainNode } | undefined;

  function quiet() {
    if (!sounding || !context) return;
    const { voice, gain } = sounding;
    const now = context.currentTime;
    gain.gain.cancelAndHoldAtTime(now);
    gain.gain.linearRampToValueAtTime(0, now + .008);
    voice.stop(now + .01);
    sounding = undefined;
  }

  function stop() {
    ++revision;
    quiet();
    const previous = context;
    context = undefined;
    device = "";
    if (previous) void previous.close().catch(() => {});
  }

  async function play(output: SpeakerOutput, channel: number) {
    const count = output.levels.length;
    if (channel < 0 || channel >= count) return false;
    const key = JSON.stringify([output.endpointId, output.mask, count]);
    if (key !== device) stop();
    device = key;
    const id = ++revision;
    const audio = context ??= new AudioContext();
    if (audio.destination.maxChannelCount < count) return false;
    if (audio.state !== "running") await audio.resume();
    if (id !== revision) return false;
    quiet();

    // Windows applies endpoint hardware gain downstream. Software-only calibration
    // is applied here once because this short signal bypasses the music player.
    const amplitude = .6 * (output.software ? output.levels[channel] / 100 : 1);
    if (amplitude <= 0) return true;
    const destination = audio.destination;
    destination.channelCount = count;
    destination.channelInterpretation = "discrete";
    const bus = audio.createChannelMerger(count);
    bus.channelInterpretation = "discrete";
    const voice = audio.createOscillator();
    const gain = audio.createGain();
    const now = audio.currentTime;
    const mask = output.mask ?? 0;
    let subwoofer = -1;
    if (mask & 8) subwoofer = [1, 2, 4].filter(bit => mask & bit).length;
    const pitch = Math.max(0, Math.min(100, output.levels[channel])) / 100;
    voice.frequency.value = (channel === subwoofer ? 40 : 330) * 2 ** pitch;
    gain.gain.setValueAtTime(0, now);
    gain.gain.linearRampToValueAtTime(amplitude, now + .014);
    gain.gain.setValueAtTime(amplitude, now + .11);
    gain.gain.linearRampToValueAtTime(0, now + .15);
    voice.connect(gain).connect(bus, 0, channel);
    bus.connect(destination);
    sounding = { voice, gain };
    voice.onended = () => {
      if (sounding?.voice === voice) sounding = undefined;
      voice.disconnect();
      gain.disconnect();
      bus.disconnect();
    };
    voice.start(now);
    voice.stop(now + .16);
    return true;
  }
  return { play, stop };
}
