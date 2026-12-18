import { useEffect, useState, type CSSProperties, type RefObject } from "react";

/**
 * Text subtitles drawn by Aster over the film (web engine), in one fixed place: their bottom `position` % above
 * the bottom of the screen, whatever the controls do. The track stays "hidden" for Chromium, which only keeps the
 * time: what is on screen is exactly the track's active cues at this instant, rebuilt from scratch on every cue
 * change and every seek, so a jump can never leave old lines behind.
 *
 * Chromium's own cue box can't do this: it ignores lineAlign, so a fixed bottom edge isn't possible, and it paints
 * the background as loose patches (under trailing spaces too).
 */
type Line = { key: string; text: string };
type Block = { key: string; place: "top" | "middle" | "bottom"; align: "start" | "center" | "end"; lines: Line[] };

function blocksOf(track: TextTrack | null | undefined): Block[] {
  const cues = Array.from(track?.activeCues ?? []).filter((cue): cue is VTTCue => cue instanceof VTTCue);
  const blocks: Block[] = [];
  for (const cue of cues) {
    const place = cue.lineAlign === "start" && typeof cue.line === "number" && cue.line < 30 ? "top" : cue.lineAlign === "center" ? "middle" : "bottom";
    const align = cue.align === "start" || cue.align === "left" ? "start" : cue.align === "end" || cue.align === "right" ? "end" : "center";
    // Plain text: WebVTT tags (<i>, <b>, <c.x>, voices) are dropped, entities decoded.
    const text = cue.text.replace(/<[^>]*>/g, "").replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&nbsp;/g, " ").replace(/&amp;/g, "&");
    const lines = text.split("\n").map((line) => line.trim()).filter(Boolean);
    if (!lines.length) continue;
    blocks.push({ key: `${cue.id}:${cue.startTime}:${cue.endTime}`, place, align, lines: lines.map((line, index) => ({ key: `${index}`, text: line })) });
  }
  return blocks;
}

export function CinemaTextCaptions({ video, track, position, style }: {
  video: RefObject<HTMLVideoElement | null>;
  /** The track the user chose (an embedded track or ours); null when subtitles are off. */
  track: TextTrack | null;
  position: number;
  /** The user's subtitle style (cinemaCaptionStyle). */
  style?: CSSProperties;
}) {
  const [blocks, setBlocks] = useState<Block[]>([]);
  useEffect(() => {
    const element = video.current;
    if (!track || !element) { setBlocks([]); return; }
    if (track.mode !== "hidden") track.mode = "hidden";
    const refresh = () => setBlocks((previous) => {
      const next = blocksOf(track);
      return JSON.stringify(previous) === JSON.stringify(next) ? previous : next;
    });
    // A seek empties the overlay at once; the cues of the new time come with the next cuechange.
    const cleared = () => setBlocks([]);
    refresh();
    track.addEventListener("cuechange", refresh);
    element.addEventListener("seeking", cleared);
    element.addEventListener("seeked", refresh);
    return () => {
      track.removeEventListener("cuechange", refresh);
      element.removeEventListener("seeking", cleared);
      element.removeEventListener("seeked", refresh);
    };
  }, [track, video]);
  if (!blocks.length) return null;
  const places = (["top", "middle", "bottom"] as const).filter((place) => blocks.some((block) => block.place === place));
  return <>{places.map((place) => <div key={place} className={`cinema-text-captions is-${place}`} aria-live="off"
    style={place === "bottom" ? { ...style, bottom: `${Math.max(0, Math.min(60, position))}%` } : style}>
    {blocks.filter((block) => block.place === place).map((block) => <div key={block.key} className={`cinema-text-caption is-${block.align}`}>
      {block.lines.map((line) => <span key={line.key} className="cinema-caption-line"><span>{line.text}</span></span>)}
    </div>)}
  </div>)}</>;
}
