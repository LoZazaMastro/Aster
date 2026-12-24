import { useEffect, useRef } from "react";
import { createPortal } from "react-dom";
import { checkAsterUpdate, installAsterUpdate, restartAster, useAsterUpdate } from "../asterUpdate";
import { locale, t } from "../i18n";
import { currentRightStick } from "../input";
import { gamesRunning, useStore } from "../store";
import { AccountCard, type AccountAction } from "./AccountCard";
import { AsterProgress } from "./AsterProgress";
import { ReleaseNotes } from "./ReleaseNotes";
import { SetupScroll } from "./SetupScroll";
import "./batch-dialog.css";
import "./aster-updates.css";

/** Settings → System → Aster updates: a popup with the newest release on GitHub, what it brings, and installing it.
 *  Andrea, 17 Dec: the same window as «Find and download missing themes», with the two choices side by side. */
export function AsterUpdates({ onClose }: { onClose: () => void }) {
  const { phase, release, current, share, installingFiles, asking, error } = useAsterUpdate();
  const gameOpen = useStore((state) => gamesRunning(state).length > 0);
  const notes = useRef<HTMLDivElement>(null);

  // Opening the popup is the check, unless an update is under way or done.
  useEffect(() => { void checkAsterUpdate(); }, []);

  // The right stick scrolls the notes at any time; Left/Right stay on the choices.
  useEffect(() => {
    let frame = 0;
    let last = performance.now();
    const tick = (now: number) => {
      const seconds = Math.min(.05, (now - last) / 1000);
      last = now;
      const { y } = currentRightStick();
      const box = notes.current;
      if (box && Math.abs(y) > .18 && !document.getElementById("steam-license")) {
        const strength = ((Math.abs(y) - .18) / .82) ** 1.4 * Math.sign(y);
        // Instant: the shared scroller scrolls smoothly, which would lag behind every frame of the stick.
        box.scrollBy({ top: strength * seconds * Math.max(520, box.clientHeight * 1.6), behavior: "instant" });
      }
      frame = requestAnimationFrame(tick);
    };
    frame = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(frame);
  }, []);

  const installing = phase === "installing";
  const checking = phase === "checking" || phase === "idle";
  const actions: AccountAction[] = [];
  // A running game blocks both: the installer replaces Aster's files and the restart closes Aster.
  const unlessPlaying = (run: () => void) => () => { if (!gameOpen) run(); };
  if (phase === "available") {
    actions.push({ id: "update", icon: "none", label: t("Update"), run: unlessPlaying(() => void installAsterUpdate()) });
    actions.push({ id: "later", icon: "none", label: t("I’ll do it later"), run: onClose });
  } else if (phase === "installed") {
    actions.push({ id: "restart", icon: "sync", label: t("Restart Aster"), run: unlessPlaying(() => void restartAster()) });
  } else if (phase === "error") {
    actions.push({ id: "retry", icon: "sync", label: t("Retry"), run: () => void (release ? installAsterUpdate() : checkAsterUpdate()) });
  }

  const status = checking ? t("Looking for Aster updates")
    : phase === "current" ? [t("Aster is up to date"), current && t("Version {version}", { version: current })].filter(Boolean).join(" · ")
    // The title already says an update is there: the line under it names the version and its date.
    : phase === "available" ? [`Aster ${release?.version ?? ""}`, published(release?.published)].filter(Boolean).join(" · ")
    : installing ? t("Aster stays open while the update installs.")
    : phase === "installed" ? t("Restart Aster to start using version {version}.", { version: release?.version ?? "" })
    : t("The update didn’t go through");
  const blocked = gameOpen && (phase === "available" || phase === "installed");
  const showNotes = !!release?.notes.trim() && phase !== "current" && !checking;
  const host = document.querySelector(".app") ?? document.body;

  return createPortal(<AccountCard compact className="batch-dialog-card aster-update-card" title={release && phase !== "current" && !checking ? t("New update available") : t("Aster updates")} actions={actions}
    actionsInRow feedback={(phase === "error" || phase === "installed") && error ? error : null} onClose={onClose}>
    <div className="batch-dialog-progress">
      {phase === "installed" ? <div className="batch-dialog-outcome" role="status">
        <span className="batch-dialog-check" aria-hidden="true">✓</span>
        <strong>{t("Update successful")}</strong>
        <p>{status}</p>
      </div> : <p role="status">{status}</p>}
      {(checking || installing) && <AsterProgress label={t("Aster updates")}
        total={installing ? 100 : undefined} value={installing ? Math.round(share * 100) : undefined} />}
      {installing && <p className="batch-dialog-summary">{asking ? t("Waiting for your permission in the Windows prompt…")
        : <>{installingFiles ? t("Installing") : t("Downloading…")} · {Math.round(share * 100)}%</>}</p>}
      {blocked && <p className="batch-dialog-summary">{t("Close the game first, then update")}</p>}
    </div>
    {showNotes && <section className="aster-update-notes" aria-label={t("What’s new")}>
      <h3>{t("What’s new")}</h3>
      <div className="aster-update-notes-card">
        <SetupScroll label={t("What’s new")} className="aster-update-notes-scroll" viewportRef={notes}>
          <ReleaseNotes markdown={release!.notes} />
        </SetupScroll>
      </div>
    </section>}
  </AccountCard>, host);
}

function published(iso?: string | null) {
  const date = iso ? new Date(iso) : null;
  if (!date || Number.isNaN(date.getTime())) return null;
  return t("Released on {date}", { date: new Intl.DateTimeFormat(locale(), { dateStyle: "long" }).format(date) });
}
