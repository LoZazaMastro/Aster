import { useEffect, useRef, type RefObject } from "react";
import { api, isTauri } from "./api";
import { AUDIO_ENDPOINT_CHANGE } from "./interfaceMusic";
import { decodedChannelCount, stereoSurround } from "./themeMix";

type OutputGraph = {
  context: AudioContext;
  media?: MediaElementAudioSourceNode;
  nodes: AudioNode[];
  appliedChannels?: number;
  appliedSurround?: boolean;
};

// Windows order is FL, FR, FC, LFE, rear L/R, side L/R. A wide 7.1 mask has
// the same channel count but different positions, so it stays in passthrough.
const standard71 = 0x63f;

let lastGraph: OutputGraph | null = null;
let lastEndpoint = "endpoint=unread";

/**
 * The soundtrack's output as it is now, for the log: once the player is routed through the
 * mixer it is heard only while the context runs, though the player itself keeps «playing».
 */
export function interfaceMixerState() {
  const graph = lastGraph;
  if (!graph) return `mixer=none ${lastEndpoint}`;
  const out = graph.context.destination;
  return `mixer=${graph.media ? "routed" : "idle"} context=${graph.context.state} out=${out.channelCount}/${out.maxChannelCount}` +
    ` surround=${graph.appliedSurround ?? "unset"} ${lastEndpoint}`;
}

/** Whether the soundtrack's mixer exists and is not running: a routed player is silent then. */
export function interfaceMixerHalted() {
  const state = lastGraph?.context.state as string | undefined;
  return !!state && state !== "running" && state !== "closed";
}

/** Andrea, 11 Dec (E80): asks the soundtrack's mixer to run again; no key or click is needed for it. */
export function resumeInterfaceMixer() {
  if (interfaceMixerHalted()) void lastGraph?.context.resume().catch(() => {});
}

function route(graph: OutputGraph, sourceChannels: number, surround: boolean) {
  const { context, media, nodes } = graph;
  if (!media) return;
  const out = context.destination;
  const channels = surround ? 8 : Math.max(1, Math.min(sourceChannels, out.maxChannelCount));
  if (graph.appliedChannels === channels && graph.appliedSurround === surround) return;
  media.disconnect();
  nodes.splice(0).forEach((node) => node.disconnect());
  out.channelCount = channels;
  out.channelInterpretation = surround ? "discrete" : "speakers";
  if (surround) {
    const mixed = stereoSurround(context, media);
    nodes.push(...mixed.nodes);
    mixed.output.connect(out);
  } else media.connect(out);
  graph.appliedChannels = channels;
  graph.appliedSurround = surround;
  api.log("info", `interface music mixer: routed ${interfaceMixerState()}`);
}

export function useInterfaceMusicMixer(audio: RefObject<HTMLAudioElement | null>, source: string | undefined,
  builtin: boolean, surround: boolean) {
  const graph = useRef<OutputGraph | null>(null);
  useEffect(() => () => {
    const current = graph.current;
    graph.current = null;
    if (lastGraph === current) lastGraph = null;
    if (current) void current.context.close().catch(() => {});
  }, []);
  useEffect(() => {
    const player = audio.current;
    if (!player || !source) return;
    let active = true;
    let epoch = 0;
    let channels = builtin ? 2 : undefined;
    let audioFormat: Promise<number | undefined> | undefined;
    let listener: AudioContext | undefined;
    const watch = (context: AudioContext) => {
      if (context === listener) return;
      listener = context;
      context.addEventListener("sinkchange", refresh);
      context.addEventListener("statechange", changedState);
    };
    const activate = async () => {
      if (!active || player.paused) return;
      const request = ++epoch;
      let current = graph.current;
      try {
        const format = !surround || !isTauri ? null : await api.audioEndpoints().catch(() => null);
        if (surround && isTauri) {
          const endpoint = format ? `endpoint=${format.outputChannels}ch/0x${(format.outputChannelMask ?? 0).toString(16)}` : "endpoint=unreadable";
          if (endpoint !== lastEndpoint) {
            lastEndpoint = endpoint;
            api.log("info", `interface music mixer: output ${endpoint}`);
          }
        }
        if (!active || request !== epoch || player.paused) return;
        const validOutput = !isTauri || format?.outputChannels === 8 && format.outputChannelMask === standard71;
        if (!current && (!surround || !validOutput)) return;
        current ??= graph.current ?? (graph.current = { context: new AudioContext(), nodes: [] });
        lastGraph = current;
        watch(current.context);
        const context = current.context;
        const supported = surround && validOutput && context.destination.maxChannelCount >= 8;
        if (!current.media && !supported) return;
        if (supported && channels === undefined) {
          audioFormat ??= decodedChannelCount(context, source).catch(() => undefined);
          channels = await audioFormat;
        }
        if (!active || request !== epoch || player.paused) return;
        const expandStereo = supported && channels !== undefined && channels <= 2;
        if (!current.media) {
          if (!expandStereo) return;
          if (context.state !== "running") {
            void context.resume().catch(() => {});
            return; // HTMLAudio keeps playing while the browser waits for a gesture.
          }
          current.media = context.createMediaElementSource(player);
          current.media.connect(context.destination);
        }
        route(current, channels ?? Math.max(2, context.destination.maxChannelCount), expandStereo);
      } catch (error) {
        api.log("warn", `interface music mixer: routing failed (${error instanceof Error ? error.name : "error"}) ${interfaceMixerState()}`);
        if (current?.media) {
          current.media.disconnect();
          current.nodes.splice(0).forEach((node) => node.disconnect());
          current.media.connect(current.context.destination);
          current.appliedChannels = undefined;
          current.appliedSurround = undefined;
        }
      }
    };
    // Chromium also reports "interrupted" (the output was taken away), which the DOM types lack.
    const halted = () => !!listener && (listener.state as string) !== "running" && listener.state !== "closed";
    const refresh = () => {
      if (!player.paused && halted()) void listener?.resume().catch(() => {});
      void activate();
    };
    const changedState = () => {
      // A routed player is silent while its context is not running, yet it never pauses: this
      // line is what tells that silence apart from a pause.
      api.log(halted() && !player.paused ? "warn" : "info",
        `interface music mixer: context ${listener?.state} playing=${!player.paused} hidden=${document.hidden} focus=${document.hasFocus()} ${interfaceMixerState()}`);
      if (listener?.state === "running" || !document.hidden && halted()) refresh();
    };
    const unlock = () => { if (halted()) void listener?.resume().catch(() => {}); };
    player.addEventListener("playing", refresh);
    window.addEventListener("focus", refresh);
    document.addEventListener("visibilitychange", refresh);
    window.addEventListener(AUDIO_ENDPOINT_CHANGE, refresh);
    navigator.mediaDevices?.addEventListener("devicechange", refresh);
    window.addEventListener("pointerdown", unlock);
    window.addEventListener("keydown", unlock);
    // Andrea, 10 Dec (E69): an emulator took the audio output and the context stayed suspended after it
    // closed. Windows does not always hand the focus back and the pad sends no key, so none of the events
    // above came: keep trying while the music is meant to be playing.
    const retry = window.setInterval(() => { if (!document.hidden && !player.paused && halted()) refresh(); }, 2000);
    refresh();
    return () => {
      active = false;
      window.clearInterval(retry);
      player.removeEventListener("playing", refresh);
      window.removeEventListener("focus", refresh);
      document.removeEventListener("visibilitychange", refresh);
      window.removeEventListener(AUDIO_ENDPOINT_CHANGE, refresh);
      navigator.mediaDevices?.removeEventListener("devicechange", refresh);
      window.removeEventListener("pointerdown", unlock);
      window.removeEventListener("keydown", unlock);
      listener?.removeEventListener("statechange", changedState);
      listener?.removeEventListener("sinkchange", refresh);
    };
  }, [audio, builtin, source, surround]);
}
