import { useReducedMotion } from "motion/react";
import { useEffect, useState, type ReactNode } from "react";
import { AsterEye, type EyeLook, type EyeMood } from "../components/AsterEye";

type Props = {
  /** What Aster says. A plain string is revealed word by word; a node appears at once. */
  children: ReactNode;
  title?: ReactNode;
  /** Mood once the line is said; while speaking Aster looks at its bubble. */
  mood?: EyeMood;
  look?: EyeLook;
  /** Text actions under the line (ui Button variant="text"). */
  actions?: ReactNode;
  /** Where the eye sits: start (left of the bubble) or end. */
  side?: "start" | "end";
  className?: string;
  /** Announce the line to screen readers (polite). */
  live?: boolean;
};

const WORD_MS = 45;

/** Aster, the eye of the «a», speaking in a bubble: guides, onboarding, tips, confirmations. */
export function AsterSpeech({ children, title, mood = "idle", look, actions, side = "start", className = "", live = true }: Props) {
  const reduced = useReducedMotion();
  const text = typeof children === "string" ? children : null;
  const words = text ? text.split(/(\s+)/) : null;
  const speaking = !reduced && !!words;
  const [done, setDone] = useState(!speaking);
  useEffect(() => {
    if (!speaking || !words) { setDone(true); return; }
    setDone(false);
    const id = window.setTimeout(() => setDone(true), words.length / 2 * WORD_MS + 260);
    return () => window.clearTimeout(id);
  }, [text, speaking]); // eslint-disable-line react-hooks/exhaustive-deps
  const toward = { x: side === "start" ? .85 : -.85, y: -.15 };
  return <div className={`ui-speech${side === "end" ? " is-end" : ""}${className ? " " + className : ""}`}>
    <span className="ui-speech-eye"><AsterEye mood={done ? mood : "look"} look={done ? look : toward} /></span>
    <div className="ui-speech-bubble" role={live ? "status" : undefined} aria-live={live ? "polite" : undefined}>
      {title && <strong className="ui-speech-title">{title}</strong>}
      <p className="ui-speech-text">{words && speaking
        ? words.map((word, i) => <span key={i} className="ui-speech-word" style={{ "--i": Math.floor(i / 2) } as React.CSSProperties}>{word}</span>)
        : children}</p>
      {actions && <div className="ui-speech-actions">{actions}</div>}
    </div>
  </div>;
}
