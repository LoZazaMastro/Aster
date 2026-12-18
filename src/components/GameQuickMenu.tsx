import { siPlaystation } from "simple-icons";
import { AppRemovalConfirmation } from "./ActionConfirmation";
import { backdropDismiss } from "./backdropDismiss";
import { PinOutline } from "./ShortcutGlyph";
import { useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { AnimatePresence, motion, useIsPresent, useReducedMotion } from "motion/react";
import { invoke } from "@tauri-apps/api/core";
import { api } from "../api";
import { shelf } from "../homeGames";
import { HOME_PIN_LIMIT, patchAster } from "../aster";
import { cloudSavesAvailable, gameDualSenseDefault, gameFolderAvailable, gameLaunchOptionsAvailable, syncCloudSaves } from "../asterApi";
import { emulationTexturePack, gameHasImprovements, gameHasTexturePack, gameImprovements, type GameImprovements, type TexturePack } from "../emulator";
import { useGridColumns, useScrollFocus } from "../hooks";
import { errorText, t } from "../i18n";
import { Layer, useInput } from "../input";
import { commitSettings, removeAppFromAster, setHidden, sourceLabel, toast, toggleFavorite, useStore } from "../store";
import type { Details, Game } from "../types";
import { lastPlayed, playedTime, size } from "../util";
import { ArtPicker } from "./ArtPicker";
import { EmulationEnhancements } from "./EmulationEnhancements";
import { EmulatorNativeSettings } from "./EmulatorNativeSettings";
import { FolderPicker } from "./FolderPicker";
import { GameAssociationPicker } from "./GameAssociationPicker";
import { GameMediaSettings } from "./GameMediaSettings";
import { GameMetadataEditor } from "./GameMetadataEditor";
import { GameWorkspace } from "./GameWorkspace";
import { useHints } from "./Hints";
import { Img } from "./Img";
import { InlineKeyboard } from "./InlineKeyboard";
import { SetupScroll } from "./SetupScroll";
import "./game-quick-menu.css";

type Page = "menu" | "properties" | "metadata" | "artwork" | "association" | "curtain" | "theme" | "enhancements" | "emulator";
type Item = { id: string; label?: string; icon?: ReactNode; checked?: boolean; busy?: boolean; note?: string; run: () => void };
const launchOptionsMaxLength = 2048;

const art = <><rect x="3" y="4.5" width="18" height="15" rx="2.5" /><circle cx="8.5" cy="9.5" r="1.7" /><path d="m21 16-5-5-8.5 8.5" /></>;
const glyph = {
  properties: <path d="M4 7h16M4 12h16M4 17h16M8 5v4m8 1v4m-6 1v4" />,
  rename: <path d="M4 20h4l10-10-4-4L4 16zM13.5 6.5l4 4" />,
  metadata: <path d="M4 5h16M4 10h16M4 15h9M4 20h12" />,
  association: <path d="m10 13 4-4m-7 7-1.6 1.6a3 3 0 0 1-4.2-4.2L6 8.6a3 3 0 0 1 4.2 0m3.6.8 1.6-1.6a3 3 0 0 1 4.2 4.2l-4.8 4.8a3 3 0 0 1-4.2 0" />,
  cloud: <path d="M7.5 18H6a4 4 0 0 1-.2-8A6 6 0 0 1 17.4 8.6 4.7 4.7 0 0 1 18 18h-1.5M12 12v8m-2.5-2.5L12 20l2.5-2.5" />,
  artwork: art,
  curtain: <path d="M4 6h16v12H4zM10 9l5 3-5 3Z" />,
  theme: <path d="M9 18V6l11-3v12M9 9l11-3M9 18c0 1.1-1.3 2-3 2s-3-.9-3-2 1.3-2 3-2 3 .9 3 2Zm11-3c0 1.1-1.3 2-3 2s-3-.9-3-2 1.3-2 3-2 3 .9 3 2Z" />,
  hidden: <path d="M3 3l18 18M9.9 9.9a3 3 0 0 0 4.2 4.2M10.6 5.1A10.9 10.9 0 0 1 21 12a11.3 11.3 0 0 1-2.4 3.2M6.2 6.2A11.3 11.3 0 0 0 3 12a10.8 10.8 0 0 0 13.1 6.2" />,
  controller: <path d="M8 7h8a4.5 4.5 0 0 1 4.3 3.2l1.2 4.5a2.1 2.1 0 0 1-3.5 2l-2.2-2.1H8.2l-2.2 2.1a2.1 2.1 0 0 1-3.5-2l1.2-4.5A4.5 4.5 0 0 1 8 7Zm0 2v4m-2-2h4m5 1h.1m2.9-2h.1" />,
  favorite: <path d="m12 3 2.75 5.8 6.25.9-4.5 4.5 1.05 6.3L12 17.5l-5.55 3 1.05-6.3L3 9.7l6.25-.9z" />,
  folder: <path d="M3 7h7l2 2h9v2M3 7v13h16l3-9H7l-2 6" />,
  executable: <path d="M8 9l3 3-3 3m5 0h3M3 6a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />,
  // Tabler «shield» (MIT): anti-cheat and compatibility.
  compositor: <path d="M12 3a12 12 0 0 0 8.5 3a12 12 0 0 1 -8.5 15a12 12 0 0 1 -8.5 -15a12 12 0 0 0 8.5 -3" />,
};
/** The folder a path is in, for starting the file picker beside the current executable. */
const parentFolder = (path: string) => {
  const folder = path.replace(/[\\/][^\\/]*$/, "");
  return /^[a-z]:$/i.test(folder) ? folder + "\\" : folder || null;
};
const fileName = (path: string) => path.split(/[\\/]/).pop() || path;

function MenuIcon({ children }: { children: ReactNode }) {
  return <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.65" strokeLinecap="round"
    strokeLinejoin="round" aria-hidden="true">{children}</svg>;
}

export function GameQuickMenu(props: { game: Game; onClose: () => void }) {
  return <div className="game-menu-pages"><GameMenuPages {...props} /></div>;
}

function GameMenuPages({ game, onClose }: { game: Game; onClose: () => void }) {
  const libraryGame = useStore((state) => state.games.find((entry) => entry.id === game.id));
  const current = libraryGame ?? game;
  const appMenu = current.kind === "app";
  const prefs = useStore((state) => state.settings?.aster);
  const [page, setPage] = useState<Page>("menu");
  const [removalOpen, setRemovalOpen] = useState(false);
  const removed = useRef(false);
  const [menuFocus, setMenuFocus] = useState("properties");
  const [propertyFocus, setPropertyFocus] = useState(game.kind === "app" ? "property-name" : "property-metadata");
  const isEmulatedGame = current.source === "custom" && current.sourceId.startsWith("emu-");
  const [enhancements, setEnhancements] = useState<{ id: string; texture?: TexturePack; choices?: GameImprovements }>();
  const gameEnhancements = enhancements?.id === current.id ? enhancements : undefined;
  useEffect(() => {
    if (!isEmulatedGame || appMenu || page !== "menu") return;
    let active = true;
    const id = current.id;
    const update = (result: { texture?: TexturePack; choices?: GameImprovements }) => {
      if (active) setEnhancements((previous) => ({ ...(previous?.id === id ? previous : {}), id, ...result }));
    };
    void emulationTexturePack(id).then((texture) => update({ texture }), () => update({ texture: undefined }));
    void gameImprovements(id).then((choices) => update({ choices }), () => update({ choices: undefined }));
    return () => { active = false; };
  }, [isEmulatedGame, appMenu, page, current.id]);
  // The id of the game whose emulator keeps settings per game (and has this game's code): only then the tile.
  const [ownEmulatorSettings, setOwnEmulatorSettings] = useState<string>();
  useEffect(() => {
    if (!isEmulatedGame || appMenu) return;
    let active = true;
    const id = current.id;
    void invoke("emulator_game_settings", { game: id }).then(() => { if (active) setOwnEmulatorSettings(id); }, () => {});
    return () => { active = false; };
  }, [isEmulatedGame, appMenu, current.id]);
  const [metadata, setMetadata] = useState<{ key: string; value: Details | null }>();
  const [executable, setExecutable] = useState<{ id: string; path: string | null }>();
  const [choosingExecutable, setChoosingExecutable] = useState(false);
  const [launchAvailable, setLaunchAvailable] = useState<{ id: string; available: boolean }>();
  const [folderAvailable, setFolderAvailable] = useState<string>();
  const [cloudAvailable, setCloudAvailable] = useState<{ key: string; value: boolean }>();
  const [cloudBusy, setCloudBusy] = useState(false);
  const cloudPending = useRef(false);
  const [launchKeyboard, setLaunchKeyboard] = useState(false);
  const [saving, setSaving] = useState(false);
  const changingVisibility = useRef(false);
  const savedOptions = prefs?.gameLaunchOptions?.[current.id] ?? "";
  const [launchOptions, setLaunchOptions] = useState(savedOptions);
  const override = prefs?.gameDualSenseAsXbox?.[current.id];
  const [padDefault, setPadDefault] = useState<{ id: string; enabled: boolean }>();
  const eligible = !!libraryGame && !appMenu && !isEmulatedGame && !current.emulationPlatform && !current.site;
  useEffect(() => {
    if (!eligible || override != null) return;
    let active = true;
    const apply = (enabled: boolean) => {
      if (active) setPadDefault({ id: current.id, enabled: enabled === true });
    };
    void gameDualSenseDefault(current.id).then(apply, () => apply(false));
    return () => { active = false; };
  }, [eligible, current.id, override]);
  const dualSenseAsXbox = override ?? (padDefault?.id === current.id ? padDefault.enabled : undefined);
  const localPath = Boolean(libraryGame) && current.source === "custom" && current.kind !== "app"
    && !current.sourceId.startsWith("emu-");
  const launchOptionsField = useRef<HTMLInputElement>(null);
  const [hovered, setHovered] = useState<string>();
  const lastNote = useRef<string | undefined>(undefined);
  const noteId = useId();
  const launchOptionsId = useId();
  const detailsKey = `${current.id}:${current.catalogEditionId ?? ""}`;
  const cloudKey = `${current.id}:${current.installDir ?? ""}`;
  const cloudEligible = !!libraryGame && !appMenu && current.installed && current.managedInstall === true
    && (current.source === "epic" || current.source === "gog");
  const list = useRef<HTMLDivElement>(null);
  const body = useRef<HTMLDivElement>(null);
  const items = useRef<HTMLDivElement>(null);
  const columns = useGridColumns(items, page);
  const present = useIsPresent();
  const reduced = useReducedMotion();
  const ownSurface = present && (page === "menu" || page === "properties");
  const interactive = ownSurface && !removalOpen && !choosingExecutable && !launchKeyboard && !saving;
  const detailsPage = page === "metadata";
  const focused = page === "properties" ? propertyFocus : menuFocus;
  const setFocused = page === "properties" ? setPropertyFocus : setMenuFocus;
  useScrollFocus(list, page + ":" + focused);
  useEffect(() => {
    if (page !== "properties" || !cloudEligible || cloudAvailable?.key === cloudKey) return;
    let active = true;
    void cloudSavesAvailable(current.id).then((value) => {
      if (active && value) setCloudAvailable({ key: cloudKey, value });
    }).catch(() => undefined);
    return () => { active = false; };
  }, [page, cloudEligible, cloudAvailable?.key, cloudKey, current.id]);
  useEffect(() => {
    if (page !== "properties" || !libraryGame) return;
    let active = true;
    void gameLaunchOptionsAvailable(current).then((available) => {
      if (active) setLaunchAvailable({ id: current.id, available });
    }, () => { if (active) setLaunchAvailable({ id: current.id, available: false }); });
    return () => { active = false; };
  }, [page, current, libraryGame]);
  useEffect(() => {
    if (page !== "properties" || !appMenu || current.site || current.installDir) return;
    let active = true;
    void gameFolderAvailable(current).then((hasFolder) => {
      if (active && hasFolder) setFolderAvailable(current.id);
    }).catch(() => {});
    return () => { active = false; };
  }, [page, appMenu, current]);
  useEffect(() => {
    if (page !== "properties") return;
    let active = true;
    void api.gameExecutable(current.id).catch(() => null).then((path) => {
      if (active) setExecutable({ id: current.id, path });
    });
    return () => { active = false; };
  }, [page, current.id, current.installDir]);
  useEffect(() => { setLaunchOptions(savedOptions); }, [savedOptions, current.id]);
  useEffect(() => {
    if (!detailsPage || metadata?.key === detailsKey) return;
    let active = true;
    void api.getDetails(current.id).catch(() => null).then((value) => {
      if (active) setMetadata({ key: detailsKey, value });
    });
    return () => { active = false; };
  }, [detailsPage, current.id, detailsKey, metadata?.key]);
  useEffect(() => {
    if (!ownSurface) return;
    body.current?.focus({ preventScroll: true });
  }, [ownSurface, page]);

  const back = () => {
    if (page === "menu") return onClose();
    if (page === "metadata") setMetadata(undefined);
    // Emulation opens from the menu and from Properties: it goes back where it was opened.
    setPage(page === "metadata" || page === "association" ? "properties" : "menu");
  };

  const syncCloud = async () => {
    if (cloudPending.current) return;
    cloudPending.current = true;
    setCloudBusy(true);
    try {
      const outcome = await syncCloudSaves(current.id);
      if (outcome === "unchanged") toast(t("No cloud save changes to sync"), "good", "system", current.id);
      else if (outcome === "busy") toast(t("Wait for cloud saves to finish"), "warn", "system", current.id);
      else if (outcome === "running") toast(t("Close the game before syncing cloud saves"), "warn", "system", current.id);
      else if (outcome === "unavailable") toast(t("Could not sync cloud saves"), "warn", "system", current.id);
    } catch {
      toast(t("Could not sync cloud saves"), "warn", "system", current.id);
    } finally {
      cloudPending.current = false;
      setCloudBusy(false);
    }
  };
  const saveLaunchOptions = async (value: string) => {
    setLaunchKeyboard(false);
    const options = value.trim();
    setLaunchOptions(options);
    if (saving || options === savedOptions) return;
    if (options.length > launchOptionsMaxLength || /[\x00-\x1F\x7F-\x9F]/.test(options)) {
      toast(t("Invalid launch options"), "warn");
      return;
    }
    setSaving(true);
    const previous = useStore.getState().settings?.aster?.gameLaunchOptions;
    const next = { ...previous };
    if (options) next[current.id] = options;
    else delete next[current.id];
    try {
      await patchAster({ gameLaunchOptions: next });
    } catch (error) {
      useStore.setState(({ settings }) => ({ settings: settings && { ...settings, aster: { ...settings.aster, gameLaunchOptions: previous } } }));
      toast(t("Couldn't save launch options: {error}", { error: errorText(error) }), "warn");
    } finally {
      setSaving(false);
    }
  };
  const toggleDualSense = async () => {
    setSaving(true);
    try {
      await commitSettings((settings) => {
        const next = { ...settings.aster?.gameDualSenseAsXbox };
        next[current.id] = !dualSenseAsXbox;
        return { ...settings, aster: { ...settings.aster, gameDualSenseAsXbox: next } };
      });
    } catch (error) {
      toast(errorText(error), "warn");
    } finally {
      setSaving(false);
    }
  };
  const compositorOff = !!prefs?.gameCompositorOff?.[current.id];
  const toggleCompositor = async () => {
    setSaving(true);
    try {
      await commitSettings((settings) => {
        const next = { ...settings.aster?.gameCompositorOff };
        if (compositorOff) delete next[current.id];
        else next[current.id] = true;
        return { ...settings, aster: { ...settings.aster, gameCompositorOff: next } };
      });
    } catch (error) {
      toast(errorText(error), "warn");
    } finally {
      setSaving(false);
    }
  };
  const changeExecutable = async (path: string | null) => {
    setChoosingExecutable(false);
    const previous = executable?.id === current.id ? executable.path : null;
    if (!path || saving || path === previous) return;
    setSaving(true);
    try {
      // The backend moves the install folder to the new file's folder and keeps the launch arguments.
      const games = await api.setCustomGameLocation(current.id, path);
      useStore.setState({ games });
      const next = await api.gameExecutable(current.id).catch(() => path);
      setExecutable({ id: current.id, path: next });
    } catch (error) {
      toast(t("Couldn't change the executable: {error}", { error: errorText(error) }), "warn", "system", current.id);
    } finally {
      setSaving(false);
    }
  };
  const toggleHidden = async () => {
    if (saving || changingVisibility.current || !libraryGame) return;
    changingVisibility.current = true;
    setSaving(true);
    try {
      await setHidden(libraryGame, !libraryGame.hidden);
    } finally {
      changingVisibility.current = false;
      setSaving(false);
    }
  };
  const pinned = prefs?.homePinnedGames?.includes(current.id) ?? false;
  async function toggleHomePin() {
    if (saving) return;
    const state = useStore.getState();
    const previous = state.settings?.aster?.homePinnedGames;
    const previousDates = state.settings?.aster?.homePinAddedAt;
    const pins = [...new Set(previous ?? [])].slice(0, HOME_PIN_LIMIT);
    if (!pins.includes(current.id) && pins.length >= HOME_PIN_LIMIT) {
      toast(t("You can keep up to 10 games on Home"), "warn");
      return;
    }
    const next = pins.includes(current.id) ? pins.filter(id => id !== current.id) : [...pins, current.id];
    const dates = { ...previousDates };
    if (pins.includes(current.id)) delete dates[current.id];
    else if (!shelf(state.games, state.running, new Set(Object.keys(state.installs)), state.catalog, pins,
      state.settings?.sources, dates).some(game => game.id === current.id)) dates[current.id] = Date.now();
    setSaving(true);
    try {
      await patchAster({ homePinnedGames: next, homePinAddedAt: dates });
    } catch (error) {
      useStore.setState(({ settings }) => settings?.aster?.homePinnedGames === next
        ? { settings: { ...settings, aster: { ...settings.aster, homePinnedGames: previous, homePinAddedAt: previousDates } } } : {});
      toast(errorText(error), "warn");
    } finally {
      setSaving(false);
    }
  }
  const actions: Item[] = [
    { id: "properties", label: t("Properties"), icon: glyph.properties, run: () => setPage("properties") },
    { id: "artwork", label: t("Artwork"), icon: glyph.artwork, run: () => setPage("artwork") },
    ...(!appMenu ? [
      { id: "curtain", label: t("Launch curtain"), icon: glyph.curtain, run: () => setPage("curtain") },
      { id: "theme", label: t("Game theme"), icon: glyph.theme, run: () => setPage("theme") },
      ...(libraryGame ? [{ id: "favorite", label: t(current.favorite ? "Unfavorite" : "Favorite"), icon: glyph.favorite,
        run: () => { void toggleFavorite(current).catch((error) => toast(errorText(error), "warn")); } }] : []),
      // Andrea, 14 Dec: «emulazione e miglioramenti come tab devono venire dopo aggiungi ai preferiti». Emulation
      // is the emulator's settings for this game alone, shown where the emulator keeps settings per game.
      ...(isEmulatedGame && ownEmulatorSettings === current.id ? [{
        id: "emulator", label: t("Emulation"), icon: glyph.controller, run: () => setPage("emulator"),
      }] : []),
      ...(isEmulatedGame && (gameHasTexturePack(gameEnhancements?.texture) || gameHasImprovements(gameEnhancements?.choices)) ? [{
        id: "enhancements", label: t("Enhancements"), icon: glyph.favorite, run: () => setPage("enhancements"),
      }] : []),
      ...(libraryGame && (current.installed || pinned) ? [{
        id: "home-pin", label: t("Keep on Games Home"), checked: pinned, icon: <PinOutline />,
        run: () => void toggleHomePin(),
      }] : []),
    ] : []),
    ...(appMenu && libraryGame ? [{ id: "remove-app", label: t("Remove"),
      icon: <path d="M4 6h16M9 6V3h6v3M6 6l1 14h10l1-14M10 10v6m4-6v6" />, run: () => setRemovalOpen(true) }] : []),
  ];
  const properties: Item[] = [
    ...(libraryGame ? [{ id: "property-name", label: t("Rename"), icon: glyph.rename,
      run: () => useStore.setState({ renaming: current.id }) }] : []),
    ...(!appMenu ? [
      { id: "property-metadata", label: t("Metadata"), icon: glyph.metadata, run: () => setPage("metadata") },
      ...(libraryGame ? [{ id: "property-association", label: t("Fix association"), icon: glyph.association, run: () => setPage("association") }] : []),
      ...(cloudEligible && cloudAvailable?.key === cloudKey && cloudAvailable.value ? [{
        id: "property-cloud-saves", label: cloudBusy ? t("Syncing cloud saves…") : t("Sync cloud saves"),
        icon: glyph.cloud, busy: cloudBusy, run: () => void syncCloud(),
      }] : []),
    ] : []),
    // An emulated game: its game file's folder, under «Fix association» like a PC game's files (Andrea, E8).
    ...(!current.site && (current.installDir || folderAvailable === current.id || isEmulatedGame) ? [{ id: "property-folder", label: t("Browse local files"), icon: glyph.folder,
      run: () => void api.openGameFolder(current.id).catch((error) => toast(errorText(error), "warn")) }] : []),
    ...(localPath ? [{ id: "property-executable", label: t("Change executable"), icon: glyph.executable,
      run: () => { if (!saving) setChoosingExecutable(true); } }] : []),
    ...(libraryGame && !appMenu ? [{ id: "property-hidden", label: t("Hide game"), icon: glyph.hidden,
      checked: !!libraryGame.hidden, run: () => void toggleHidden() }] : []),
    ...(eligible && dualSenseAsXbox != null ? [{ id: "property-dualsense-xbox", label: t("Use DualSense as Xbox One"), icon: <path d={siPlaystation.path} fill="currentColor" stroke="none" />,
      checked: dualSenseAsXbox, run: () => { if (!saving) void toggleDualSense(); } }] : []),
    // Andrea, 16 Dec: an anti-cheat warned about Gears of War: E-Day. Off by default, one game at a time.
    ...(libraryGame && !appMenu && !current.site && !isEmulatedGame ? [{ id: "property-compositor-off",
      label: t("Turn off Aster's compositor"), icon: glyph.compositor, checked: compositorOff,
      note: t("If the game has an anti-cheat system or compatibility problems, turn this option on."),
      run: () => { if (!saving) void toggleCompositor(); } }] : []),
    ...(launchAvailable?.id === current.id && launchAvailable.available
      ? [{ id: "property-launch-options", run: () => setLaunchKeyboard(true) }] : []),
  ];
  const rows = page === "properties" ? properties : actions;
  const index = Math.max(0, rows.findIndex((item) => item.id === focused));
  const launchOptionsSelected = ownSurface && rows[index]?.id === "property-launch-options";
  const shownNote = (rows.find((item) => item.id === hovered) ?? (ownSurface ? rows[index] : undefined))?.note;
  if (shownNote) lastNote.current = shownNote;
  useLayoutEffect(() => {
    const field = launchOptionsField.current;
    if (field && !launchOptionsSelected && !launchKeyboard && document.activeElement === field) {
      body.current?.focus({ preventScroll: true });
    }
  }, [launchOptionsSelected, launchKeyboard]);
  const priority = Layer.modal - 1;
  useInput((action) => {
    if (action === "b" || action === "menu") return back();
    if (action === "a") return rows[index]?.run();
    if (page === "properties") {
      if (action === "up" || action === "down") {
        const next = rows[index + (action === "up" ? -1 : 1)];
        if (next) return setPropertyFocus(next.id);
      }
      return ["left", "right", "up", "down"].includes(action) ? "edge" : "silent";
    }
    const column = index % columns;
    const row = Math.floor(index / columns);
    let next = index;
    if (action === "left" && column > 0) next--;
    else if (action === "right" && column < columns - 1 && rows[index + 1]) next++;
    else if (action === "up" && row > 0) next -= columns;
    else if (action === "down" && rows[(row + 1) * columns]) next = Math.min(index + columns, rows.length - 1);
    else return ["left", "right", "up", "down"].includes(action) ? "edge" : "silent";
    setFocused(rows[next].id);
  }, priority, interactive);
  useInput(() => "silent", priority, saving);
  useHints([["a", "Select"], ["b", page === "menu" ? "Close" : "Back"]], priority, interactive);

  if (page === "emulator") return <EmulatorNativeSettings key="game-emulator" game={{ id: current.id, name: current.name }} onClose={back} />;
  if (page === "enhancements") return <EmulationEnhancements key="game-enhancements" game={current} onClose={back}
    initialTexture={gameEnhancements?.texture} initialImprovements={gameEnhancements?.choices} />;
  if (page === "artwork") return <ArtPicker game={current} onClose={back} />;
  if (page === "association") return <GameAssociationPicker game={current} onClose={back} />;
  if (page === "curtain" || page === "theme") return <GameMediaSettings key={page} game={current} category={page} onClose={back} />;
  if (detailsPage) return <GameMetadataEditor key={current.id} game={current} original={metadata?.key === detailsKey ? metadata.value : null}
    loading={metadata?.key !== detailsKey} onClose={back} onReload={libraryGame ? () => setMetadata(undefined) : undefined} />;

  const lastSession = lastPlayed(current.lastPlayed);
  const executablePath = executable?.id === current.id ? executable.path : null;
  const facts: [string, ReactNode][] = appMenu ? [
    [t("Source"), current.site ? t("Website") : t("App")],
    ...(current.installDir && !current.site ? [[t("Installation folder"), current.installDir] as [string, ReactNode]] : []),
  ] : [
    // Local games: added by hand or from a folder. The library's collection keeps its plural name.
    [t("Source"), current.source === "custom" && current.kind !== "app" ? t("Local game") : sourceLabel(current)],
    [t("Installation status"), current.installed ? t("Installed") : t("Game not installed")],
    ...(executablePath ? [[t("Executable"), <span className="game-menu-fact-file">
      <span className="game-menu-fact-file-name">{fileName(executablePath)}</span>
      <span className="game-menu-fact-file-path">{executablePath}</span>
    </span>] as [string, ReactNode]] : []),
    ...(current.installDir ? [[t("Installation folder"), current.installDir] as [string, ReactNode]] : []),
    ...(current.sizeBytes != null && !isEmulatedGame ? [[t("Size on disk"), size(current.sizeBytes)] as [string, ReactNode]] : []),
    [t("Playtime"), playedTime(current.playtimeMinutes)],
    ...(lastSession ? [[t("Last played"), lastSession] as [string, ReactNode]] : []),
  ];
  const title = t(page === "properties" ? "Properties" : appMenu ? "App options" : "Game options");
  const content = <SetupScroll label={title} className="game-menu-content" frameClassName="is-panel-list game-menu-scroll" viewportRef={list}>
      <div className={`game-menu-layout ${page === "properties" ? "is-properties" : ""}`} data-game-menu-view={page} tabIndex={-1} ref={body}>
        {page === "properties" && <dl className="game-menu-facts">{facts.map(([key, value]) => (
          <div key={key}><dt>{key}</dt><dd>{value}</dd></div>
        ))}</dl>}
        <div className="game-menu-items" ref={items}>
          {rows.map((item, i) => {
            if (item.id === "property-launch-options") return <div className="game-launch-options-control" key={item.id}>
              <label className="setup-input-label" htmlFor={launchOptionsId}>{t("Launch options")}</label>
              <div className="setup-input-field">
                <input ref={launchOptionsField} id={launchOptionsId} type="text" value={launchOptions} disabled={saving}
                  autoComplete="off" spellCheck={false} maxLength={launchOptionsMaxLength}
                  placeholder={t("Example: -windowed")} data-game-menu-action={item.id}
                  className={"prompt-input setup-input" + (launchOptionsSelected ? " is-focused" : "")}
                  onFocus={() => setPropertyFocus(item.id)} onChange={(event) => setLaunchOptions(event.target.value)}
                  onKeyDown={(event) => {
                    if (launchKeyboard || event.nativeEvent.isComposing) return;
                    if (event.key === "Enter") {
                      event.preventDefault();
                      event.stopPropagation();
                      void saveLaunchOptions(launchOptions);
                    } else if (event.key === "Escape" && launchOptions !== savedOptions) {
                      event.stopPropagation();
                      setLaunchOptions(savedOptions);
                    }
                  }} />
              </div>
              {launchKeyboard && <InlineKeyboard field={launchOptionsField} value={launchOptions} onChange={setLaunchOptions}
                maxLength={launchOptionsMaxLength} onConfirm={(value) => { void saveLaunchOptions(value); }} onCancel={() => setLaunchKeyboard(false)} />}
            </div>;
            const toggle = item.checked !== undefined;
            return <button key={item.id} type="button" data-game-menu-action={item.id}
              role={toggle ? "switch" : undefined} aria-checked={item.checked} aria-busy={item.busy || undefined}
              aria-describedby={item.note ? noteId : undefined}
              onMouseEnter={() => setHovered(item.id)} onMouseLeave={() => setHovered((id) => id === item.id ? undefined : id)}
              className={`setting${toggle ? " game-property-toggle" : ""}${i === index ? " is-focused" : ""}`} onFocus={() => setFocused(item.id)}
              onClick={() => { setFocused(item.id); item.run(); }}>
              <span className="game-menu-mark"><MenuIcon>{item.icon}</MenuIcon></span>
              <span className="setting-label">{item.label}</span>
              {toggle && <span aria-hidden="true" className={`switch${item.checked ? " on" : ""}`}><span /></span>}
            </button>;
          })}
        </div>
        {/* The explanation of the row under the pointer or the focus. Its space is always kept,
            so it fades in and out without moving the rows. */}
        {page === "properties" && rows.some((item) => item.note) && <p id={noteId} role="note"
          className={`setting-sub game-property-note${shownNote ? " is-shown" : ""}`}>{shownNote ?? lastNote.current}</p>}
      </div>
      <AnimatePresence onExitComplete={() => { if (removed.current) onClose(); }}>
        {removalOpen && <AppRemovalConfirmation name={current.name}
          close={() => setRemovalOpen(false)} confirm={async () => {
            removed.current = await removeAppFromAster(current);
            setRemovalOpen(false);
          }} />}
      </AnimatePresence>
      <AnimatePresence>{choosingExecutable && <FolderPicker key="executable" mode="launchFile"
        initial={executablePath ? parentFolder(executablePath) : current.installDir ?? null}
        onDone={(path) => { void changeExecutable(path); }} />}</AnimatePresence>
    </SetupScroll>;
  if (page === "properties") return <GameWorkspace game={current} title={title} hero className="game-workspace-quick game-menu">{content}</GameWorkspace>;
  return <motion.div className="game-menu-overlay" {...backdropDismiss(back)} inert={!present}
    initial={false} animate={{ opacity: 1 }}
    exit={{ opacity: 0, transition: { duration: reduced ? 0 : .2, ease: "easeIn" } }}>
    <motion.section className={`game-menu-popover${appMenu ? " is-app-menu" : ""}`} role="dialog" aria-modal={present || undefined} aria-label={title}
      initial={false} animate={{ y: 0, opacity: 1 }}
      exit={{ y: reduced ? 0 : 13, opacity: 0, transition: { duration: reduced ? 0 : .25, ease: "easeIn" } }}>
      <header className="game-menu-cover-strip">
        <Img srcs={current.art.hero} className="game-menu-popover-art" hero
          fallback={<Img srcs={current.art.cover} className="game-menu-popover-art" />} />
        <div className="game-menu-popover-heading">
          <h1>{current.name}</h1>
          <p>{title}</p>
        </div>
      </header>
      {content}
    </motion.section>
  </motion.div>;
}

