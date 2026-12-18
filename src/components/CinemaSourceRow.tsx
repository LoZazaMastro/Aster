import { t } from "../i18n";
import { cinemaText } from "../locales/cinema";
import type { cinemaStreamDetails } from "../views/cinemaStreamDetails";
import { DOWNLOAD } from "./Glyph";
import "./cinema-source-row.css";

type SourceAction = { id: string; onClick: () => void; disabled?: boolean };
type ActionName = "watch" | "download";
type Props = {
  details: ReturnType<typeof cinemaStreamDetails>;
  source?: string;
  focusedAction?: ActionName;
  watch: SourceAction;
  download?: SourceAction;
  onFocus: (id: string) => void;
};

/** The flag of a language's region, drawn with the bundled flag font (Windows has no flag emojis of its own). */
function regionFlag(region?: string) {
  return region && /^[A-Z]{2}$/.test(region) ? String.fromCodePoint(...Array.from(region, (letter) => 0x1f1e6 + letter.charCodeAt(0) - 65)) : "";
}

export function CinemaSourceRow({ details, source, focusedAction, watch, download, onFocus }: Props) {
  const title = details.name || source || cinemaText("Playback sources");
  const note = details.note === source || details.note === title ? undefined : details.note;
  const metrics = [details.quality, details.size, details.seeders != null && details.seeders + " " + cinemaText("Seeders")].filter(Boolean);
  const actions = [
    { kind: "watch" as const, label: cinemaText("Watch"), action: watch, icon: <path d="m8 5 12 7-12 7Z" fill="currentColor" strokeWidth="1.2" /> },
    { kind: "download" as const, label: t("Download"), action: download, icon: DOWNLOAD },
  ];

  return <div className="aster-row cinema-source-row">
    <div className="cinema-source-row-content">
      {source && source !== title && <small className="cinema-source-row-provider">{source}</small>}
      <strong>{title}</strong>
      {(details.languages.length > 0 || details.language || metrics.length > 0) && <div className="cinema-source-row-metadata">
        {details.languages.map(({ key, label, region }) => <span key={key} className="cinema-source-language">
          {regionFlag(region) && <span className="cinema-source-flag" aria-hidden="true">{regionFlag(region)}</span>}
          {label.charAt(0).toLocaleUpperCase() + label.slice(1)}
        </span>)}
        {!details.languages.length && details.language && <span className="cinema-source-metric">{details.language}</span>}
        {metrics.map((metric, index) => <span key={index} className="cinema-source-metric">{metric}</span>)}
      </div>}
      {note && <small className="cinema-source-row-note" title={note}>{note}</small>}
    </div>
    <div className="cinema-source-row-actions">
      {actions.map(({ kind, label, action, icon }) => action && <button key={kind} type="button"
        className={"aster-small-button cinema-source-action" + (focusedAction === kind ? " is-focused" : "")}
        aria-label={label} disabled={action.disabled} data-cinema-focus={action.id}
        onClick={() => { onFocus(action.id); action.onClick(); }}
        onFocus={() => onFocus(action.id)}>
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">{icon}</svg>
        <span className="cinema-source-action-tooltip" aria-hidden="true">{label}</span>
      </button>)}
    </div>
  </div>;
}
