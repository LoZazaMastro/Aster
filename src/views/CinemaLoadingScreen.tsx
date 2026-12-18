import { motion } from "motion/react";
import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { toSrc } from "../api";
import { cinemaDownloadTelemetry, type CinemaDownload } from "../cinemaState";
import { locale, t } from "../i18n";
import { cinemaText as c } from "../locales/cinema";
import { safeMediaUrl } from "../stremio";
import { CinemaPopcorn } from "./CinemaPopcorn";
import type { CinemaArtwork } from "./CinemaPlayer";

/**
 * The screen while a film opens.
 *
 * Andrea, 14 Dec: one single moment, and only for streaming; a local video just starts. So a local file draws
 * nothing while it opens, and for a stream Aster stays in the grid at the bottom right from the first frame
 * (the lines below about waiting in the middle and gliding describe the earlier design).
 *
 *  - A downloaded file: nothing but the dark screen. No logo, no text, no hint (B still goes back).
 *  - A stream: the film's backdrop and logo, and on one grid at the bottom right the phase in words (what the
 *    torrent engine is doing) and, once the engine reports, peers, speed and share downloaded. Aster with the
 *    popcorn waits in the middle; when real peers connect, the phase line fades out and Aster glides into the
 *    first column of the grid, as tall as the figures beside it.
 *
 * The layout is the same from the first frame: every block has its place from the start and only fades in;
 * a phase change only cross-fades its words in the same place. The loading screen before the player and the
 * player's own opening screen are the same component, fed from the same telemetry, so the hand-over shows no seam.
 */
export type LoadingSample = Pick<CinemaDownload, "status" | "speed" | "peers" | "received" | "total"> & { id?: string };

/** The last reading of each transfer: the player's opening screen starts from where the loading screen was. */
const lastReading = new Map<string, LoadingSample>();
/** Backdrops and logos already decoded: shown at once, without the fade (the player's opening screen takes over
 * from the loading screen with the same pictures, and must not fade them in a second time). */
const artCache = new Set<string>();

function useTelemetry(sample: LoadingSample | undefined, jobId: string | undefined) {
  const [polled, setPolled] = useState<LoadingSample | undefined>(() => jobId ? sample ?? lastReading.get(jobId) : undefined);
  useEffect(() => { if (sample?.id) lastReading.set(sample.id, sample); }, [sample]);
  useEffect(() => {
    if (!jobId) return;
    let live = true;
    let timer: number | undefined;
    const read = async () => {
      try {
        const reading = await cinemaDownloadTelemetry(jobId);
        if (live && reading) { lastReading.set(jobId, reading); setPolled(reading); }
      } catch { /* Keep the last reading. */ }
      if (live) timer = window.setTimeout(() => void read(), 700);
    };
    void read();
    return () => { live = false; window.clearTimeout(timer); };
  }, [jobId]);
  return jobId ? polled ?? sample : sample;
}

/** Numbers glide to their new value (ease-out, 350 ms) instead of jumping. */
function useGliding(values: (number | undefined)[]) {
  const [shown, setShown] = useState(values);
  const current = useRef(values);
  const key = values.join("|");
  useEffect(() => {
    const target = values;
    const from = current.current;
    const started = performance.now();
    const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;
    let frame = 0;
    const step = (now: number) => {
      // A frame's timestamp can be earlier than `started`: never below 0, or the value would run backwards (−34 %).
      const progress = reduced ? 1 : Math.max(0, Math.min(1, (now - started) / 350));
      const eased = 1 - (1 - progress) ** 3;
      const next = target.map((value, index) => value == null || from[index] == null ? value : from[index]! + (value - from[index]!) * eased);
      current.current = next;
      setShown(next);
      if (progress < 1) frame = requestAnimationFrame(step);
    };
    frame = requestAnimationFrame(step);
    return () => cancelAnimationFrame(frame);
  }, [key]); // eslint-disable-line react-hooks/exhaustive-deps
  return shown;
}

function shareOf(sample?: LoadingSample) {
  return sample?.total && sample.total > 0 && Number.isFinite(sample.received) ? Math.min(1, Math.max(0, sample.received / sample.total)) : undefined;
}

function artworkOf(artwork?: CinemaArtwork) {
  const localBackdrop = artwork?.local?.background || artwork?.local?.poster;
  const image = localBackdrop ? toSrc(localBackdrop) : safeMediaUrl(artwork?.background) ?? safeMediaUrl(artwork?.poster);
  const logo = artwork?.local?.logo ? toSrc(artwork.local.logo) : safeMediaUrl(artwork?.logo);
  return { image, logo };
}

/** The phase in words, from what the engine reports. `opening` is what the player is doing once it has the stream. */
export function streamPhase(sample: LoadingSample | undefined, opening?: string) {
  if (opening) return opening;
  if (sample?.status === "downloading" && (sample.received ?? 0) > 0) return c("Buffering");
  return c("Finding torrent sources");
}

export function CinemaLoadingScreen({ title, artwork, kind, phase, sample, jobId, leaving = false, continued = false }: {
  title: string;
  artwork?: CinemaArtwork;
  kind: "file" | "stream";
  /** The phase in words (streams only). */
  phase?: string;
  /** The transfer as the caller last read it (the loading screen before the player). */
  sample?: LoadingSample;
  /** Or the transfer to read here (the player's opening screen). */
  jobId?: string;
  leaving?: boolean;
  /** Takes over from another loading screen: no entrance. */
  continued?: boolean;
}) {
  const stream = kind === "stream";
  const reading = useTelemetry(stream ? sample : undefined, stream ? jobId : undefined);
  const peers = reading?.peers?.connected;
  const [speed, peerCount, share] = useGliding([reading?.speed ?? undefined, peers, shareOf(reading)]);
  const { image, logo } = stream ? artworkOf(artwork) : { image: null, logo: null };
  const [failedLogo, setFailedLogo] = useState("");
  const [logoReady, setLogoReady] = useState(() => !!logo && artCache.has(logo));
  // The backdrop fades in once decoded (at once when it's already in the cache): it never pops in.
  const [artReady, setArtReady] = useState(() => !image || artCache.has(image));
  useEffect(() => {
    if (!image || artCache.has(image)) { setArtReady(true); return; }
    let live = true;
    const picture = new Image();
    picture.src = image;
    void picture.decode().catch(() => {}).then(() => { artCache.add(image); if (live) setArtReady(true); });
    return () => { live = false; };
  }, [image]);

  // Aster sits at its place in the grid (measured), and is moved from there to the middle while it waits.
  const root = useRef<HTMLDivElement>(null);
  const slot = useRef<HTMLDivElement>(null);
  const [frame, setFrame] = useState<{ box: { left: number; top: number; width: number; height: number }; centre: { x: number; y: number; scale: number } }>();
  useLayoutEffect(() => {
    const host = root.current;
    if (!host) return;
    const measure = () => {
      const area = host.getBoundingClientRect();
      if (!area.width || !area.height) return;
      // In the middle: a fixed share of the screen's height (bigger for a file, where it's alone).
      const middleHeight = area.height * (stream ? .26 : .3);
      const place = slot.current?.getBoundingClientRect();
      const box = place && place.height > 0
        ? { left: place.left - area.left, top: place.top - area.top, width: place.width, height: place.height }
        : { left: (area.width - middleHeight * 104 / 160) / 2, top: area.height * .47 - middleHeight / 2, width: middleHeight * 104 / 160, height: middleHeight };
      const scale = middleHeight / box.height;
      const centre = { x: area.width / 2 - (box.left + box.width / 2), y: area.height * (stream ? .44 : .47) - (box.top + box.height / 2), scale };
      setFrame((previous) => previous && JSON.stringify(previous) === JSON.stringify({ box, centre }) ? previous : { box, centre });
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(host);
    if (slot.current) observer.observe(slot.current);
    return () => observer.disconnect();
  }, [stream]);
  // The first placement is not animated; later ones (the move into the grid) are.
  const placed = useRef(false);
  useEffect(() => { if (frame) placed.current = true; }, [frame]);

  const integer = new Intl.NumberFormat(locale());
  const rate = new Intl.NumberFormat(locale(), { minimumFractionDigits: 2, maximumFractionDigits: 2 });
  const percent = new Intl.NumberFormat(locale(), { style: "percent", minimumFractionDigits: 1, maximumFractionDigits: 1 });
  const words = stream ? phase ?? streamPhase(reading) : undefined;

  return <div ref={root} className={`cinema-player-status is-opening is-${kind}${continued ? " is-continued" : ""}${leaving ? " is-leaving" : ""}`}
    aria-hidden={leaving || undefined} role="status" aria-label={words ?? title}>
    {image && <div className="cinema-player-art" data-ready={artReady || undefined} aria-hidden="true"
      style={{ "--cinema-player-art": `url("${encodeURI(image).replace(/"/g, "%22")}")` } as CSSProperties} />}
    {stream && <div className="cinema-player-status-copy">
      {logo && logo !== failedLogo ? <img className="cinema-status-logo" src={logo} alt={title} data-ready={logoReady || artCache.has(logo) || undefined}
        onLoad={() => { artCache.add(logo); setLogoReady(true); }} onError={() => setFailedLogo(logo)} />
        : <strong>{title}</strong>}
    </div>}
    {stream && <div className="cinema-open-info">
      {/* Andrea, 14 Dec: no phase line and no second Aster. From the first instant the screen shows the mascot
          with its popcorn and the three figures, and nothing else; the phase is only read out. */}
      <div ref={slot} className="cinema-open-mascot" aria-hidden="true" />
      <dl className="cinema-loading-telemetry" data-shown>
        <div><dt>{c("Connected peers")}</dt><dd>{typeof peerCount === "number" ? integer.format(Math.round(peerCount)) : "0"}</dd></div>
        <div><dt>{c("Download speed")}</dt><dd>{rate.format(Math.max(0, speed ?? 0) / 1024 ** 2)} MiB/s</dd></div>
        <div><dt>{t("Downloaded")}</dt><dd>{percent.format(share ?? 0)}</dd></div>
      </dl>
    </div>}
    {frame && stream && <motion.div className="cinema-popcorn-frame" aria-hidden="true"
      style={{ left: frame.box.left, top: frame.box.top, width: frame.box.width, height: frame.box.height }}
      initial={false}
      animate={{ x: 0, y: 0, scale: 1 }} transition={{ duration: 0 }}>
      <CinemaPopcorn appear={false} />
    </motion.div>}
  </div>;
}

/** A film that couldn't open: its logo or title and what went wrong. */
export function CinemaLoadingError({ title, artwork, message, detail }: { title: string; artwork?: CinemaArtwork; message: string; detail?: ReactNode }) {
  const { image, logo } = artworkOf(artwork);
  const [failedLogo, setFailedLogo] = useState("");
  return <div className="cinema-player-status is-error" role="alert"
    style={image ? { "--cinema-player-art": `url("${encodeURI(image).replace(/"/g, "%22")}")` } as CSSProperties : undefined}>
    <div className="cinema-player-status-copy">
      {logo && logo !== failedLogo ? <img className="cinema-status-logo" src={logo} alt={title} onError={() => setFailedLogo(logo)} />
        : <strong>{title}</strong>}
    </div>
    <div className="cinema-open-info">
      <div className="cinema-open-message"><span>{message}</span></div>
      {detail}
    </div>
  </div>;
}
