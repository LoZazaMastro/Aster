import { AnimatePresence, motion, useIsPresent, useReducedMotion } from "motion/react";
import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { homeShortcutIndex } from "../homeShortcut";
import { t } from "../i18n";
import { Layer, useHomeShortcut, useInput, usePadProfile } from "../input";
import { ease, screenEntryDuration } from "../motion";
import type { PadProfile } from "../padProfiles";
import { padShortcutsNoteWantsTurn, padShortcutsSeen, rememberPadShortcuts } from "../padShortcutsNote";
import { useStartupTurn } from "../startupSheets";
import { gamesRunning, setupDone, useStore } from "../store";
import { useSurfaceDialog } from "../surface";
import { AccountCard } from "./AccountCard";
import { GlyphMark, HomeShortcutGlyph, PadControlShortcutGlyph, type Button } from "./Glyph";
import { HintBar, useHints } from "./Hints";
import { SetupAction } from "./SetupAction";
import "./action-confirmation.css";
import "./pad-shortcuts.css";

/** With no controller connected the marks are an Xbox pad's, the most common one. */
const XBOX_PAD: PadProfile = { family: "xbox", model: null, home: "xbox" };

/** Every shortcut the controller has outside Aster's own screens, as a table: what it does, and the buttons.
 *  A new one is added here and shows in setup, in the note after an update and in Devices. */
export function PadShortcutList({ still = false }: { still?: boolean }) {
  const connected = usePadProfile();
  const profile = connected.family === "generic" && connected.model === null ? XBOX_PAD : connected;
  const shortcut = homeShortcutIndex(useHomeShortcut() ?? 0);
  const reduced = useReducedMotion() || still;
  const mark = (b: Button) => <GlyphMark b={b} size={1.3} device="pad" profile={profile} />;
  const home = shortcut > 0 ? <HomeShortcutGlyph profile={profile} index={shortcut} size={1.3} /> : mark("home");
  const rows: [string, ReactNode, string, string][] = [
    ["panel", home, t("Control Center"), t("Opens over any game.")],
    ["windows", <>{home}<small>{t("hold")}</small></>, t("Window dashboard"), t("Move between open games and apps.")],
    ["volume", <>{home}<span>+</span>{mark("lt")}{mark("rt")}</>, t("Volume"), t("Lowers and raises the volume. Hold to keep going.")],
    ["pointer", <PadControlShortcutGlyph profile={profile} index={shortcut} size={1.3} />, t("Mouse and keyboard"),
      t("Turns the controller into a mouse and keyboard for the window in front. Press again to go back.")],
  ];
  return <table className="pad-shortcuts">
    <tbody>
      {rows.map(([id, glyphs, name, text], n) => <motion.tr key={id}
        initial={reduced ? false : { opacity: 0 }} animate={{ opacity: 1 }}
        transition={{ delay: reduced ? 0 : .1 + n * .06, duration: reduced ? 0 : screenEntryDuration, ease }}>
        <th scope="row">{name}<span>{text}</span></th>
        <td><span className="pad-shortcut-keys">{glyphs}</span></td>
      </motion.tr>)}
    </tbody>
  </table>;
}

export function SetupPadShortcuts({ onBack, onNext, back = false }: { onBack: () => void; onNext: () => void; back?: boolean }) {
  const present = useIsPresent();
  const root = useRef<HTMLElement>(null);
  const priority = Layer.setup + 1;
  useLayoutEffect(() => {
    if (present) root.current?.querySelector<HTMLButtonElement>(".setup-action")?.focus({ preventScroll: true });
  }, [present]);
  // Whoever sees them here never gets the sheet after an update.
  useEffect(rememberPadShortcuts, []);
  useInput((key, repeat) => {
    if (repeat) return "silent";
    if (key === "b") return onBack();
    if (key === "a") return onNext();
    if (key === "up" || key === "down" || key === "left" || key === "right") return "edge";
    return "silent";
  }, priority, present);
  useHints([["a", "Continue"], ["b", "Back"]], priority, present);

  return <section ref={root} className="setup-extra setup-game-bar setup-pad-shortcuts" inert={!present} aria-labelledby="setup-pad-shortcuts-title">
    <div className="setup-extra-heading">
      <h1 id="setup-pad-shortcuts-title">{t("Controller shortcuts")}</h1>
      <div className="setup-game-bar-copy"><p>{t("They work everywhere, in games too.")}</p></div>
    </div>
    <PadShortcutList still={back} />
    <div className="setup-extra-actions">
      <SetupAction focused onClick={onNext}>{t("Continue")}</SetupAction>
    </div>
  </section>;
}

/** The same shortcuts in a sheet, in the card of Aster's confirmations: once after an update, and from
 *  Settings › Devices at any time. A and B both close it. */
export function PadShortcutsSheet({ close, priority = Layer.modal + 1 }: { close: () => void; priority?: number }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const settled = useRef(false);
  const present = useIsPresent();
  const reduced = useReducedMotion();
  useSurfaceDialog(dialog, ".keyflow-step.is-focused");
  // Keep what is behind the sheet from taking input while it fades out.
  useInput(() => "silent", priority, !present);
  // The row or the card that had the focus gets it back once the sheet is gone.
  const [opener] = useState(() => document.activeElement);
  useLayoutEffect(() => () => {
    requestAnimationFrame(() => {
      if (opener instanceof HTMLElement && opener.isConnected && !document.querySelector("dialog:modal")) opener.focus({ preventScroll: true });
    });
  }, [opener]);
  const finish = () => {
    if (!present || settled.current) return;
    settled.current = true;
    close();
  };
  const title = t("Controller shortcuts");
  return <dialog ref={dialog} className="action-confirm" aria-label={title}
    onCancel={(event) => { event.preventDefault(); finish(); }}>
    <motion.div className="action-confirm-layer" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
      transition={{ duration: reduced ? 0 : screenEntryDuration, ease }}>
      <AccountCard role="alertdialog" className="pad-shortcuts-card" active={present} inputPriority={priority}
        title={title} intro={t("They work everywhere, in games too.")}
        onClose={finish} backLabel="Close" actions={[{ id: "ok", icon: "check", label: t("OK"), run: finish }]}>
        <PadShortcutList />
      </AccountCard>
      <HintBar />
    </motion.div>
  </dialog>;
}

/** Whoever had Aster before the shortcuts were listed in setup sees them once, after the startup animation and
 *  after the Steam offer when there is one, never over a setup, an update, a launch or a game. */
export function PadShortcutsNote({ ready }: { ready: boolean }) {
  // A new install has not finished setup yet: it meets the shortcuts there.
  const [due, setDue] = useState(() => setupDone() && !padShortcutsSeen());
  const [open, setOpen] = useState(false);
  const blocked = useStore((state) => state.setupStep !== null || state.launching !== null || gamesRunning(state).length > 0
    || !!state.emulationSetupCount || !!state.consoleOffer || state.updateOffer !== null || state.updating !== null);
  const turn = useStartupTurn("pad-shortcuts", padShortcutsNoteWantsTurn({ due, ready, blocked, open }));
  useEffect(() => {
    if (!turn || open) return;
    // Setup, run again from Settings in the meantime, has already shown them.
    if (!padShortcutsSeen()) {
      rememberPadShortcuts();
      setOpen(true);
    }
    setDue(false);
  }, [turn, open]);
  return <AnimatePresence>{open && <PadShortcutsSheet key="pad-shortcuts" priority={Layer.modal + 2} close={() => setOpen(false)} />}</AnimatePresence>;
}
