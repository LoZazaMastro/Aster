import { AnimatePresence } from "motion/react";
import { useEffect, useState } from "react";
import { api, isTauri } from "../api";
import { errorText, t } from "../i18n";
import { useStartupTurn } from "../startupSheets";
import { gamesRunning, rescan, toast, useStore } from "../store";
import { AccountCard } from "./AccountCard";

const SEEN = "aster.xboxSignInOffered";

function offered() {
  try { return localStorage.getItem(SEEN) === "1"; } catch { return true; }
}

function remember() {
  try { localStorage.setItem(SEEN, "1"); } catch { /* asked again next start at most */ }
}

/** Andrea, 23 Dec: whoever signed in to Xbox before 1.1.1 is offered the new sign-in once, as Steam's QR was
 *  (SteamQrOffer.tsx): after the startup animation, never over a game, a launch or the setup. Microsoft lists
 *  the games bought and never started only to that sign-in. «Not now» ends it; signing out and in gives it too. */
export function XboxSignInOffer({ ready }: { ready: boolean }) {
  const [wanted, setWanted] = useState(false);
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Decided once, with the accounts Aster started with.
  const accountsRead = useStore((state) => state.accounts != null);
  const [atStartup, setAtStartup] = useState<boolean>();
  useEffect(() => {
    if (!ready || !accountsRead || atStartup !== undefined) return;
    const again = !!useStore.getState().accounts?.xboxSignInAgain;
    setAtStartup(again);
    if (isTauri && again && !offered()) setWanted(true);
  }, [ready, accountsRead, atStartup]);
  const quiet = useStore((state) => state.setupStep === null && !state.launching && gamesRunning(state).length === 0
    && !state.emulationSetupCount && !state.consoleOffer && state.updateOffer === null && state.updating === null);
  const turn = useStartupTurn("xbox-sign-in-offer", wanted);
  useEffect(() => {
    if (wanted && quiet && turn && !open) {
      if (!useStore.getState().accounts?.xboxSignInAgain) { setWanted(false); return; }
      remember();
      setOpen(true);
    }
  }, [wanted, quiet, turn, open]);

  const close = () => { setOpen(false); setWanted(false); };
  const signIn = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      useStore.setState({ accounts: await api.xboxSignIn() });
      toast(t("{service} connected", { service: "XBOX" }), "good");
      rescan(true);
      close();
    } catch (reason) {
      setError(errorText(reason));
    } finally {
      setBusy(false);
    }
  };
  return <AnimatePresence>{open && <AccountCard key="xbox-sign-in-offer" service="XBOX" title={t("Sign in to Xbox again")}
    intro={t("Sign in once more on Microsoft's page and Aster lists every PC game you bought on Xbox, even the ones you never started.")}
    steps={[t("A Microsoft window opens above Aster"), t("Sign in and confirm on Microsoft's page"), t("The window closes by itself when you're in")]}
    busy={busy} feedback={error} onClose={close}
    actions={[
      { id: "signin", icon: "signin", label: busy ? t("Finish signing in in the {service} window…", { service: "XBOX" }) : t("Sign in with Microsoft"), run: () => void signIn(), pending: busy },
      { id: "later", icon: "none", label: t("Not now"), run: close },
    ]} />}</AnimatePresence>;
}
