import { useId } from "react";
import { t } from "../i18n";
import "./speaker-room.css";

const width = 760;
const height = 440;
const speakerPoints: Record<string, [number, number]> = {
  "Front left": [151, 109],
  "Center": [380, 106],
  "Front right": [609, 109],
  "Subwoofer": [661, 197],
  "Surround left": [109, 277],
  "Surround right": [651, 277],
  "Rear left": [210, 367],
  "Rear right": [550, 367],
};
const surroundBackPoints: Record<string, [number, number]> = {
  "Surround left": speakerPoints["Rear left"],
  "Surround right": speakerPoints["Rear right"],
};

function RoomPlan() {
  const id = useId();
  return <svg className="cc-speaker-plan" viewBox={`0 0 ${width} ${height}`} aria-hidden="true">
    <defs>
      <linearGradient id={`${id}-floor`} x2="0" y2="1">
        <stop offset="0" className="cc-speaker-floor-top" />
        <stop offset="1" className="cc-speaker-floor-bottom" />
      </linearGradient>
      <pattern id={`${id}-walls`} patternUnits="userSpaceOnUse" width="46" height="31">
        <path className="cc-speaker-plan-grid" d="M0 31h46M23 0v31" />
      </pattern>
    </defs>
    <rect x="36" y="29" width="688" height="380" rx="28" className="cc-speaker-wall" />
    <rect x="43" y="36" width="674" height="366" rx="22" fill={`url(#${id}-floor)`} className="cc-speaker-floor" />
    <rect x="43" y="36" width="674" height="366" rx="22" fill={`url(#${id}-walls)`} />
    <rect x="252" y="143" width="256" height="198" rx="33" className="cc-speaker-rug" />
    <rect x="263" y="154" width="234" height="176" rx="25" className="cc-speaker-rug-stitch" />
    <rect x="289" y="51" width="182" height="22" rx="7" className="cc-speaker-tv" />
    <path className="cc-speaker-sofa-shadow" d="M300 244q0-14 14-14h132q14 0 14 14v52q0 16-16 16H316q-16 0-16-16z" />
    <path className="cc-speaker-sofa" d="M300 241q0-14 14-14h132q14 0 14 14v48q0 16-16 16H316q-16 0-16-16z" />
    <rect x="315" y="237" width="62" height="42" rx="9" className="cc-speaker-sofa-seat" />
    <rect x="383" y="237" width="62" height="42" rx="9" className="cc-speaker-sofa-seat" />
    <path className="cc-speaker-sofa-arm" d="M305 242v42q0 15 14 15h122q14 0 14-15v-42M315 285h130" />
  </svg>;
}

export function SpeakerRoom({ speakers, focused, playing, onFocus, onPlay, adjustments }: {
  speakers: string[];
  focused: string;
  playing: number | null;
  onFocus: (id: string) => void;
  onPlay?: (channel: number) => void;
  adjustments?: { levels: number[]; unavailable?: boolean[]; editing: boolean; change: (channel: number, level: number) => void };
}) {
  const positioned = speakers.every(speaker => speaker in speakerPoints);
  return <div className={`cc-speaker-room${positioned ? "" : " cc-speaker-grid"}`} role="group" aria-label={t(adjustments ? "Speaker levels" : "Test speakers")}>
    {positioned && <RoomPlan />}
    {speakers.map((speaker, channel) => {
      const point = (!adjustments && speakers.length === 6 ? surroundBackPoints[speaker] : undefined) ?? speakerPoints[speaker];
      const id = `speaker:${channel}`;
      const active = playing === channel;
      const style = positioned ? { left: `${point[0] / width * 100}%`, top: `${point[1] / height * 100}%` } : undefined;
      const className = `cc-speaker-node${focused === id ? " is-focused" : ""}${active ? " is-playing" : ""}`;
      const content = <>
        <span className="cc-speaker-node-mark">
          {speaker === "Subwoofer" ?
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.55" aria-hidden="true">
              <rect x="3.8" y="3.8" width="16.4" height="16.4" rx="3" /><circle cx="12" cy="12" r="4.45" /><circle cx="12" cy="12" r="1.7" />
            </svg> :
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.55" aria-hidden="true">
              <rect x="6.15" y="2.75" width="11.7" height="18.5" rx="2.1" /><circle cx="12" cy="8" r="1.75" /><circle cx="12" cy="15.35" r="3.4" />
            </svg>}
        </span>
        <span className="cc-speaker-node-name">{t(speaker)}</span>
      </>;
      if (adjustments) return <label key={id} className={className} style={style}>
        {content}
        <span className={`cc-channel-level${focused === id && adjustments.editing ? " is-editing" : ""}`}>
          <input type="range" aria-label={t(speaker)} data-speaker-target={id} data-aster-navigation
            disabled={adjustments.unavailable?.[channel]} min="0" max="100" value={adjustments.levels[channel]} onFocus={() => onFocus(id)}
            onChange={event => adjustments.change(channel, Number(event.currentTarget.value))} />
          <output>{adjustments.unavailable?.[channel] ? "—" : adjustments.levels[channel] + "%"}</output>
        </span>
      </label>;
      return <button type="button" className={className} data-speaker-target={id} key={id} aria-label={t(speaker)} style={style}
        onFocus={() => onFocus(id)} onClick={() => { onFocus(id); onPlay?.(channel); }}>{content}</button>;
    })}
  </div>;
}
