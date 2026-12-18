// Pretend mpv for `npm run dev` in a browser (see cinemaMpv.ts). Plays nothing: a still picture under the
// transparent page, a clock, tracks in two languages and the properties the player observes.
const mode = localStorage.getItem("aster.mockCinemaPlayer");
type Listener = (event: { name: string; data: unknown }) => void;
let observers: Listener[] = [];
let events: ((event: { event: string; reason?: string }) => void)[] = [];
let timers: number[] = [];
let picture: HTMLElement | null = null;
const state = { pause: false, time: 0, duration: 2 * 3600 + 21 * 60 + 27, volume: 100, aid: 1, sid: 0 as number | "no", start: 0 };
const tracks = () => [
  { id: 1, type: "video", codec: "hevc", selected: true },
  { id: 1, type: "audio", lang: "eng", title: "English", codec: "eac3", "demux-channel-count": 6, selected: state.aid === 1 },
  { id: 2, type: "audio", lang: "ita", codec: "ac3", "demux-channel-count": 6, selected: state.aid === 2 },
  { id: 1, type: "sub", lang: "ita", codec: "subrip", selected: state.sid === 1 },
  { id: 2, type: "sub", lang: "ita", title: "Forced", codec: "subrip", forced: true, selected: state.sid === 2 },
  { id: 3, type: "sub", lang: "eng", codec: "hdmv_pgs_subtitle", selected: state.sid === 3 },
];
const emit = (name: string, data: unknown) => observers.forEach((listener) => listener({ name, data }));
const later = (ms: number, run: () => void) => { timers.push(window.setTimeout(run, ms)); };

export async function init(config?: { initialOptions?: Record<string, string> }) {
  Object.assign(options, config?.initialOptions ?? {});
  picture = document.createElement("div");
  picture.style.cssText = "position:fixed;inset:0;z-index:-1;background:#000 url(/qa-harness/img/cinema-bg.jpg) center/contain no-repeat";
  document.body.prepend(picture);
  return "mock";
}
export async function destroy() {
  timers.forEach((id) => { window.clearTimeout(id); window.clearInterval(id); });
  timers = []; observers = []; events = [];
  picture?.remove();
  picture = null;
}
export async function observeProperties(_properties: unknown, listener: Listener) {
  observers.push(listener);
  emit("pause", state.pause); emit("volume", state.volume); emit("paused-for-cache", true); emit("vo-configured", true);
  return () => { observers = observers.filter((entry) => entry !== listener); };
}
export async function listenEvents(listener: (event: { event: string }) => void) {
  events.push(listener as never);
  return () => { events = events.filter((entry) => entry !== listener); };
}
export async function setProperty(name: string, value: string | number | boolean) {
  options[name] = typeof value === "boolean" ? (value ? "yes" : "no") : String(value);
  if (name === "pause") { state.pause = !!value; emit("pause", state.pause); }
  else if (name === "start") state.start = Number(value) || 0;
  else if (name === "aid") { state.aid = Number(value); emit("track-list", tracks()); }
  else if (name === "sid") { state.sid = value === "no" ? "no" : Number(value); emit("track-list", tracks()); }
  else if (name === "volume") { state.volume = Number(value); emit("volume", state.volume); }
}
// What a Windows mpv reports with the options Aster passes (cinemaEngine.ts), for the diagnostic line in the log.
const options: Record<string, string> = {};
export async function getProperty(name: string) {
  const fixed: Record<string, string> = { "current-vo": "gpu-next", "current-gpu-context": "d3d11", "hwdec-current": "d3d11va",
    "video-out-params/w": "1920", "vid": "1", "vo-configured": "yes",
    "display-fps": "60.000000", "estimated-display-fps": "59.940000", "container-fps": "23.976024", "estimated-vf-fps": "23.976024",
    "current-ao": "wasapi", "audio-device": "auto", "audio-params/format": "floatp", "audio-out-params/format": "s32",
    "audio-out-params/samplerate": "48000", "audio-out-params/hr-channels": "5.1", "mistimed-frame-count": "0", "frame-drop-count": "0" };
  if (name === "display-sync-active") return options["video-sync"]?.startsWith("display") ? "yes" : "no";
  return options[name] ?? fixed[name] ?? null;
}
export async function command(name: string, args: (string | number | boolean)[] = []) {
  if (name === "loadfile") {
    if (mode === "hold") return;
    const opening = Number(new URLSearchParams(location.search).get("opening") ?? 4000);
    later(opening, () => {
      events.forEach((listener) => listener({ event: "file-loaded" }));
      emit("current-ao", "wasapi");
      state.time = state.start;
      emit("duration", state.duration); emit("track-list", tracks()); emit("paused-for-cache", false);
      const tick = window.setInterval(() => {
        if (state.pause) return;
        state.time = Math.min(state.duration, state.time + .25);
        emit("time-pos", state.time);
      }, 250);
      timers.push(tick);
      emit("time-pos", state.time + .01);
      events.forEach((listener) => listener({ event: "playback-restart" }));
    });
  } else if (name === "seek") {
    const [amount, kind] = args as [number, string];
    state.time = Math.max(0, Math.min(state.duration, String(kind).startsWith("absolute") ? amount : state.time + amount));
    emit("seeking", true); emit("time-pos", state.time);
    later(200, () => emit("seeking", false));
  }
}
