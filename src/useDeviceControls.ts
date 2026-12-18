import { useEffect, useRef, useState } from "react";
import { api } from "./api";
import { errorText } from "./i18n";
import { AUDIO_ENDPOINT_CHANGE } from "./interfaceMusic";
import { toast } from "./store";
import type { AudioDeviceKind, AudioEndpoints, Quick } from "./types";

type Channel = "volume" | "microphone" | "brightness";
type EndpointLevel = { level: number; id?: string };

/** Keep one in-flight write and the most recent adjustment while a direction is held. */
function useLatest<T>(send: (value: T) => Promise<void>) {
  const busy = useRef(false);
  const next = useRef<T | null>(null);
  const enqueue = (value: T) => {
    next.current = value;
    if (busy.current) return;
    busy.current = true;
    void (async () => {
      while (next.current !== null) {
        const value = next.current;
        next.current = null;
        await send(value).catch((error) => toast(errorText(error), "warn"));
      }
      busy.current = false;
    })();
  };
  return { enqueue, busy };
}

/** The last reading, so the panel opens with its volume and brightness already in place. */
let lastQuick: Quick | null = null;

/** Follow the document that owns the panel, including the in-game popup. Ignore late replies
 * after refocusing, changing page, or retrying a stalled read. Hardware keys also change levels. */
export function pollDeviceStatus(host: Document, read: (current: () => boolean) => Promise<void>) {
  let generation = 0;
  let pendingSince: number | undefined;
  const invalidate = () => { generation++; pendingSince = undefined; };
  const refresh = () => {
    if (host.hidden) { invalidate(); return; }
    const now = performance.now();
    if (pendingSince !== undefined && now - pendingSince < 6000) return;
    pendingSince = now;
    const request = ++generation;
    void read(() => generation === request && !host.hidden).catch(() => {}).finally(() => {
      if (request === generation) pendingSince = undefined;
    });
  };
  const view = host.defaultView;
  const timer = window.setInterval(refresh, 4000);
  view?.addEventListener("blur", invalidate);
  view?.addEventListener("focus", refresh);
  host.addEventListener("visibilitychange", refresh);
  refresh();
  return () => {
    invalidate();
    window.clearInterval(timer);
    view?.removeEventListener("blur", invalidate);
    view?.removeEventListener("focus", refresh);
    host.removeEventListener("visibilitychange", refresh);
  };
}

export function useDeviceControls(active = true, includeAudio = true, host = document) {
  const [quick, setQuickState] = useState<Quick | null>(lastQuick);
  const setQuick: typeof setQuickState = (update) => setQuickState((current) => {
    const next = typeof update === "function" ? update(current) : update;
    if (next) lastQuick = next;
    if (current && next && current.volume === next.volume && current.muted === next.muted
      && current.brightness === next.brightness && current.wifi?.connected === next.wifi?.connected
      && current.wifi?.name === next.wifi?.name && current.wifi?.signal === next.wifi?.signal) return current;
    return next;
  });
  const [audio, setAudio] = useState<AudioEndpoints | null>(null);
  const changingAudio = useRef(false);
  const audioRevision = useRef(0);
  const brightnessRevision = useRef(0);
  const brightnessTarget = useRef<number | null>(null);
  const volumeChange = useLatest(({ level, id }: EndpointLevel) => api.setVolume(level, id));
  const microphoneChange = useLatest(({ level, id }: EndpointLevel) => api.setMicrophoneVolume(level, id));
  const brightnessChange = useLatest(async (level: number) => {
    const confirmed = await api.setBrightness(level);
    setQuick((current) => current && { ...current, brightness: confirmed });
  });

  useEffect(() => {
    if (!active) return;
    const audioBusy = () => changingAudio.current || volumeChange.busy.current || microphoneChange.busy.current;
    return pollDeviceStatus(host, async (current) => {
      if (audioBusy()) return;
      const audioReading = audioRevision.current;
      const brightnessReading = brightnessRevision.current;
      const adjustingBrightness = brightnessChange.busy.current;
      const value = await api.quickStatus();
      if (!current() || audioReading !== audioRevision.current || audioBusy()) return;
      const brightnessIsCurrent = !adjustingBrightness && brightnessReading === brightnessRevision.current && !brightnessChange.busy.current;
      setQuick((previous) => brightnessIsCurrent ? value : { ...value, brightness: previous?.brightness });
    });
  }, [active, host, brightnessChange.busy, microphoneChange.busy, volumeChange.busy]);

  useEffect(() => {
    if (!active || !includeAudio) return;
    const audioBusy = () => changingAudio.current || volumeChange.busy.current || microphoneChange.busy.current;
    return pollDeviceStatus(host, async (current) => {
      if (audioBusy()) return;
      const revision = audioRevision.current;
      const value = await api.audioEndpoints();
      if (!current() || revision !== audioRevision.current || audioBusy()) return;
      // The IPC snapshot includes the ordered lists of devices and spatial formats.
      setAudio((previous) => previous && JSON.stringify(previous) === JSON.stringify(value) ? previous : value);
    });
  }, [active, host, includeAudio, microphoneChange.busy, volumeChange.busy]);

  const setLevel = (channel: Channel, requested: number, relative = false) => {
    const current = channel === "brightness"
      ? brightnessChange.busy.current ? brightnessTarget.current : quick?.brightness
      : channel === "volume" ? quick?.volume : audio?.microphone;
    if (current == null) return;
    const level = Math.min(100, Math.max(0, relative ? current + requested : requested));
    if (level === current) return;
    if (channel === "brightness") {
      brightnessTarget.current = level;
      brightnessRevision.current++;
      brightnessChange.enqueue(level);
      return;
    }
    if (changingAudio.current) return;
    audioRevision.current++;
    if (channel === "volume") {
      setQuick((value) => value && { ...value, volume: level, muted: level === 0 });
      volumeChange.enqueue({ level, id: audio?.currentOutput ?? undefined });
    } else {
      setAudio((value) => value && { ...value, microphone: level });
      microphoneChange.enqueue({ level, id: audio?.currentInput ?? undefined });
    }
  };

  const selectAudio = (kind: AudioDeviceKind, id: string) => {
    if (changingAudio.current || id === (kind === "output" ? audio?.currentOutput : audio?.currentInput)) return;
    audioRevision.current++;
    changingAudio.current = true;
    void api.setAudioEndpoint(kind, id).then(async (value) => {
      setAudio(value);
      if (kind === "output") window.dispatchEvent(new Event(AUDIO_ENDPOINT_CHANGE));
      const brightnessReading = brightnessRevision.current;
      const status = await api.quickStatus();
      const brightnessIsCurrent = brightnessReading === brightnessRevision.current && !brightnessChange.busy.current;
      setQuick((current) => brightnessIsCurrent ? status : { ...status, brightness: current?.brightness });
    }).catch((error) => toast(errorText(error), "warn")).finally(() => { changingAudio.current = false; });
  };

  const selectSpatialAudio = (format: string) => {
    const endpoint = audio?.currentOutput;
    const spatial = audio?.spatial;
    if (changingAudio.current || !endpoint || !spatial || spatial.selected === format
      || !spatial.options.some(({ id }) => id === format)) return;
    audioRevision.current++;
    changingAudio.current = true;
    void api.setSpatialAudio(endpoint, spatial.selected, format).then((confirmed) => {
      setAudio((current) => current?.currentOutput === endpoint ? { ...current, spatial: confirmed } : current);
    }).catch(async (error) => {
      toast(errorText(error), "warn");
      try { setAudio(await api.audioEndpoints()); } catch { /* The output may be changing. */ }
    }).finally(() => { changingAudio.current = false; });
  };

  return { quick, audio, setLevel, selectAudio, selectSpatialAudio };
}
