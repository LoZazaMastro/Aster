// Steam and Xbox serve trailers only as DASH or HLS, and WebView2 plays neither by itself. This feeds
// the DASH version through Media Source Extensions, with no player library: video only for the
// muted background trailers, sound as well when a trailer is opened to watch.

interface Track {
  mime: string;
  init: string;
  chunk: (n: number) => string;
  first: number;
  count: number;
  /** Length of one chunk. */
  seconds: number;
}

/** Seconds buffered ahead of playback, and kept behind it. */
const AHEAD = 12;
const BEHIND = 8;
/** Skipped at the start of longer trailers: rating cards and fades from black. */
const SKIP = 6;

/** ISO 8601 durations as manifests write them: `PT2M32.8S`. */
function isoSeconds(iso: string | null): number {
  const m = iso?.match(/^PT(?:(\d+)H)?(?:(\d+)M)?(?:([\d.]+)S)?$/);
  return m ? Number(m[1] ?? 0) * 3600 + Number(m[2] ?? 0) * 60 + Number(m[3] ?? 0) : 0;
}

async function manifestText(url: string, signal?: AbortSignal) {
  const res = await fetch(url, { signal });
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  return res.text();
}

async function readManifest(url: string, signal: AbortSignal) {
  return new DOMParser().parseFromString(await manifestText(url, signal), "application/xml");
}

const startChunk = (track: Track) => track.count * track.seconds > 30 ? Math.floor(SKIP / track.seconds) : 0;

/** Two tries at most, within the usual 12 s ahead buffer, including the response body. */
async function backgroundResource<T>(url: string, signal: AbortSignal, read: (response: Response) => Promise<T>): Promise<T> {
  for (let attempt = 0; ; attempt++) {
    let retry = true;
    try {
      const request = AbortSignal.any([signal, AbortSignal.timeout(5000)]);
      const response = await fetch(url, { signal: request });
      if (!response.ok) {
        retry = response.status >= 500 && !response.headers.has("retry-after");
        throw new Error(`HTTP ${response.status}`);
      }
      return await read(response);
    } catch (error) {
      if (signal.aborted || !retry || attempt > 0) throw error;
    }
  }
}

/** Steam playback uses its highest compatible representation. */
function manifestTrack(doc: Document, url: string, height: number, kind = "video"): Track | null {
  const host = new URL(url).hostname;
  const maximum = host.endsWith(".steamstatic.com") || host.endsWith(".steamcontent.com");
  const total = isoSeconds(doc.documentElement.getAttribute("mediaPresentationDuration"));
  const set = [...doc.getElementsByTagName("AdaptationSet")].find((a) => a.getAttribute("contentType") === kind);
  if (!set || !total) return null;
  const attr = (el: Element, name: string) => el.getAttribute(name) ?? set.getAttribute(name);
  const streams = [...set.getElementsByTagName("Representation")]
    .map((r) => ({ r, height: Number(r.getAttribute("height") ?? 0), bandwidth: Number(r.getAttribute("bandwidth") ?? 0),
      mime: `${attr(r, "mimeType")}; codecs="${attr(r, "codecs")}"` }))
    .filter((s) => MediaSource.isTypeSupported(s.mime))
    .sort((a, b) => a.height - b.height || a.bandwidth - b.bandwidth);
  const pick = maximum ? streams.at(-1) : streams.find((s) => s.height >= height) ?? streams.at(-1);
  const tpl = pick && (pick.r.getElementsByTagName("SegmentTemplate")[0] ?? set.getElementsByTagName("SegmentTemplate")[0]);
  if (!pick || !tpl) return null;
  const id = pick.r.getAttribute("id") ?? "";
  const fill = (template: string, n = 0) =>
    new URL(
      template
        .replace(/\$RepresentationID\$/g, id)
        .replace(/\$Number(?:%0(\d+)d)?\$/g, (_, width) => String(n).padStart(Number(width ?? 0), "0")),
      url,
    ).href;
  // Steam gives one chunk length; Xbox lists each chunk in a timeline, where the average
  // is close enough for buffering.
  const timeline = [...(tpl.getElementsByTagName("SegmentTimeline")[0]?.getElementsByTagName("S") ?? [])];
  const listed = timeline.reduce((n, s) => n + 1 + Number(s.getAttribute("r") ?? 0), 0);
  const seconds = listed ? total / listed : Number(tpl.getAttribute("duration") ?? 0) / Number(tpl.getAttribute("timescale") ?? 1);
  if (!seconds) return null;
  return {
    mime: pick.mime,
    init: fill(tpl.getAttribute("initialization") ?? ""),
    chunk: (n) => fill(tpl.getAttribute("media") ?? "", n),
    first: Number(tpl.getAttribute("startNumber") ?? 1),
    count: listed || Math.ceil(total / seconds - 0.001),
    seconds,
  };
}

function once(target: EventTarget, type: string, signal: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    if (signal.aborted) return reject(signal.reason);
    const abort = () => { target.removeEventListener(type, done); reject(signal.reason); };
    const done = () => { signal.removeEventListener("abort", abort); resolve(); };
    target.addEventListener(type, done, { once: true });
    signal.addEventListener("abort", abort, { once: true });
  });
}

const sleep = (ms: number, signal: AbortSignal) =>
  new Promise<void>((resolve, reject) => {
    const abort = () => (clearTimeout(t), reject(signal.reason));
    const t = setTimeout(() => (signal.removeEventListener("abort", abort), resolve()), ms);
    signal.addEventListener("abort", abort, { once: true });
  });

function directVideo(url: string) {
  return /\.(?:mp4|m4v|webm)$/i.test(new URL(url, document.baseURI).pathname);
}

const videoOwners = new WeakMap<HTMLVideoElement, object>();

function attachVideoSource(video: HTMLVideoElement, url: string, signal: AbortSignal, revoke?: () => void) {
  signal.throwIfAborted();
  const owner = {};
  videoOwners.set(video, owner);
  video.loop = false;
  video.src = url;
  signal.addEventListener("abort", () => {
    revoke?.();
    if (videoOwners.get(video) !== owner) return;
    videoOwners.delete(video);
    video.loop = false;
    video.removeAttribute("src");
    video.load();
  }, { once: true });
}

function attachMediaSource(video: HTMLVideoElement, source: MediaSource, signal: AbortSignal) {
  signal.throwIfAborted();
  const url = URL.createObjectURL(source);
  attachVideoSource(video, url, signal, () => URL.revokeObjectURL(url));
}

/**
 * Follows a file that is playing: throws when it can no longer be read (the link expired, the
 * connection dropped for good), so that the picture isn't left frozen. Returns when it `ends`.
 */
function fileOutcome(video: HTMLVideoElement, signal: AbortSignal, ends: boolean) {
  return new Promise<void>((resolve, reject) => {
    const settle = (finish: () => void) => {
      video.removeEventListener("error", failed);
      video.removeEventListener("ended", ended);
      signal.removeEventListener("abort", aborted);
      finish();
    };
    const failed = () => settle(() => reject(new Error(video.error?.message || "the video stopped loading")));
    const ended = () => settle(resolve);
    const aborted = () => settle(() => reject(signal.reason));
    if (signal.aborted) return reject(signal.reason);
    video.addEventListener("error", failed);
    if (ends) video.addEventListener("ended", ended);
    signal.addEventListener("abort", aborted);
  });
}

/** Plays the trailer at `url` once from the start, with its sound, until it ends or `signal` aborts. */
export async function watchTrailer(video: HTMLVideoElement, url: string, height: number, signal: AbortSignal) {
  if (directVideo(url)) {
    attachVideoSource(video, url, signal);
    const outcome = fileOutcome(video, signal, true);
    outcome.catch(() => {});
    await video.play();
    await outcome;
    return;
  }
  const manifest = await readManifest(url, signal);
  const picture = manifestTrack(manifest, url, height);
  const sound = manifestTrack(manifest, url, 0, "audio");
  if (!picture) throw new Error("no stream this device can play");
  const source = new MediaSource();
  attachMediaSource(video, source, signal);
  await once(source, "sourceopen", signal);
  const feed = async (track: Track, buffer: SourceBuffer) => {
    const append = async (src: string) => {
      const res = await fetch(src, { signal });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      buffer.appendBuffer(await res.arrayBuffer());
      await once(buffer, "updateend", signal);
    };
    await append(track.init);
    for (let n = 0; n < track.count; n++) {
      await append(track.chunk(track.first + n));
      for (;;) {
        const ranges = buffer.buffered;
        if (!ranges.length || ranges.end(ranges.length - 1) - video.currentTime <= AHEAD) break;
        if (ranges.start(0) < video.currentTime - BEHIND - 4) {
          buffer.remove(0, video.currentTime - BEHIND);
          await once(buffer, "updateend", signal);
        }
        await sleep(500, signal);
      }
    }
  };
  const tracks = [picture, ...(sound ? [sound] : [])].map((track) => feed(track, source.addSourceBuffer(track.mime)));
  video.play().catch(() => {});
  await Promise.all(tracks);
  if (source.readyState === "open") source.endOfStream();
}

/**
 * Streams the DASH trailer at `url` into `video`, looping, until `signal` aborts. Only a few
 * seconds around the playhead stay in memory. Playback starts with the first chunk unless
 * `held` says otherwise; pausing and resuming after that is the caller's. Throws when the
 * trailer can't be played.
 */
export async function streamTrailer(video: HTMLVideoElement, url: string, height: number, held: () => boolean, signal: AbortSignal) {
  if (directVideo(url)) {
    attachVideoSource(video, url, signal);
    video.loop = true;
    const outcome = fileOutcome(video, signal, false);
    outcome.catch(() => {});
    if (!held()) await video.play();
    await outcome;
    return;
  }
  const manifest = await backgroundResource(url, signal, (response) => response.text());
  const track = manifestTrack(new DOMParser().parseFromString(manifest, "application/xml"), url, height);
  if (!track) throw new Error("no stream this device can play");
  const source = new MediaSource();
  attachMediaSource(video, source, signal);
  const bounded = () => AbortSignal.any([signal, AbortSignal.timeout(8000)]);
  await once(source, "sourceopen", bounded());
  const buffer = source.addSourceBuffer(track.mime);
  // Each chunk lands right after the previous one, so the start can follow the end.
  buffer.mode = "sequence";
  const append = async (data: ArrayBuffer) => {
    buffer.appendBuffer(data);
    await once(buffer, "updateend", bounded());
  };
  const get = (src: string) => backgroundResource(src, signal, (response) => response.arrayBuffer());

  await append(await get(track.init));
  const start = startChunk(track);
  let n = start;
  let started = false;
  for (;;) {
    const ranges = buffer.buffered;
    if (ranges.length && ranges.end(ranges.length - 1) - video.currentTime > AHEAD) {
      if (ranges.start(0) < video.currentTime - BEHIND - 4) {
        buffer.remove(0, video.currentTime - BEHIND);
        await once(buffer, "updateend", bounded());
      }
      await sleep(500, signal);
      continue;
    }
    await append(await get(track.chunk(track.first + n)));
    n = n + 1 < track.count ? n + 1 : start;
    if (!started && !held()) {
      started = true;
      video.play().catch(() => {});
    }
  }
}
