import { cinemaCaptionStyle, cinemaCaptions } from "../cinemaPlayback";
import { t } from "../i18n";
import "./stremio-caption-preview.css";

type Prefs = ReturnType<typeof cinemaCaptions>;

/** A frame of video with a subtitle line, drawn with the subtitle preferences being edited. */
export function StremioCaptionPreview({ prefs }: { prefs: Prefs }) {
  return <div className="stremio-caption-preview" style={cinemaCaptionStyle(prefs)} aria-hidden="true">
    <span className="stremio-caption-preview-text">{t("This is how subtitles will look.")}</span>
  </div>;
}
