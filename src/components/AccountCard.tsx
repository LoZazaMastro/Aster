import { AsterLoader } from "./AsterLoader";
import { backdropDismiss } from "./backdropDismiss";
import { CancelIcon } from "./ShortcutGlyph";
import { motion } from "motion/react";
import { useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { Layer, useInput } from "../input";
import { panelEntry, usePanelEntry } from "../panelMotion";
import { ease, screenEntryDuration } from "../motion";
import { AsterIcon } from "./AsterIcon";
import { ScrollingText } from "./ScrollingText";
import { useHints, type Hint } from "./Hints";

type Icon = "signin" | "sync" | "signout" | "back" | "check" | "play" | "pause" | "installed" | "library" | "folder" | "adjustments" | "circle" | "circleCheck";
const icons: Record<Icon, ReactNode> = {
  signin: <path d="M10 17l5-5-5-5M15 12H3M14 4h5a1 1 0 0 1 1 1v14a1 1 0 0 1-1 1h-5" />,
  sync: <path d="M20 11a8 8 0 1 0-2.3 5.7M20 4v7h-7" />,
  signout: <path d="M15 4h4v16h-4M10 8l-4 4 4 4M6 12h10" />,
  back: <path d="M15 6l-6 6 6 6" />,
  check: <path d="m5 12 4 4L19 6" />,
  play: <path d="M7 4v16l13 -8z" />,
  pause: <path d="M9 5v14M15 5v14" />,
  installed: <path d="M12 3v11m-4-4 4 4 4-4M4 16v3a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1v-3" />,
  library: <path d="M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4zM14 14h6v6h-6z" />,
  // Tabler «folder» and «adjustments-horizontal» (E33).
  // Tabler «circle» and «circle-check»: one choice among several, not taken and taken.
  circle: <path d="M3 12a9 9 0 1 0 18 0a9 9 0 1 0 -18 0" />,
  circleCheck: <path d="M3 12a9 9 0 1 0 18 0a9 9 0 1 0 -18 0M9 12l2 2l4 -4" />,
  folder: <path d="M5 4h4l3 3h7a2 2 0 0 1 2 2v8a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-11a2 2 0 0 1 2 -2" />,
  adjustments: <path d="M12 6a2 2 0 1 0 4 0a2 2 0 1 0 -4 0M4 6h8M16 6h4M6 12a2 2 0 1 0 4 0a2 2 0 1 0 -4 0M4 12h2M10 12h10M15 18a2 2 0 1 0 4 0a2 2 0 1 0 -4 0M4 18h11M19 18h1" />,
};

/** "none": a text-only choice, as in Aster updates (Andrea, 17 Dec). */
export type AccountAction = { id: string; icon: Icon | "trash" | "cancel" | "none"; label: string; run: () => void; pending?: boolean; danger?: boolean;
  /** One line that slides when it is too long, instead of wrapping (Andrea, 22 Dec). */
  scroll?: boolean;
  /** An on/off choice: the switch of the Settings at the end of the row. */
  checked?: boolean };
export function AccountCard({
  service, title, intro, introScroll = false, status, connected, steps, actions, busy = false,
  active = true, feedback, children, artwork, instructions, statusMark, backHint = true, onEntered, onClose, className,
  role = "dialog", backLabel = "Back", compact = false, immediate = false, initialAction, selectAction, inputPriority = Layer.modal, actionsInRow = false,
}: {
  service?: string;
  title: string;
  intro?: string;
  /** One line that slides when too long (a path), instead of wrapping or being cut. */
  introScroll?: boolean;
  status?: string;
  connected?: boolean;
  steps?: readonly string[];
  actions: readonly AccountAction[];
  busy?: boolean;
  active?: boolean;
  feedback?: string | null;
  children?: ReactNode;
  artwork?: ReactNode;
  instructions?: ReactNode;
  statusMark?: ReactNode;
  className?: string;
  backHint?: boolean;
  backLabel?: string;
  role?: "dialog" | "alertdialog";
  compact?: boolean;
  immediate?: boolean;
  initialAction?: string;
  /** Moves the selection to this action when it becomes one: «Retry» once a sign-in fails. */
  selectAction?: string;
  inputPriority?: number;
  /** The choices sit side by side and Left/Right move between them (Andrea, 17 Dec: «uno a sinistra e uno a destra»). */
  actionsInRow?: boolean;
  onEntered?: () => void;
  onClose: () => void;
}) {
  const animateEntry = usePanelEntry();
  const heading = useId();
  const description = useId();
  const card = useRef<HTMLDivElement>(null);
  // The selection follows the action, not its place: a button added above or below never hands
  // the selection to a different action. The place is used only once the selected action is gone.
  const [selected, setSelected] = useState(() => (actions.find(action => action.id === initialAction) ?? actions[0])?.id);
  const place = useRef(0);
  const found = actions.findIndex(action => action.id === selected);
  const i = found >= 0 ? found : Math.max(0, Math.min(place.current, actions.length - 1));
  place.current = i;
  const setIndex = (position: number) => setSelected(actions[position]?.id);
  const offered = !!selectAction && actions.some(action => action.id === selectAction);
  useLayoutEffect(() => {
    if (offered) setSelected(selectAction);
  }, [offered, selectAction]);
  const confirmation = role === "alertdialog";
  const compactLayout = confirmation || compact;
  const selectedAction = actions[i]?.id;
  const focusAction = (position: number) => {
    setIndex(position);
    card.current?.querySelectorAll<HTMLButtonElement>(".keyflow-step")[position]?.focus({ preventScroll: true });
  };
  useLayoutEffect(() => {
    if (!active) return;
    const previous = document.activeElement;
    return () => {
      requestAnimationFrame(() => {
        if (!card.current && previous instanceof HTMLElement && previous.isConnected && !document.activeElement?.closest('[aria-modal="true"]')) {
          previous.focus({ preventScroll: true });
        }
      });
    };
  }, [active]);
  useLayoutEffect(() => {
    if (!active) return;
    const target = busy ? card.current : card.current?.querySelector<HTMLButtonElement>(".keyflow-step.is-focused") ?? card.current;
    target?.focus({ preventScroll: true });
  }, [active, busy, selectedAction]);

  useInput((action) => {
    if (busy) return "silent";
    if (action === "b") return onClose();
    if (action === "a") return actions[i] ? actions[i].run() : "silent";
    const back = actionsInRow ? "left" : "up", forward = actionsInRow ? "right" : "down";
    if (action !== back && action !== forward) return "silent";
    const next = i + (action === back ? -1 : 1);
    return next >= 0 && next < actions.length ? focusAction(next) : "edge";
  }, inputPriority, active);
  const hints: Hint[] = [];
  if (!busy && actions.length) hints.push(["a", "Select"]);
  if (!busy && backHint) hints.push(["b", backLabel]);
  useHints(hints, inputPriority, active);

  const copy = <>
    {service && <div className="eyebrow">{service}</div>}
    <h2 id={heading} className="keyflow-title">{title}</h2>
    {intro && <p id={description} className="keyflow-intro">{introScroll ? <ScrollingText text={intro} /> : intro}</p>}
    {instructions}
  </>;

  // Andrea, 10 Dec: inside AnimatePresence the dimmed background fades out with the card, never after it at once.
  return <motion.div className="keyflow" initial={false} exit={{ opacity: animateEntry && !immediate ? 0 : 1 }}
    transition={{ duration: animateEntry && !immediate ? screenEntryDuration : 0, ease }}
    {...backdropDismiss(() => { if (active && !busy) onClose(); })}>
    <motion.div ref={card} className={`keyflow-card account-card${artwork ? " music-account-card" : ""}${compactLayout ? " account-card-compact" : ""}${className ? ` ${className}` : ""}`} role={role} aria-labelledby={heading}
      aria-describedby={confirmation && intro ? description : undefined} aria-modal={active || undefined}
      inert={!active} aria-busy={busy || undefined} data-account={service} tabIndex={-1}
      onKeyDown={(event) => {
        if (event.key !== "Tab" || !active) return;
        event.preventDefault();
        event.stopPropagation();
        const controls = [...event.currentTarget.querySelectorAll<HTMLElement>(
          'button:not(:disabled), a[href], input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex="0"]'
        )].filter(element => !element.closest("[inert]") && element.getClientRects().length);
        if (!controls.length) return;
        const at = controls.indexOf(document.activeElement as HTMLElement);
        const next = event.shiftKey ? (at <= 0 ? controls.length - 1 : at - 1) : (at + 1) % controls.length;
        controls[next].focus({ preventScroll: true });
      }}
      {...panelEntry(animateEntry && !immediate)}
      onAnimationComplete={onEntered}>
      {artwork ? <div className="account-card-heading">{artwork}<div>{copy}</div></div> : copy}
      {!!steps?.length && <ol className="keyflow-howto">{steps.map((label) => <li key={label}>{label}</li>)}</ol>}
      {children}
      {(status || statusMark) && <div className={`keyflow-status ${connected ? "ok" : ""}`} role="status">{statusMark}{status}</div>}
      <div className={`keyflow-steps${actionsInRow ? " is-row" : ""}`}>
        {actions.map((action, position) => <button key={action.id} type="button" disabled={busy}
          role={action.checked === undefined ? undefined : "switch"} aria-checked={action.checked}
          className={`keyflow-step ${position === i ? "is-focused" : ""} ${action.danger || action.icon === "signout" || action.icon === "trash" ? "danger" : ""}`}
          onFocus={() => setIndex(position)}
          onClick={() => { setIndex(position); action.run(); }}>
          {action.icon === "none" ? null : action.icon === "cancel" ? <CancelIcon /> : action.icon === "trash" ? <AsterIcon name="trash" /> :
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">{icons[action.icon]}</svg>}
          {action.scroll ? <ScrollingText text={action.label} /> : action.label}
          {action.checked !== undefined && <span aria-hidden="true" className={`switch${action.checked ? " on" : ""}`}><span /></span>}
          {action.pending && <AsterLoader decorative className="is-trailing" />}
        </button>)}
      </div>
      {feedback && <div className="keyflow-error" role="alert">{feedback}</div>}
    </motion.div>
  </motion.div>;
}
