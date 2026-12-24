import type { MusicScanProgress } from "../asterApi";
import { t } from "../i18n";
import { AsterProgress } from "./AsterProgress";
import "./music-scan-status.css";

/** What a music scan is doing, in words and as a bar (no value: the bar only moves). */
export function musicScanStep(progress?: MusicScanProgress) {
  const partial = progress?.phase === "partial" || (progress?.phase === "ready" && progress.partial);
  const total = progress?.total ?? 0;
  const checked = progress?.checked ?? 0;
  const phase = progress?.phase;
  const label = partial ? t("Some music files or folders could not be read.")
    : phase === "portraitsWaiting" ? t("Waiting for the artist portrait service…")
    : phase === "portraits" ? t("Artist portraits {checked} / {total}", { checked, total })
    : phase === "tags" ? t("Tracks scanned {checked} / {total}", { checked, total })
    // After the last tag: albums, pictures, the library written down.
    : phase === "albums" || phase === "library" ? t("I'm putting the library in order…")
    : checked ? t("Audio files found: {n}", { n: checked }) : t("Scanning music…");
  const moving = phase === "portraitsWaiting" || phase === "library";
  return { label, partial, total: moving ? 0 : total, value: moving ? undefined : checked };
}

export function MusicScanStatus({ progress, waiting = false }: { progress?: MusicScanProgress; waiting?: boolean }) {
  if (!waiting && !progress) return null;
  const { label, partial, total, value } = musicScanStep(progress);
  const ready = progress?.phase === "ready" || partial;
  if (ready && !partial) return null;
  return <div className="music-scan-status">
    <span role="status">{label}</span>
    {!ready && <AsterProgress label={label} total={total} value={value} />}
  </div>;
}

