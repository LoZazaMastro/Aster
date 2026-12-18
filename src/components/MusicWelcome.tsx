import { useRef, useState } from "react";
import { useScrollFocus } from "../hooks";
import { t } from "../i18n";
import { Layer, useInput } from "../input";
import { AsterIcon } from "./AsterIcon";
import { useHints } from "./Hints";
import "./music-welcome.css";

export type MusicSource = "local" | "spotify" | "youtubeMusic";

declare module "../types" {
  interface AsterSettings {
    musicWelcomeSeen?: boolean;
  }
}

const sources = [
  { id: "local", icon: "music", title: "Music on this PC" },
  { id: "spotify", icon: "spotify", title: "Spotify" },
  { id: "youtubeMusic", icon: "youtubeMusic", title: "YouTube Music" },
] as const;

export function MusicWelcome({ active, onPick, onBack }: {
  active: boolean;
  onPick: (source: MusicSource) => void;
  onBack: () => void;
}) {
  const [index, setIndex] = useState(0);
  const grid = useRef<HTMLDivElement>(null);
  useScrollFocus(grid, String(index));
  useInput((action) => {
    if (action === "a") return onPick(sources[index].id);
    if (action === "b") return onBack();
    const direction = action === "left" ? -1 : action === "right" ? 1 : 0;
    if (!direction) return false;
    const next = index + direction;
    if (next < 0 || next >= sources.length) return "edge";
    setIndex(next);
  }, Layer.view, active);
  useHints([["a", "Select"], ["b", "Back"]], Layer.view, active);
  return <main className="aster-tab-page music-welcome" aria-labelledby="music-welcome-title">
    <header className="aster-panel-heading">
      <h1 id="music-welcome-title">{t("Music")}</h1>
    </header>
    <div className="music-source-grid" ref={grid}>
      {sources.map((source, n) => <button
        key={source.id}
        type="button"
        className={`app-tile music-source-card music-source-${source.id}${active && n === index ? " is-focused" : ""}`}
        onFocus={() => setIndex(n)}
        onClick={() => onPick(source.id)}
      >
        <span className="app-tile-frame"><AsterIcon name={source.icon} /></span>
        <span className="app-tile-name">{t(source.title)}</span>
      </button>)}
    </div>
  </main>;
}
