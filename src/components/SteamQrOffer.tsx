import { AnimatePresence } from "motion/react";
import { useEffect, useState } from "react";
import { api, isTauri } from "../api";
import { t } from "../i18n";
import { useStartupTurn } from "../startupSheets";
import { gamesRunning, useStore } from "../store";
import { steamDownloadsStatus } from "../steamDownloads";
import { SteamSignIn } from "./SteamSignIn";

const SEEN = "aster.steamQrOffered";

function offered() {
  try { return localStorage.getItem(SEEN) === "1"; } catch { return true; }
}

function remember() {
  try { localStorage.setItem(SEEN, "1"); } catch { /* asked again next start at most */ }
}

/** Andrea, 21 Dec: whoever signed in to Steam the old way (Steam's web page, before the QR sign-in) is offered
 *  the QR once, right after the startup animation, never over a game, a launch or the setup. «Not now» ends it
 *  for good; Settings › Accounts › Steam still has it. */
export function SteamQrOffer({ ready }: { ready: boolean }) {
  const [wanted, setWanted] = useState(false);
  const [open, setOpen] = useState(false);
  // Decided once, with the accounts Aster started with. A sign-in made later in the session waits for
  // the next start, so the offer never opens over the sheet the player has just used.
  const accountsRead = useStore((state) => state.accounts != null);
  const [atStartup, setAtStartup] = useState<boolean>();
  useEffect(() => {
    if (ready && accountsRead && atStartup === undefined) setAtStartup(!!useStore.getState().accounts?.steam.connected);
  }, [ready, accountsRead, atStartup]);
  const signedIn = atStartup === true;
  const quiet = useStore((state) => state.setupStep === null && !state.launching && gamesRunning(state).length === 0
    && !state.emulationSetupCount && !state.consoleOffer && state.updateOffer === null && state.updating === null);

  // Steam has answered whether there is something to offer.
  const [decided, setDecided] = useState(false);

  useEffect(() => {
    if (!isTauri || !ready || !signedIn) return;
    // Nothing left to offer: the reading only readies the Steam account sheet in Settings.
    if (offered()) { void steamDownloadsStatus().catch(() => {}); return; }
    let live = true;
    void steamDownloadsStatus().then((status) => {
      if (!live) return;
      // Already linked to this account: nothing to offer, now or later.
      if (status.linked && status.sameAccount) remember();
      else setWanted(true);
      setDecided(true);
    }, () => { if (live) setDecided(true); });
    return () => { live = false; };
  }, [ready, signedIn]);

  // One startup sheet at a time: the controller permission goes first. Until Steam answers, the sheets after
  // this one wait, so the offer never opens over one of them. That holds from the first moment the Home is
  // ready, before the accounts of this start have been looked at.
  const undecided = isTauri && ready && !offered() && (atStartup === undefined ? accountsRead : atStartup && !decided);
  const turn = useStartupTurn("steam-qr-offer", wanted || undecided);
  // Shown once, the first moment the Home is free; it stays open even if something else starts later.
  useEffect(() => {
    if (wanted && quiet && turn && !open) {
      // Signed out in the meantime: nothing to offer.
      if (!useStore.getState().accounts?.steam.connected) { setWanted(false); return; }
      remember();
      setOpen(true);
    }
  }, [wanted, quiet, turn, open]);

  const close = () => { setOpen(false); setWanted(false); };
  return <AnimatePresence>{open && <SteamSignIn key="steam-qr-offer" signInAnotherWay={api.steamSignIn}
    intro={t("Approve Aster once from the Steam app on your phone and it can install, update, check and move your Steam games without opening the Steam window.")}
    cancelLabel={t("Not now")}
    onChange={(next) => useStore.setState({ accounts: next })} onClose={close} />}</AnimatePresence>;
}
