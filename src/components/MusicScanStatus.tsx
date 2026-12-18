import type { MusicScanProgress } from "../asterApi";
import { t } from "../i18n";
import { AsterProgress } from "./AsterProgress";
import "./music-scan-status.css";

export function MusicScanStatus({ progress, waiting = false }: { progress?: MusicScanProgress; waiting?: boolean }) {
  if (!waiting && !progress) return null;
  const partial = progress?.phase === "partial" || (progress?.phase === "ready" && progress.partial);
  const ready = progress?.phase === "ready" || partial;
  if (ready && !partial) return null;
  const total = progress?.total ?? 0;
  const checked = progress?.checked ?? 0;
  const label = partial ? t("Some music files or folders could not be read.")
    : progress?.phase === "portraitsWaiting" ? t("Waiting for the artist portrait service…")
    : progress?.phase === "portraits" ? t("Artist portraits {checked} / {total}", { checked, total })
    : progress?.phase === "tags" ? t("Tracks scanned {checked} / {total}", { checked, total })
    : checked ? t("Audio files found: {n}", { n: checked }) : t("Scanning music…");
  return <div className="music-scan-status">
    <span role="status">{label}</span>
    {!ready && <AsterProgress label={label} total={total} value={progress?.phase === "portraitsWaiting" ? undefined : checked} />}
  </div>;
}

