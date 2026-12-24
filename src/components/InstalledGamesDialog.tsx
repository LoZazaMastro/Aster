import { useSurfaceDialog } from "../surface";
import { AnimatePresence, motion, useIsPresent, useReducedMotion } from "motion/react";
import { useEffect, useId, useMemo, useRef, useState } from "react";
import { api, type InstalledDrive } from "../api";

import { errorText, locale, t } from "../i18n";
import { Layer, useInput } from "../input";
import { ease, screenEntryDuration } from "../motion";
import { isGame, uninstall, useStore } from "../store";
import type { Game } from "../types";
import { size } from "../util";
import { ActionConfirmation } from "./ActionConfirmation";
import { AsterIcon } from "./AsterIcon";
import { AsterLoader } from "./AsterLoader";
import { backdropDismiss } from "./backdropDismiss";

import { HintBar, type Hint } from "./Hints";
import { Img } from "./Img";
import { PanelList, type PanelRow } from "./PanelList";
import { SettingsShortcutIcon } from "./SettingsShortcutIcon";
import "./action-confirmation.css";
import "./store-install-dialog.css";
import "./installed-games-dialog.css";

/** Games Aster can remove: its own installs, and those of stores whose uninstaller it can start
 *  (uninstall.rs). A game added by hand, or one from a launcher Aster can't drive, stays. */
const canUninstall = (game: Game) => game.managedInstall || ["steam", "xbox", "gog", "battlenet", "itch", "ea", "ubisoft", "epic"].includes(game.source);

/** `C:` for a folder or a drive root. */
const driveOf = (path?: string | null) => /^[a-z]:/i.test(path ?? "") ? path!.slice(0, 2).toUpperCase() : null;

/** Drive space the way Steam shows it: terabytes once a drive is that big. */
function space(bytes: number) {
  if (bytes < 1024 ** 4) return size(bytes);
  const n = (bytes / 1024 ** 4).toLocaleString(locale(), { minimumFractionDigits: 1, maximumFractionDigits: 1 });
  return t("{n} TB", { n });
}

/** Settings › Library › Manage installed games: one drive at a time, its installed games with
 *  their size, and the ones selected uninstalled together after one confirmation. */
export function InstalledGamesDialog({ onClose }: { onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const titleId = useId();
  const present = useIsPresent();
  const reduced = useReducedMotion();
  const games = useStore((state) => state.games);

  const [drives, setDrives] = useState<InstalledDrive[]>();
  const [failed, setFailed] = useState<string>();
  const [drive, setDrive] = useState<string>();
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  const [step, setStep] = useState<"uninstall" | null>(null);
  // Like every other Aster popup, the card fades in with its content already there: swapping the
  // loader for the list during the fade made WebView2 drop the fade, so the card vanished and came
  // back. The drives normally arrive within a few frames; after a second the loader shows instead.
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    const timer = window.setTimeout(() => setSlow(true), 1000);
    return () => window.clearTimeout(timer);
  }, []);

  useSurfaceDialog(dialog);

  const installed = useMemo(() => games.filter((game) => game.installed && isGame(game) && driveOf(game.installDir))
    .sort((a, b) => (b.sizeBytes ?? 0) - (a.sizeBytes ?? 0) || a.name.localeCompare(b.name, locale())), [games]);
  // Free space changes with every move and uninstall, so it's read again whenever the library does.
  useEffect(() => {
    let live = true;
    api.installedDrives().then((list) => { if (live) { setDrives(list); setFailed(undefined); } },
      (error) => { if (live) setFailed(errorText(error)); });
    return () => { live = false; };
  }, [installed]);

  const withGames = (drives ?? []).filter((item) => installed.some((game) => driveOf(game.installDir) === driveOf(item.root)));
  const current = withGames.find((item) => item.root === drive) ?? withGames[0];
  const shown = installed.filter((game) => current && driveOf(game.installDir) === driveOf(current.root));
  const chosen = shown.filter((game) => selected.has(game.id));
  const removable = chosen.filter(canUninstall);
  const chosenBytes = chosen.reduce((sum, game) => sum + (game.sizeBytes ?? 0), 0);

  const toggle = (game: Game) => setSelected((old) => {
    const next = new Set(old);
    if (!next.delete(game.id)) next.add(game.id);
    return next;
  });
  const chooseDrive = (root: string) => { setDrive(root); setSelected(new Set()); };
  const close = () => { if (present && !step) onClose(); };
  const active = present && !step;

  useInput((action) => {
    if (action === "y" && removable.length) { setStep("uninstall"); return; }
    return false;
  }, Layer.modal + 1, active);
  // Keep what's behind the dialog from receiving input during the fade out.
  useInput(() => "silent", Layer.modal, !present);

  const rows: PanelRow[] = [];
  if (current) rows.push({
    id: "installed-drive", label: current.name, leading: <SettingsShortcutIcon id="installed-drive" />,
    detail: current.freeBytes != null && current.totalBytes != null
      ? t("{free} free of {total}", { free: space(current.freeBytes), total: space(current.totalBytes) }) : undefined,
    choice: {
      value: current.root, onSelect: chooseDrive, display: shown.length === 1 ? t("1 game") : t("{n} games", { n: shown.length }),
      options: withGames.map((item) => ({ id: item.root, label: item.name })),
    },
  });
  for (const game of shown) {
    const on = selected.has(game.id);
    rows.push({
      id: game.id, label: game.name,
      leading: <span className="installed-games-art" aria-hidden="true">
        <Img srcs={[...(game.art.squareCover ?? []), ...game.art.cover]} cacheLocalCover lazy fallback={<AsterIcon name="gamepad" />} />
      </span>,
      value: <>
        <span className="installed-games-size">{size(game.sizeBytes)}</span>
        <SettingsShortcutIcon id={on ? "game-checked" : "game-unchecked"} />
      </>,
      pressed: on, hint: on ? "Deselect" : "Select", run: () => toggle(game),
    });
  }
  const hints: Hint[] = [];
  if (removable.length) hints.push(["y", "Uninstall"]);
  const title = t("Manage installed games");
  const intro = chosen.length
    ? `${chosen.length === 1 ? t("1 selected") : t("{n} selected", { n: chosen.length })} · ${size(chosenBytes)}`
    : t("Select the games you want to uninstall.");
  const loading = !drives && !failed;
  const ready = !loading || slow;

  return <dialog ref={dialog} className="action-confirm store-install-dialog installed-games-dialog" aria-labelledby={titleId}
    onCancel={(event) => { event.preventDefault(); if (!step) close(); }}>
    {ready && <motion.div className="action-confirm-layer" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
      transition={{ duration: reduced ? 0 : screenEntryDuration, ease }}>
      <div className="keyflow store-install-scrim" {...backdropDismiss(() => { if (active) close(); })}>
        <div className="keyflow-card account-card account-card-compact store-install-card installed-games-card" inert={!active}
          aria-busy={loading || undefined} tabIndex={-1}>
          <header className="installed-games-heading">
            <h2 className="keyflow-title" id={titleId}>{title}</h2>
            <p className="keyflow-intro" aria-live="polite">{intro}</p>
          </header>
          {failed && <p className="keyflow-error" role="alert">{failed}</p>}
          {/* Mounted once the drives arrive (or after the wait), so the focus starts on the first game. */}
          <PanelList key={current ? "drives" : "waiting"} title={title} rows={rows} active={active} settingsRows syncFocus embedded themedScroll
            initialId={shown[0]?.id ?? "installed-drive"} onClose={close} extraHints={hints}>
            {loading && <AsterLoader variant="block" className="store-install-waiting" />}
            {!loading && !failed && !current && <p className="installed-games-empty" role="status">{t("No installed games")}</p>}
          </PanelList>
        </div>
      </div>
      <HintBar />
      <AnimatePresence>
        {step === "uninstall" && present && <ActionConfirmation key="uninstall"
          title={removable.length === 1 ? t("Uninstall {name}?", { name: removable[0].name }) : t("Uninstall {n} games?", { n: removable.length })}
          description={removable.every(game => game.source === "steam") ? t("This removes the selected games from this PC for everyone.") : removable.length === 1 ? t("Its files are removed from this PC. Steam and the other stores may ask you to confirm in their own window.") : t("Their files are removed from this PC. Steam and the other stores may ask you to confirm in their own window.")}
          confirmLabel={t("Uninstall")} icon="trash" priority={Layer.modal + 2} showCancel danger close={() => setStep(null)}
          confirm={() => {
            const list = removable;
            setStep(null);
            setSelected(new Set());
            void (async () => { for (const game of list) await uninstall(game); })();
          }} />}
      </AnimatePresence>
    </motion.div>}
  </dialog>;
}
