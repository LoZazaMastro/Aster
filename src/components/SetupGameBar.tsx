import { motion, useIsPresent, useReducedMotion } from "motion/react";
import { useLayoutEffect, useRef, useState } from "react";
import { invoke } from "../asterApi";
import { t } from "../i18n";
import { Layer, useInput } from "../input";
import { ease, screenEntryDuration } from "../motion";
import { sound } from "../sound";
import { AsterLoader } from "./AsterLoader";
import { useHints } from "./Hints";
import { SetupAction } from "./SetupAction";
import "./setup-game-bar.css";

export function SetupControllerArt({ installer = false, back = false }: { installer?: boolean; back?: boolean }) {
  const reduced = useReducedMotion() || back;
  return <svg className="setup-game-bar-illustration" viewBox="0 0 188 92" fill="none" stroke="currentColor" strokeWidth="4" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    {/* Tabler device-gamepad-2, with Aster's Home dot. */}
    <g transform="translate(4 3) scale(3.6)" strokeWidth={1.25}>
      <path d="M12 5h3.5a5 5 0 0 1 0 10h-5.5l-4.015 4.227a2.3 2.3 0 0 1 -3.923 -2.035l1.634 -8.173a5 5 0 0 1 4.904 -4.019h3.4" />
      <path d="M14 15l4.07 4.284a2.3 2.3 0 0 0 3.925 -2.023l-1.6 -8.232" />
      <path d="M8 9v2M7 10h2M14 10h2" />
      <circle className="setup-game-bar-home" cx="12" cy="7.6" r="1.3" />
    </g>
    <path d="M105 48h10m-4-4 4 4-4 4" />
    {installer ? <>
      <path d="M156 16q11 7 25 8v17q0 23-25 34-25-11-25-34V24q14-1 25-8Z" />
      {/* Tabler pointer. Keep the arrow the same neutral ink as the shield. */}
      <motion.g initial={reduced ? false : { x: 3, y: 3 }} animate={{ x: 0, y: 0 }}
        transition={{ delay: .28, duration: screenEntryDuration, ease }}>
        <path transform="translate(137.4 25.4) scale(1.55)" fill="currentColor" strokeWidth=".85"
          d="M7.904 17.563a1.2 1.2 0 0 0 2.228 .308l2.09 -3.093l4.907 4.907a1.067 1.067 0 0 0 1.509 0l1.047 -1.047a1.067 1.067 0 0 0 0 -1.509l-4.907 -4.907l3.113 -2.09a1.2 1.2 0 0 0 -.309 -2.228l-13.582 -3.904l3.904 13.563Z" />
      </motion.g>
    </> : <>
      <rect x="129" y="34" width="54" height="28" rx="14" />
      <motion.circle className="setup-game-bar-toggle" cx="142" cy="48" r="7" stroke="none"
        initial={reduced ? false : { x: 28 }} animate={{ x: 0 }}
        transition={{ delay: reduced ? 0 : .28, duration: reduced ? 0 : screenEntryDuration, ease }} />
    </>}
  </svg>;
}

export function SetupGameBar({ onBack, onNext, back = false }: { onBack: () => void; onNext: () => void; back?: boolean }) {
  const present = useIsPresent();
  const [selected, select] = useState<"open" | "continue">(back ? "continue" : "open");
  const [state, setState] = useState<"idle" | "opening" | "opened" | "failed">("idle");
  const pending = useRef(false);
  const root = useRef<HTMLElement>(null);
  const busy = state === "opening";
  const opened = state === "opened";
  const priority = Layer.setup + 1;

  async function openSettings() {
    if (!present || pending.current) return;
    pending.current = true;
    setState("opening");
    try {
      await invoke("open_game_bar_settings");
      sound.success();
      select("continue");
      setState("opened");
    } catch {
      setState("failed");
    } finally {
      pending.current = false;
    }
  }

  useLayoutEffect(() => {
    if (present && !busy) root.current?.querySelector<HTMLButtonElement>(".setup-action.is-focused")?.focus({ preventScroll: true });
  }, [busy, present, selected]);

  useInput((key, repeat) => {
    if (busy || pending.current || repeat) return "silent";
    if (key === "b") return onBack();
    if (key === "y") return onNext();
    if (key === "a") return selected === "open" ? void openSettings() : onNext();
    if (key === "up" && selected === "continue") return select("open");
    if (key === "down" && selected === "open") return select("continue");
    if (key === "up" || key === "down" || key === "left" || key === "right") return "edge";
    return "silent";
  }, priority, present);
  useHints(busy ? [] : [["a", "Select"], ["b", "Back"], ["y", "Skip", true]], priority, present);

  return <section ref={root} className="setup-extra setup-game-bar" inert={!present} aria-labelledby="setup-game-bar-title">
    <div className="setup-extra-heading">
      <SetupControllerArt back={back} />
      <h1 id="setup-game-bar-title">{t("Xbox Game Bar")}</h1>
      <div className="setup-game-bar-copy">
        <p>{t("Turn off ‘Allow your controller to open Game Bar’ so the Home button opens Aster’s Control Center.")}</p>
        <p>{t("Manage windows, audio and performance there with your controller.")}</p>
        <p>{t("Then close Windows Settings and choose Continue.")}</p>
      </div>
    </div>
    <div className="setup-extra-actions">
      <SetupAction focused={selected === "open"} disabled={busy} onFocus={() => select("open")} onClick={() => void openSettings()}>
        {t("Disable it now")}
      </SetupAction>
      <SetupAction focused={selected === "continue"} disabled={busy} onFocus={() => select("continue")} onClick={onNext}>
        {t("Continue")}
      </SetupAction>
    </div>
    <div className="setup-game-bar-status" aria-live="polite">
      {busy && <AsterLoader label={t("Opening Game Bar settings…")} />}
      {opened && <p className="setup-extra-saved"><span aria-hidden="true">✓</span>{t("Game Bar settings opened.")}</p>}
      {state === "failed" && <p className="setup-extra-status is-error">{t("Could not open Game Bar settings. Open Gaming › Game Bar in Windows Settings.")}</p>}
    </div>
  </section>;
}
