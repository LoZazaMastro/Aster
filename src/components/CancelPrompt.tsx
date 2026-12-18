import { AnimatePresence, motion, useIsPresent, useReducedMotion } from "motion/react";
import { useEffect, useRef } from "react";
import { createPortal } from "react-dom";
import { ease, screenEntryDuration } from "../motion";
import { t } from "../i18n";
import { cancelInstall, gameById, useStore } from "../store";
import { size } from "../util";
import { AccountCard } from "./AccountCard";
import { canStopLauncherWait, stopLauncherWaitPrompt } from "../storeInstall";

/** Asks before throwing a download away, with Aster's standard confirmation card.
 *  Going on is the default: that's what costs nothing. */
export function CancelPrompt() {
  const id = useStore((s) => s.cancelAsk);
  const install = useStore((s) => (s.cancelAsk ? s.installs[s.cancelAsk] : undefined));
  const game = gameById(id);
  const open = !!id && !!install && !!game;
  const reduced = useReducedMotion();
  const keep = () => useStore.setState({ cancelAsk: null });
  const discard = () => {
    keep();
    if (game) cancelInstall(game);
  };

  useEffect(() => {
    // The download finished or failed while the question was up.
    if (id && !install) keep();
  }, [id, install?.id]); // eslint-disable-line react-hooks/exhaustive-deps

  // The last question stays on screen while it fades out: never a cut.
  const shown = useRef<{ id: string; name: string; downloaded: number; launcher?: ReturnType<typeof stopLauncherWaitPrompt> } | null>(null);
  if (open) shown.current = { id: game.id, name: game.name, downloaded: install.downloaded,
    launcher: canStopLauncherWait(game, install) ? stopLauncherWaitPrompt(game.source) : undefined };
  const last = shown.current;
  const host = document.querySelector(".app") ?? document.body;
  return createPortal(<AnimatePresence>
    {open && last && <motion.div key={`cancel-${last.id}`} style={{ position: "absolute", inset: 0, zIndex: 40 }}
      initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
      transition={{ duration: reduced ? 0 : screenEntryDuration, ease }}>
      <CancelCard name={last.name} downloaded={last.downloaded} launcher={last.launcher} keep={keep} discard={discard} />
    </motion.div>}
  </AnimatePresence>, host);
}

function CancelCard({ name, downloaded, launcher, keep, discard }: {
  name: string; downloaded: number; launcher?: ReturnType<typeof stopLauncherWaitPrompt>; keep: () => void; discard: () => void;
}) {
  // Fading out, the card no longer takes input.
  const present = useIsPresent();
  return <AccountCard role="alertdialog" active={present} service={name} title={launcher?.title ?? t("Cancel download?")}
    intro={launcher?.description ?? t("About {size} of downloaded data will be discarded.", { size: size(downloaded) })}
    initialAction="keep" onClose={keep} actions={[
      { id: "keep", icon: "installed", label: t(launcher ? "No" : "Keep downloading"), run: keep },
      { id: "cancel", icon: "cancel", label: t(launcher ? "Yes" : "Cancel download"), run: discard },
    ]} />;
}
