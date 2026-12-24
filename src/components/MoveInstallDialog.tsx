import { useSurfaceDialog } from "../surface";
import { AnimatePresence, motion, useIsPresent, useReducedMotion } from "motion/react";
import { useEffect, useId, useRef, useState } from "react";
import { api, type MoveDestination } from "../api";
import { moveGame } from "../gameMove";
import { errorText, t } from "../i18n";
import { Layer, useInput } from "../input";
import { ease, screenEntryDuration } from "../motion";
import { saveSettings, useStore } from "../store";
import type { Game } from "../types";
import { size } from "../util";
import { AsterIcon } from "./AsterIcon";
import { AsterLoader } from "./AsterLoader";
import { backdropDismiss } from "./backdropDismiss";
import { pcCoverSources } from "./Cover";
import { FolderPicker } from "./FolderPicker";
import { HintBar } from "./Hints";
import { Img } from "./Img";
import { PanelList, type PanelRow } from "./PanelList";
import { SettingsShortcutIcon } from "./SettingsShortcutIcon";
import { CancelIcon } from "./ShortcutGlyph";
import "./action-confirmation.css";
import "./store-install-dialog.css";

const normalized = (path: string) => path.replace(/\//g, "\\").replace(/\\+$/, "").toLowerCase();

/** Whether `inner` is `outer` or a folder inside it. */
function within(inner: string, outer: string) {
  const a = normalized(inner), b = normalized(outer);
  return a === b || a.startsWith(`${b}\\`);
}

/** Properties › Move install folder: the same card as Install options. Steam games move between Steam
 *  libraries (a new one is made on a drive without any), so they keep a dropdown of libraries. Games from
 *  Epic, GOG, Amazon and the ones Aster installed go in any folder: the destination opens Aster's folder
 *  picker, with the suggested folders one press away. The move then runs in the RS menu with the game's
 *  square cover, and on the game's page. */
export function MoveInstallDialog({ game, destinations: initial, onClose }: { game: Game; destinations?: MoveDestination[]; onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const layer = useRef<HTMLDivElement>(null);
  const titleId = useId();
  const gameId = useId();
  const settled = useRef(false);
  const freeRequest = useRef(0);
  const present = useIsPresent();
  const reduced = useReducedMotion();
  // Andrea, 21 Dec: «non mi fa scegliere la cartella, ma mi da solo una tendina come se fossero giochi Xbox o Steam!»
  const anyFolder = game.source !== "steam" && game.source !== "xbox";
  const lastFolder = useStore((state) => state.settings?.aster?.installFolder);
  const [destinations, setDestinations] = useState<MoveDestination[] | undefined>(initial);
  const [failed, setFailed] = useState<string>();
  const [path, setPath] = useState(initial?.[0]?.path ?? "");
  // A folder picked in the picker: its free space is read on its own.
  const [picked, setPicked] = useState<{ path: string; free: number | null | undefined }>();
  const [browsing, setBrowsing] = useState(false);

  useSurfaceDialog(dialog);
  useInput(() => "silent", Layer.modal, !present);

  // Free space changes all the time: read again when the card opens.
  useEffect(() => {
    let live = true;
    api.moveDestinations(game.id).then((list) => {
      if (!live || settled.current) return;
      setDestinations(list);
      setPath((current) => current && (list.some((item) => item.path === current) || anyFolder) ? current : list[0]?.path ?? "");
    }, (error) => { if (live && !settled.current) setFailed(errorText(error)); });
    return () => { live = false; freeRequest.current += 1; };
  }, [game.id, anyFolder]);

  const finish = (action: () => void) => {
    if (!present || settled.current) return;
    settled.current = true;
    freeRequest.current += 1;
    action();
  };
  const close = () => finish(onClose);

  // The suggested folders: the store's other folders and drives, and the folder of the last install.
  const suggestions: MoveDestination[] = [...(destinations ?? [])];
  if (anyFolder && lastFolder && !suggestions.some((item) => normalized(item.path) === normalized(lastFolder))
    && !(game.installDir && within(lastFolder, game.installDir))) {
    suggestions.unshift({ path: lastFolder, label: lastFolder, freeBytes: null });
  }
  const pickedHere = picked && picked.path === path ? picked : undefined;
  const chosen = suggestions.find((item) => item.path === path);
  const free = pickedHere ? pickedHere.free : chosen?.freeBytes;
  const inside = !!path && !!game.installDir && within(path, game.installDir);
  const short = free != null && game.sizeBytes != null && free < game.sizeBytes;
  const ready = !!path && !inside && !short && (pickedHere ? pickedHere.free !== undefined : !!chosen);

  const choose = (next: string | null) => {
    setBrowsing(false);
    if (!next) return;
    setPath(next);
    if (suggestions.some((item) => item.path === next)) { setPicked(undefined); return; }
    setPicked({ path: next, free: undefined });
    const request = ++freeRequest.current;
    const resolve = (bytes: number | null) => {
      if (request === freeRequest.current) setPicked((current) => current?.path === next ? { path: next, free: bytes } : current);
    };
    void api.installLocationSpace(next).then(resolve, () => resolve(null));
  };
  const move = () => {
    if (!ready) return;
    finish(() => {
      // A folder chosen for a move is suggested again next time, as after an install.
      const settings = useStore.getState().settings;
      if (anyFolder && settings && !destinations?.some((item) => item.path === path) && settings.aster?.installFolder !== path) {
        void saveSettings({ aster: { ...settings.aster, installFolder: path } });
      }
      onClose();
      void moveGame(game, path);
    });
  };

  const rows: PanelRow[] = [];
  if (anyFolder && destinations) {
    rows.push({
      id: "move-destination", label: t("Destination"), leading: <SettingsShortcutIcon id="install-location" />,
      detail: path ? <span title={path}>{chosen?.label ?? path}</span> : t("Choose a folder"),
      value: pickedHere?.free === undefined && pickedHere ? <AsterLoader decorative micro />
        : free != null ? t("{size} free", { size: size(free) }) : undefined,
      hint: "Open", run: () => setBrowsing(true),
    });
    if (suggestions.length) rows.push({
      id: "move-suggested", label: t("Suggested folders"), leading: <SettingsShortcutIcon id="move-games" />,
      choice: {
        value: chosen ? path : "", display: chosen?.label, onSelect: choose,
        options: suggestions.map((item) => ({ id: item.path, label: item.label })),
      },
    });
  } else if (destinations?.length) {
    rows.push({
      id: "move-destination", label: t("Destination"), leading: <SettingsShortcutIcon id="install-location" />,
      detail: chosen?.freeBytes != null ? t("{size} free", { size: size(chosen.freeBytes) }) : undefined,
      choice: {
        value: path, display: chosen?.label, onSelect: setPath,
        options: destinations.map((item) => ({ id: item.path, label: item.label })),
      },
    });
  }
  if (destinations && (anyFolder || destinations.length)) {
    rows.push({
      id: "move-start", label: t("Move"), leading: <SettingsShortcutIcon id="move-games" />,
      value: game.sizeBytes != null ? size(game.sizeBytes) : undefined, disabled: !ready, hint: "Move", run: move,
    });
  }
  rows.push({ id: "move-cancel", label: t("Cancel"), leading: <CancelIcon />, run: close });
  const title = t("Move install folder");
  const loading = !destinations && !failed;
  const active = present && !browsing;
  const empty = !anyFolder && destinations?.length === 0;
  return <dialog ref={dialog} className="action-confirm store-install-dialog" aria-labelledby={titleId} aria-describedby={gameId}
    onCancel={(event) => {
      event.preventDefault();
      if (browsing) setBrowsing(false);
      else close();
    }}>
    <motion.div ref={layer} className="action-confirm-layer" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
      transition={{ duration: reduced ? 0 : screenEntryDuration, ease }}>
      <div className="keyflow store-install-scrim" {...backdropDismiss(() => { if (active) close(); })}>
        <div className="keyflow-card account-card account-card-compact store-install-card" inert={!active}
          aria-busy={loading || undefined} tabIndex={-1}>
          <header className="store-install-heading">
            <div className="store-install-art" aria-hidden="true">
              <Img srcs={pcCoverSources(game, false)} storePortrait cacheLocalCover tilePreview
                fallback={<Img className="store-install-logo" srcs={[...game.art.logo, ...game.art.icon]} fallback={<AsterIcon name="gamepad" />} />} />
            </div>
            <div>
              <h2 className="keyflow-title" id={titleId}>{title}</h2>
              <p className="keyflow-intro" id={gameId}>{game.name}</p>
            </div>
          </header>
          {inside && <p className="keyflow-error" role="alert">{t("Choose a folder outside the game's own folder")}</p>}
          {short && !inside && <p className="keyflow-error" role="alert">
            {t("There isn't enough free space there for this game. Choose another destination.")}
          </p>}
          {(failed || empty) && <p className="keyflow-error" role="alert">
            {failed ?? t("There's no other place to move this game to")}
          </p>}
          <PanelList title={title} rows={rows} active={active} settingsRows syncFocus embedded
            initialId={destinations && (anyFolder || destinations.length) ? "move-destination" : "move-cancel"} onClose={close} backLabel="Cancel">
            {loading && <AsterLoader variant="block" className="store-install-waiting" />}
          </PanelList>
        </div>
      </div>
      <HintBar />
      <AnimatePresence>
        {browsing && present && <FolderPicker key="move-location" cancelDirect portalHost={layer.current ?? undefined}
          title={t("Choose where to move the game")} initial={path || lastFolder || null}
          footerNote={t("The game goes in a folder of its own inside the one you choose.")} onDone={choose} />}
      </AnimatePresence>
    </motion.div>
  </dialog>;
}
