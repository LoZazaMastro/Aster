import { useSurfaceDialog } from "../surface";
import { AnimatePresence, motion, useIsPresent, useReducedMotion } from "motion/react";
import { activityOrigin, type ActivityOrigin } from "../activityFlights";
import { useEffect, useId, useRef, useState } from "react";
import { api } from "../api";
import { errorText, locale, t } from "../i18n";
import { Layer, useInput } from "../input";
import { ease, screenEntryDuration } from "../motion";
import { saveSettings, toast, useStore } from "../store";
import type { Game, StoreInstallChoice, StoreInstallOptions, XboxInstallVolume } from "../types";
import { size } from "../util";
import { AsterIcon } from "./AsterIcon";
import { AsterLoader } from "./AsterLoader";
import { backdropDismiss } from "./backdropDismiss";
import { pcCoverSources } from "./Cover";
import { isUninstalledGog, useGogCover } from "../gogCover";
import { languageNames } from "../gameLanguages";
import { FolderPicker } from "./FolderPicker";
import { HintBar } from "./Hints";
import { Img } from "./Img";
import { PanelList, type PanelRow } from "./PanelList";
import { SettingsShortcutIcon } from "./SettingsShortcutIcon";
import "./action-confirmation.css";
import "./store-install-dialog.css";

export function StoreInstallDialog({ game, onClose, onInstall }: { game: Game; onClose: () => void; onInstall: (choice: StoreInstallChoice, origin?: ActivityOrigin) => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const layer = useRef<HTMLDivElement>(null);
  const titleId = useId();
  const gameId = useId();
  const settled = useRef(false);
  const freeRequest = useRef(0);
  const present = useIsPresent();
  const gogPortrait = useGogCover(game, { enabled: present });
  const reduced = useReducedMotion();
  const xbox = game.source === "xbox";
  const [options, setOptions] = useState<StoreInstallOptions>();
  const [location, setLocation] = useState("");
  const [free, setFree] = useState<number | null | undefined>();
  const [language, setLanguage] = useState<string | null>(null);
  const [browsing, setBrowsing] = useState(false);
  const [volumes, setVolumes] = useState<XboxInstallVolume[]>();
  const [volumeId, setVolumeId] = useState("");
  const [volumeError, setVolumeError] = useState<string>();

  useSurfaceDialog(dialog);

  const finish = (action: () => void) => {
    if (!present || settled.current) return;
    settled.current = true;
    freeRequest.current += 1;
    action();
  };
  const close = () => finish(onClose);
  // Keep the game behind the native dialog from receiving input during the fade out.
  useInput(() => "silent", Layer.modal, !present);

  useEffect(() => {
    let live = true;
    if (xbox) {
      void api.xboxInstallVolumes(game.id).then(result => {
        if (!live || settled.current) return;
        const preferred = result.find(volume => volume.isDefault) ?? result[0];
        setVolumes(result);
        setVolumeId(preferred?.id ?? "");
      }, error => { if (live && !settled.current) setVolumeError(errorText(error)); });
      return () => { live = false; };
    }
    api.storeInstallOptions(game.id, locale()).then((result) => {
      if (!live || settled.current) return;
      setOptions(result);
      setLocation(result.location);
      setFree(result.freeBytes ?? null);
      setLanguage(result.language ?? result.languages[0] ?? null);
    }, (error) => {
      if (!live || settled.current) return;
      toast(errorText(error), "warn", "installs", game.id);
      close();
    });
    return () => { live = false; freeRequest.current += 1; };
  }, [game.id, xbox]);

  const choose = (path: string | null) => {
    setBrowsing(false);
    if (!path || path === location) return;
    setLocation(path);
    setFree(undefined);
    const request = ++freeRequest.current;
    const resolveSpace = (bytes: number | null) => {
      if (request === freeRequest.current) setFree(bytes);
    };
    void api.installLocationSpace(path).then(resolveSpace, () => resolveSpace(null));
  };
  const name = languageNames(options?.languages ?? []);
  const needed = (language ? options?.sizeByLanguage?.[language] : undefined) ?? options?.sizeBytes ?? null;
  // Credit only the same destination. Steam checks its own requirement again when the game reaches the head of the queue.
  const partial = location === options?.location ? Math.min(options?.partialBytes ?? 0, needed ?? 0) : 0;
  const room = free != null ? free + partial : null;
  const minimum = !needed ? 1 : options?.steamLibraries ? needed + 1 : needed + Math.floor(needed / 50) + 256 * 1024 ** 2;
  const short = room != null && room < minimum;
  const volume = volumes?.find(item => item.id === volumeId);
  const canInstall = xbox ? !!volume : !!options && !short && free !== undefined;
  const loading = xbox ? !volumes && !volumeError : !options;
  const install = () => {
    if (!canInstall) return;
    const origin = activityOrigin(layer.current?.querySelector('button[data-guide-target="row-install-start"]'));
    finish(() => {
      if (volume) {
        onClose();
        onInstall({ xboxVolumeId: volume.id }, origin);
        return;
      }
      // The folder is suggested again for the next install, and travels with Aster's backup.
      const settings = useStore.getState().settings;
      if (!options?.steamLibraries && settings && settings.aster?.installFolder !== location) void saveSettings({ aster: { ...settings.aster, installFolder: location } });
      onClose();
      onInstall({ location, language: language ?? undefined }, origin);
    });
  };
  const store = game.source === "steam" ? "Steam" : game.source === "epic" ? "Epic Games" : game.source === "gog" ? "GOG" : "Amazon Games";
  const rows: PanelRow[] = [];
  if (volume) {
    rows.push({
      id: "install-location", label: t("Installation drive"), leading: <SettingsShortcutIcon id="install-location" />,
      detail: t("{size} free", { size: size(volume.freeBytes) }),
      choice: {
        value: volume.id, display: volume.path, onSelect: setVolumeId,
        options: volumes!.map(item => ({ id: item.id, label: item.path })),
      },
    });
  }
  if (options?.steamLibraries) {
    const libraries = options.steamLibraries;
    rows.push({
      id: "install-location", label: t("Install location"), leading: <SettingsShortcutIcon id="install-location" />,
      detail: free == null ? undefined : t("{size} free", { size: size(free) }),
      choice: {
        value: location, display: location,
        options: libraries.map(item => ({ id: item.location, label: item.location })),
        onSelect: path => {
          const selected = libraries.find(item => item.location === path);
          if (!selected) return;
          setLocation(selected.location);
          setFree(selected.freeBytes);
        },
      },
    });
  } else if (options) {
    rows.push({
      id: "install-location", label: t("Install location"), leading: <SettingsShortcutIcon id="install-location" />,
      detail: <span title={location}>{location}</span>,
      value: free === undefined ? <AsterLoader decorative micro /> : free === null ? undefined : t("{size} free", { size: size(free) }),
      hint: "Open", run: () => setBrowsing(true),
    });
    if (options.languageLocked && language) rows.push({
      id: "install-language", label: t("Game language"), leading: <SettingsShortcutIcon id="install-language" />,
      readOnly: true, value: name(language),
    });
    if (!options.languageLocked && options.languages.length > 1) rows.push({
      id: "install-language", label: t("Game language"), leading: <SettingsShortcutIcon id="install-language" />,
      choice: {
        value: language ?? "", onSelect: setLanguage, display: language ? name(language) : undefined,
        options: options.languages.map((code) => ({ id: code, label: name(code) })),
      },
    });
  }
  if (options || volume) {
    rows.push({
      id: "install-start", label: t("Install"), leading: <SettingsShortcutIcon id="install-start" />,
      value: needed != null ? size(needed) : undefined, disabled: !canInstall, hint: "Install", run: install,
    });
  }
  const title = t("Install options");
  const active = present && !browsing;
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
              <Img srcs={pcCoverSources(game, false, gogPortrait)} storePortrait className={isUninstalledGog(game) ? "preserve-cover" : undefined} cacheLocalCover tilePreview
                fallback={<Img className="store-install-logo" srcs={[...game.art.logo, ...game.art.icon]} fallback={<AsterIcon name="gamepad" />} />} />
            </div>
            <div>
              <h2 className="keyflow-title" id={titleId}>{title}</h2>
              <p className="keyflow-intro" id={gameId}>{game.name}</p>
            </div>
          </header>
          {short && <p className="keyflow-error" role="alert">
            {t("There isn't enough free space in the chosen folder for this game. Choose a folder on another drive.")}
          </p>}
          {(volumeError || volumes?.length === 0) && <p className="keyflow-error" role="alert">
            {volumeError ?? t("No Xbox installation drives are available")}
          </p>}
          <PanelList title={title} rows={rows} active={active} settingsRows syncFocus embedded
            initialId="install-location" onClose={close} backLabel="Cancel">
            {loading && <AsterLoader variant="block" className="store-install-waiting" />}
          </PanelList>
        </div>
      </div>
      <HintBar />
      <AnimatePresence>
        {browsing && present && <FolderPicker key="install-location" cancelDirect portalHost={layer.current ?? undefined}
          title={t("Choose install location")} initial={location}
          footerNote={t("{store} games go in a folder of their own inside the one you choose.", { store })} onDone={choose} />}
      </AnimatePresence>
    </motion.div>
  </dialog>;
}
