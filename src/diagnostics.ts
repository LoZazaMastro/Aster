import { invoke } from "./asterApi";

const CODECS = {
  h264: 'video/mp4; codecs="avc1.42E01E"',
  hevc: 'video/mp4; codecs="hvc1.1.6.L93.B0"',
  av1: 'video/mp4; codecs="av01.0.08M.08"',
  vp8: 'video/webm; codecs="vp8"',
  aac: 'audio/mp4; codecs="mp4a.40.2"',
  ac3: 'audio/mp4; codecs="ac-3"',
  eac3: 'audio/mp4; codecs="ec-3"',
  dts: 'audio/mp4; codecs="dtsc"',
};

function connectedGamepads() {
  try { return Array.from(navigator.getGamepads?.() ?? []); }
  catch { return []; }
}

function diagnosticCapabilities() {
  const video = document.createElement("video");
  const controllers = connectedGamepads().flatMap((pad) => pad?.connected ? [{
    standardMapping: pad.mapping === "standard",
    buttons: Math.min(pad.buttons.length, 255),
    axes: Math.min(pad.axes.length, 255),
  }] : []).slice(0, 8);
  const declaredCodecSupport = Object.fromEntries(
    Object.entries(CODECS).map(([name, type]) => [name, video.canPlayType(type) !== ""]),
  );
  return { viewportWidth: window.innerWidth, viewportHeight: window.innerHeight, controllers, declaredCodecSupport };
}

export function exportAsterDiagnostics(destination: string) {
  return invoke<string>("export_aster_diagnostics", {
    destination,
    client: diagnosticCapabilities(),
  });
}
