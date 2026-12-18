import { motion, useIsPresent, useReducedMotion } from "motion/react";
import { useEffect, useRef, useState } from "react";
import { openDiscordSection, openDiscordWeb } from "../discord";
import { t } from "../i18n";
import { Layer, useInput } from "../input";
import { sound } from "../sound";
import { useStore } from "../store";
import { AsterIcon } from "./AsterIcon";
import { useHints } from "./Hints";
import { SetupAction } from "./SetupAction";
import "./setup-streaming.css";

function useDiscordLogin() {
  const connected = useStore((state) => state.accounts?.discordLinked === true);
  return { connected, open: async () => { if (await openDiscordWeb()) sound.success(); } };
}

export function SetupDiscord({ onBack, onNext }: { onBack: () => void; onNext: () => void }) {
  const present = useIsPresent();
  const reducedMotion = useReducedMotion();
  const { connected, open } = useDiscordLogin();
  const [selectContinue, setSelectContinue] = useState(false);
  const nextButton = useRef<HTMLButtonElement>(null);
  const signInButton = useRef<HTMLButtonElement>(null);
  const next = connected || selectContinue;
  useEffect(() => {
    if (present && connected) nextButton.current?.focus({ preventScroll: true });
  }, [connected, present]);
  const moveFocus = (continueStep: boolean) => {
    setSelectContinue(continueStep);
    if (document.activeElement === signInButton.current || document.activeElement === nextButton.current) {
      (continueStep ? nextButton : signInButton).current?.focus({ preventScroll: true });
    }
  };
  useInput((action) => {
    if (action === "b") return onBack();
    if (action === "y") return onNext();
    if (action === "a") { if (next) onNext(); else void open(); return; }
    if (action === "up" || action === "left") return !connected && next ? moveFocus(false) : "edge";
    if (action === "down" || action === "right") return !next ? moveFocus(true) : "edge";
    return "silent";
  }, Layer.setup + 1, present);
  useHints([["a", "Select"], ["b", "Back"], ["y", "Skip", true]], Layer.setup + 1, present);
  return <section className="setup-extra setup-extra-streaming" aria-label="Discord" inert={!present}>
    <div className="setup-extra-heading">
      <span className="setup-streaming-illustration setup-discord-mark" aria-hidden="true"><AsterIcon name="discord" /></span>
      <h1>Discord</h1>
      <p>{t("Sign in to Discord to see your friends, messages and calls right in Aster.")}</p>
    </div>
    {connected ? <p className="setup-extra-saved" role="status">
      <motion.span aria-hidden="true" initial={reducedMotion ? false : { opacity: 0 }} animate={{ opacity: 1 }}>✓</motion.span>{t("Sign-in complete")}
    </p> : <div className="setup-streaming-pair">
      <SetupAction ref={signInButton} className="setup-streaming-website" focused={!next} onFocus={() => setSelectContinue(false)} onClick={() => void open()}>{t("Sign in to Discord")}</SetupAction>
    </div>}
    <div className="setup-extra-actions">
      <SetupAction ref={nextButton} focused={next} onFocus={() => setSelectContinue(true)} onClick={onNext}>{t("Continue")}</SetupAction>
    </div>
  </section>;
}

export function DiscordAccount({ active = true, onClose }: { active?: boolean; onClose: () => void }) {
  const connected = useStore((state) => state.accounts?.discordLinked === true);
  // The account lives in the Discord tab, not in Aster's settings: signed in, the row leads to Discord's
  // user settings there; signed out, to the tab's own sign-in (the QR code), so neither sign-in nor
  // log out is drawn here.
  useEffect(() => {
    if (!active) return;
    onClose();
    openDiscordSection(connected ? "settings" : "servers");
  }, [active]); // eslint-disable-line react-hooks/exhaustive-deps
  return null;
}
