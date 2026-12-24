import { AnimatePresence, motion, useIsPresent, useReducedMotion } from "motion/react";
import { useRef, useState } from "react";
import { createPortal } from "react-dom";
import { ease, screenEntryDuration } from "../motion";
import { errorText, t } from "../i18n";
import { gameById, installThroughClient, installWithAccount, useStore } from "../store";
import { AccountCard } from "./AccountCard";

/** A Ubisoft game asked to install while no Ubisoft account is signed in to Aster: Aster installs it itself
 *  once signed in. Ubisoft Connect stays the way out, said openly, for whoever can't or won't sign in. */
export function StoreAccountPrompt() {
  const game = useStore((s) => (s.accountAsk ? gameById(s.accountAsk) : undefined));
  const reduced = useReducedMotion();
  const host = document.querySelector(".app") ?? document.body;
  return createPortal(<AnimatePresence>
    {game && <motion.div key={`account-${game.id}`} style={{ position: "absolute", inset: 0, zIndex: 40 }}
      initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
      transition={{ duration: reduced ? 0 : screenEntryDuration, ease }}>
      <Card id={game.id} name={game.name} />
    </motion.div>}
  </AnimatePresence>, host);
}

function Card({ id, name }: { id: string; name: string }) {
  // Fading out, the card no longer takes input.
  const present = useIsPresent();
  const running = useRef(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const close = () => { if (!running.current) useStore.setState({ accountAsk: null }); };
  const signIn = async () => {
    if (running.current) return;
    running.current = true;
    setBusy(true);
    setError("");
    try { await installWithAccount(id); }
    catch (reason) { setError(errorText(reason)); }
    finally { running.current = false; setBusy(false); }
  };
  return <AccountCard active={present} service={name} title={t("Sign in to {service}", { service: "Ubisoft" })}
    intro={t("Sign in with your Ubisoft account to let Aster install, update and repair games itself, without the Ubisoft Connect window.")}
    busy={busy} feedback={error} initialAction="signin" onClose={close} actions={[
      { id: "signin", icon: "signin", label: t("Sign in to install with Aster"), pending: busy, run: () => void signIn() },
      { id: "client", icon: "library", label: t("Open {store}", { store: "Ubisoft Connect" }), run: () => { if (!running.current) installThroughClient(id); } },
    ]} />;
}
