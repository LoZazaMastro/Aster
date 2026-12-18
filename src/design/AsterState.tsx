import { useReducedMotion } from "motion/react";
import { useEffect, useState, type ReactNode } from "react";
import { AsterEye, type EyeLook, type EyeMood } from "../components/AsterEye";

export type AsterStateKind = "empty" | "error" | "success" | "info" | "guide";

/** First gesture, then the pose Aster keeps while the state stays on screen. */
const MOODS: Record<AsterStateKind, { first: EyeMood; rest: EyeMood; look?: EyeLook; ms: number }> = {
  empty: { first: "look", rest: "sleepy", look: { x: 0, y: .6 }, ms: 900 },
  error: { first: "no", rest: "look", look: { x: 0, y: .55 }, ms: 1250 },
  success: { first: "yes", rest: "happy", ms: 1250 },
  info: { first: "idle", rest: "idle", ms: 0 },
  guide: { first: "surprised", rest: "look", look: { x: 0, y: .8 }, ms: 500 },
};

type Props = {
  kind: AsterStateKind;
  title: ReactNode;
  icon?: ReactNode;
  body?: ReactNode;
  actions?: ReactNode;
  compact?: boolean;
  className?: string;
};

/** A whole-area state voiced by Aster: nothing here yet, something failed, done, or a pointer
 *  to what to do next. Not for waits: loading has its own Aster animation. */
export function AsterState({ kind, title, icon, body, actions, compact, className = "" }: Props) {
  const reduced = useReducedMotion();
  const plan = MOODS[kind];
  const customIcon = icon != null;
  const [settled, setSettled] = useState(reduced || plan.ms === 0);
  useEffect(() => {
    if (customIcon) return;
    if (reduced || plan.ms === 0) { setSettled(true); return; }
    setSettled(false);
    const id = window.setTimeout(() => setSettled(true), plan.ms);
    return () => window.clearTimeout(id);
  }, [kind, reduced, plan.ms, customIcon]);
  const mood = settled ? plan.rest : plan.first;
  return <div className={`ui-state is-${kind}${compact ? " is-compact" : ""}${className ? " " + className : ""}`}
    role={kind === "error" ? "alert" : "status"}>
    {icon ?? <AsterEye mood={mood} look={plan.look} />}
    <h2 className="ui-state-title">{title}</h2>
    {body && <p className="ui-state-body">{body}</p>}
    {actions && <div className="ui-state-actions">{actions}</div>}
  </div>;
}
