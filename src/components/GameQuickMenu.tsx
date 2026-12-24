import { XBOX_PAD_ICON } from "./XboxPadIcon";
import { readDisplayModes } from "../displayModes";
import { AppRemovalConfirmation } from "./ActionConfirmation";
import { SteamWayChooser } from "./SteamWayChooser";
import { backdropDismiss } from "./backdropDismiss";
import { PinOutline } from "./ShortcutGlyph";
import { Fragment, useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { AnimatePresence, motion, useIsPresent, useReducedMotion } from "motion/react";
import { invoke } from "@tauri-apps/api/core";
import { api, type MoveDestination } from "../api";
import { useGameMove } from "../gameMove";
import { MoveInstallDialog } from "./MoveInstallDialog";
import { shelf } from "../homeGames";
import { HOME_PIN_LIMIT, patchAster } from "../aster";
import { cloudSavesAvailable, gameDualSenseDefault, gameDualSenseLive, gameFolderAvailable, gameLaunchOptionsAvailable, gameShortcutArguments, syncCloudSaves } from "../asterApi";
import { emulatedGameSettings, emulationTexturePack, gameHasImprovements, gameHasTexturePack, gameImprovements, type GameImprovements, type TexturePack } from "../emulator";
import { useGridColumns, useScrollFocus } from "../hooks";
import { errorText, t } from "../i18n";
import { Layer, useInput } from "../input";
import { commitSettings, removeAppFromAster, removeFromHome, setHidden, sourceLabel, toast, toggleFavorite, useStore } from "../store";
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
import { useGameLanguages } from "../gameLanguages";
import { GameLanguageField } from "./GameLanguageField";
import { ControllerDriverNeeded, GamePadTypeField, type XboxPadType } from "./GamePadTypeField";
import { controllerDriverReady, type ControllerDriverId } from "../controllerDrivers";
import { Img } from "./Img";
import { InlineKeyboard } from "./InlineKeyboard";
import { TagPreview } from "./CoverTag";
import { SetupScroll } from "./SetupScroll";
import "./game-quick-menu.css";

type Page = "menu" | "properties" | "metadata" | "artwork" | "association" | "curtain" | "theme" | "enhancements" | "emulator";
type Item = { id: string; label?: string; icon?: ReactNode; checked?: boolean; busy?: boolean; note?: string; run: () => void };
const launchOptionsMaxLength = 2048;

/** How long typing pauses before a property field saves what it holds. */
/** A real pause, not the one between two words: each save brings the whole library back. Leaving the field saves at once. */
const propertySaveDelay = 1500;

/**
 * A text field among a game's properties, always in view: A opens the on-screen keyboard. Andrea, 21 Dec:
 * what is typed is saved as it is typed (after a short pause), and at once when the field is left: a
 * click elsewhere, Enter, Esc, the keyboard's Cancel or closing Properties. Esc never takes the text
 * back. A value `save` refuses (an empty name) is not kept: the field shows the saved one again once left.
 */
function PropertyField({ id, label, saved, placeholder, maxLength, selected, disabled, keyboard, onSelect, onCloseKeyboard, onLeave, save, preview }: {
  id: string; label: string; saved: string; placeholder?: string; maxLength: number; selected: boolean; disabled: boolean;
  keyboard: boolean; onSelect: () => void; onCloseKeyboard: () => void; onLeave: () => void; save: (value: string) => Promise<void> | void;
  /** Shown beside the field while it is selected or under the pointer, with what it holds now. */
  preview?: (value: string, field: React.RefObject<HTMLElement | null>, shown: boolean) => ReactNode;
}) {
  const field = useRef<HTMLInputElement>(null);
  const [pointed, setPointed] = useState(false);
  const inputId = useId();
  const [value, setValue] = useState(saved);
  const [typing, setTyping] = useState(false);
  const [busy, setBusy] = useState(false);
  const latest = useRef({ value, save });
  latest.current = { value, save };
  const timer = useRef<number | undefined>(undefined);
  // One save at a time, in the order typed; a newer value waits for the running one and replaces any older one waiting.
  const queue = useRef<{ running: boolean; next?: string; sent: string }>({ running: false, sent: saved });
  const mounted = useRef(true);
  const run = async () => {
    const pending = queue.current;
    if (pending.running) return;
    pending.running = true;
    if (mounted.current) setBusy(true);
    while (pending.next !== undefined) {
      const next = pending.next;
      pending.next = undefined;
      if (next === pending.sent) continue;
      pending.sent = next;
      try { await latest.current.save(next); } catch { /* save reports its own errors */ }
    }
    pending.running = false;
    if (mounted.current) setBusy(false);
  };
  const flush = (next = latest.current.value) => {
    window.clearTimeout(timer.current);
    timer.current = undefined;
    queue.current.next = next;
    void run();
  };
  const change = (next: string) => {
    setValue(next);
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => flush(next), propertySaveDelay);
  };
  // Closing Properties saves what is still waiting.
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      if (timer.current !== undefined) flush();
    };
  }, []);
  // The saved value comes back into the field only once nobody is typing in it and nothing is left to save,
  // so an autosave never trims or replaces text mid-word.
  const editing = typing || keyboard;
  useEffect(() => {
    if (editing || busy || timer.current !== undefined) return;
    queue.current.sent = saved;
    setValue(saved);
  }, [saved, editing, busy]);
  const leave = () => {
    flush();
    field.current?.blur();
    onLeave();
  };
  return <div className="game-launch-options-control"
    onPointerEnter={preview && (() => setPointed(true))} onPointerLeave={preview && (() => setPointed(false))}>
    {preview?.(value, field, selected || typing || keyboard || pointed)}
    <label className="setup-input-label" htmlFor={inputId}>{label}</label>
    <div className="setup-input-field">
      <input ref={field} id={inputId} type="text" value={value} disabled={disabled}
        autoComplete="off" spellCheck={false} maxLength={maxLength} placeholder={placeholder} data-game-menu-action={id}
        className={"prompt-input setup-input" + (selected ? " is-focused" : "")}
        onFocus={() => { setTyping(true); onSelect(); }} onBlur={() => { setTyping(false); flush(); }}
        onChange={(event) => change(event.target.value)}
        onKeyDown={(event) => {
          if (keyboard || event.nativeEvent.isComposing) return;
          if (event.key === "Enter" || event.key === "Escape") {
            event.preventDefault();
            event.stopPropagation();
            leave();
          }
        }} />
    </div>
    {keyboard && <InlineKeyboard field={field} value={value} onChange={change} maxLength={maxLength} restoreOnCancel={false}
      onConfirm={(next) => { flush(next); onCloseKeyboard(); }} onCancel={() => { flush(); onCloseKeyboard(); }} />}
  </div>;
}

const art = <><rect x="3" y="4.5" width="18" height="15" rx="2.5" /><circle cx="8.5" cy="9.5" r="1.7" /><path d="m21 16-5-5-8.5 8.5" /></>;
// The one reason a move option is shown unavailable rather than hidden (store_game_move.rs).
const MOVE_PERMISSION_LOST = "Aster no longer has the administrator permission to move GOG games";
// Last answer per game, so reopening Properties shows the move option at once instead of adding it a moment later.
const lastMovable = new Map<string, { id: string; destinations: MoveDestination[]; unavailable?: string }>();
// Whether each display had HDR on at the last reading, for the same reason: the HDR row is there when Properties opens.
const lastDesktopHdr = new Map<string, boolean>();

const glyph = {
  properties: <path d="M4 7h16M4 12h16M4 17h16M8 5v4m8 1v4m-6 1v4" />,
  // Tabler «file-check».
  verify: <path d="M14 3v4a1 1 0 0 0 1 1h4M17 21h-10a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2h7l5 5v11a2 2 0 0 1 -2 2zM9 15l2 2l4 -4" />,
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
  // Tabler «hdr» and «device-desktop-cog».
  hdr: <path d="M3 16v-8M7 8v8M3 12h4M10 8v8h2a2 2 0 0 0 2 -2v-4a2 2 0 0 0 -2 -2h-2M17 12h2a2 2 0 1 0 0 -4h-2v8m4 0l-3 -4" />,
  systemHdr: <path d="M12 16h-8a1 1 0 0 1 -1 -1v-10a1 1 0 0 1 1 -1h16a1 1 0 0 1 1 1v7M7 20h5M9 16v4M17.001 19a2 2 0 1 0 4 0a2 2 0 1 0 -4 0M19.001 15.5v1.5M19.001 21v1.5M22.032 17.25l-1.299 .75M17.27 20l-1.3 .75M15.97 17.25l1.3 .75M20.733 20l1.3 .75" />,
  // Tabler «folder-symlink»: the same icon as moving games in Settings.
  move: <path d="M3 21v-4a3 3 0 0 1 3 -3h5M8 17l3 -3l-3 -3M3 11v-5a2 2 0 0 1 2 -2h4l3 3h7a2 2 0 0 1 2 2v8a2 2 0 0 1 -2 2h-8" />,
  // Tabler «mouse».
  // Tabler «home-minus».
  homeRemove: <path d="M19 15v-3h2l-9 -9l-9 9h2v7a2 2 0 0 0 2 2h5.5M16 19h6M9 21v-6a2 2 0 0 1 2 -2h2a2 2 0 0 1 2 2" />,
  padControl:<path d="M6 7a4 4 0 0 1 4 -4h4a4 4 0 0 1 4 4v10a4 4 0 0 1 -4 4h-4a4 4 0 0 1 -4 -4zM12 7v4" />,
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
  const fromHome = useStore((state) => state.gameMenuFromHome);
  // A running game stays on Home while it runs: removing it is offered once it is closed.
  const isRunning = useStore((state) => state.running.some((entry) => entry.id === game.id));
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
  // Andrea, 21 Dec: an emulated game's data says which ROM it is and where it is on this PC.
  const [rom, setRom] = useState<{ id: string; path: string }>();
  useEffect(() => {
    if (!isEmulatedGame || appMenu || page !== "properties") return;
    let active = true;
    const id = current.id;
    void emulatedGameSettings(id).then(({ romPath }) => { if (active) setRom({ id, path: romPath }); }, () => {});
    return () => { active = false; };
  }, [isEmulatedGame, appMenu, page, current.id]);
  const [choosingExecutable, setChoosingExecutable] = useState(false);
  const [launchAvailable, setLaunchAvailable] = useState<{ id: string; available: boolean }>();
  // Issue #17: a shortcut's own arguments are used at launch, so the empty field shows them.
  const [shortcutArguments, setShortcutArguments] = useState<{ id: string; text: string }>();
  const [folderAvailable, setFolderAvailable] = useState<string>();
  const [cloudAvailable, setCloudAvailable] = useState<{ key: string; value: boolean }>();
  const [cloudBusy, setCloudBusy] = useState(false);
  const [wikiBusy, setWikiBusy] = useState(false);
  const openWiki = () => {
    if (wikiBusy) return;
    setWikiBusy(true);
    void invoke("open_pcgamingwiki", { id: current.id }).catch((error) => toast(errorText(error), "warn")).finally(() => setWikiBusy(false));
  };
  // Where the game can move to; the option stays hidden for games no store can move safely.
  // `unavailable`: it could move when the session started and no longer can; shown with the reason.
  const [movable, setMovable] = useState<{ id: string; destinations: MoveDestination[]; unavailable?: string } | undefined>(() => lastMovable.get(current.id));
  const [moveOpen, setMoveOpen] = useState(false);
  // «Game language», asked as the menu opens so Properties shows it at once (gameLanguages.ts).
  const languages = useGameLanguages(libraryGame, !appMenu);
  const [languageOpen, setLanguageOpen] = useState(false);
  const moving = !!useGameMove(current.id);
  const cloudPending = useRef(false);
  // The text field whose on-screen keyboard is open: name, «Sort as» or launch options.
  const [editing, setEditing] = useState<string | null>(null);
  const setLaunchKeyboard = (open: boolean) => setEditing(open ? "property-launch-options" : null);
  const [saving, setSaving] = useState(false);
  const changingVisibility = useRef(false);
  const savedOptions = prefs?.gameLaunchOptions?.[current.id] ?? "";
  const steamWays = current.source === "steam" ? prefs?.steamLaunchWays?.[current.id] : undefined;
  const [wayOpen, setWayOpen] = useState(false);
  const override = prefs?.gameDualSenseAsXbox?.[current.id];
  const padType: XboxPadType = prefs?.gameXboxPadType?.[current.id] === "xbox360" ? "xbox360" : "xboxone";
  const [padTypeOpen, setPadTypeOpen] = useState(false);
  const [driverNeeded, setDriverNeeded] = useState<ControllerDriverId | null>(null);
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
  const [hovered, setHovered] = useState<string>();
  const noteId = useId();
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
  const interactive = ownSurface && !removalOpen && !choosingExecutable && !editing && !saving && !moveOpen && !languageOpen && !padTypeOpen && !driverNeeded;
  const detailsPage = page === "metadata";
  const focused = page === "properties" ? propertyFocus : menuFocus;
  const setFocused = page === "properties" ? setPropertyFocus : setMenuFocus;
  useScrollFocus(list, page + ":" + focused);
  useEffect(() => {
    if (!cloudEligible || cloudAvailable?.key === cloudKey) return;
    let active = true;
    void cloudSavesAvailable(current.id).then((value) => {
      if (active && value) setCloudAvailable({ key: cloudKey, value });
    }).catch(() => undefined);
    return () => { active = false; };
  }, [page, cloudEligible, cloudAvailable?.key, cloudKey, current.id]);
  useEffect(() => {
    if (!libraryGame) return;
    let active = true;
    if (current.source === "custom") void gameShortcutArguments(current.id).then((text) => {
      if (active && text) setShortcutArguments({ id: current.id, text });
    }, () => {});
    void gameLaunchOptionsAvailable(current).then((available) => {
      if (active) setLaunchAvailable({ id: current.id, available });
    }, () => { if (active) setLaunchAvailable({ id: current.id, available: false }); });
    return () => { active = false; };
  }, [page, current, libraryGame]);
  useEffect(() => {
    if (!appMenu || current.site || current.installDir) return;
    let active = true;
    void gameFolderAvailable(current).then((hasFolder) => {
      if (active && hasFolder) setFolderAvailable(current.id);
    }).catch(() => {});
    return () => { active = false; };
  }, [page, appMenu, current]);
  const moveCandidate = !!libraryGame && !appMenu && current.installed && !current.site && !isEmulatedGame
    && (current.managedInstall === true || current.source === "steam" || current.source === "epic" || current.source === "gog");
  useEffect(() => {
    if (!moveCandidate) return;
    let active = true;
    void api.moveDestinations(current.id).then((destinations) => {
      const answer = { id: current.id, destinations };
      lastMovable.set(current.id, answer);
      if (active) setMovable(answer);
    }, (error) => {
      const unavailable = String(error) === MOVE_PERMISSION_LOST ? MOVE_PERMISSION_LOST : undefined;
      const answer = { id: current.id, destinations: [], unavailable };
      lastMovable.set(current.id, answer);
      if (active) setMovable(answer);
    });
    return () => { active = false; };
  }, [page, moveCandidate, current.id, current.installDir]);
  // Ubisoft games Aster can check itself (signed in to Ubisoft under Accounts), and the Epic and
  // GOG games it installed, checked against the files that install put there.
  const checksOwnFiles = current.source === "ubisoft" || (!!current.managedInstall && (current.source === "epic" || current.source === "gog"));
  const [ubisoftVerifiable, setUbisoftVerifiable] = useState<string>();
  useEffect(() => {
    if (!libraryGame || !checksOwnFiles || !current.installed) return;
    let active = true;
    void invoke<boolean>("ubisoft_can_verify", { id: current.id }).then((can) => {
      if (active) setUbisoftVerifiable(can ? current.id : undefined);
    }, () => {});
    return () => { active = false; };
  }, [page, !!libraryGame, current.id, checksOwnFiles, current.installed]);
  useEffect(() => {
    let active = true;
    void api.gameExecutable(current.id).catch(() => null).then((path) => {
      if (active) setExecutable({ id: current.id, path });
    });
    return () => { active = false; };
  }, [page, current.id, current.installDir]);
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
  // Saved as typed (PropertyField), so it never locks the page while it saves: the field keeps the caret.
  const saveLaunchOptions = async (value: string) => {
    const options = value.trim();
    const previous = useStore.getState().settings?.aster?.gameLaunchOptions;
    if (options === (previous?.[current.id] ?? "")) return;
    if (options.length > launchOptionsMaxLength || /[\x00-\x1F\x7F-\x9F]/.test(options)) {
      toast(t("Invalid launch options"), "warn");
      return;
    }
    const next = { ...previous };
    if (options) next[current.id] = options;
    else delete next[current.id];
    try {
      await patchAster({ gameLaunchOptions: next });
    } catch (error) {
      useStore.setState(({ settings }) => ({ settings: settings && { ...settings, aster: { ...settings.aster, gameLaunchOptions: previous } } }));
      toast(t("Couldn't save launch options: {error}", { error: errorText(error) }), "warn");
    }
  };
  const hdrOverride = prefs?.gameHdr?.[current.id];
  const hdrDisplay = prefs?.outputDisplay ?? "";
  const [desktopHdr, setDesktopHdr] = useState(() => lastDesktopHdr.get(hdrDisplay));
  // Asked as the menu opens, like the move option, so the row never arrives after Properties is drawn;
  // while Properties is open it follows the display.
  useEffect(() => {
    if (appMenu || !libraryGame || current.site) return;
    let active = true;
    const keep = (hdr?: boolean) => {
      if (hdr == null) lastDesktopHdr.delete(hdrDisplay);
      else lastDesktopHdr.set(hdrDisplay, hdr);
      if (active) setDesktopHdr(hdr);
    };
    const refresh = () => {
      void readDisplayModes().then(status => {
        const output = status.displays?.find(display => display.id === prefs?.outputDisplay) ?? status.displays?.[0];
        keep(output?.hdr ?? undefined);
      }, () => keep());
    };
    setDesktopHdr(lastDesktopHdr.get(hdrDisplay));
    refresh();
    if (page !== "properties") return () => { active = false; };
    const timer = window.setInterval(refresh, 4000);
    window.addEventListener("focus", refresh);
    return () => { active = false; window.clearInterval(timer); window.removeEventListener("focus", refresh); };
  }, [page === "properties", appMenu, !!libraryGame, current.site, prefs?.outputDisplay]);
  const changeHdr = async (value?: boolean) => {
    if (saving) return;
    setSaving(true);
    try {
      await commitSettings(settings => {
        const gameHdr = { ...settings.aster?.gameHdr };
        if (value === undefined) delete gameHdr[current.id];
        else gameHdr[current.id] = value;
        return { ...settings, aster: { ...settings.aster, gameHdr } };
      });
    } catch (error) {
      toast(errorText(error), "warn");
    } finally { setSaving(false); }
  };
  const toggleDualSense = async () => {
    setSaving(true);
    try {
      // Turning it on without the driver did nothing and said nothing: say what is missing instead.
      const driver: ControllerDriverId = padType === "xbox360" ? "xbox-360" : "xbox-one";
      if (!dualSenseAsXbox && !await controllerDriverReady(driver)) {
        void api.log("info", `virtual pad: ${driver} driver missing, option left off`);
        return setDriverNeeded(driver);
      }
      await commitSettings((settings) => {
        const next = { ...settings.aster?.gameDualSenseAsXbox };
        next[current.id] = !dualSenseAsXbox;
        return { ...settings, aster: { ...settings.aster, gameDualSenseAsXbox: next } };
      });
      // A game in progress follows at once.
      await gameDualSenseLive(current.id, !dualSenseAsXbox);
    } catch (error) {
      toast(errorText(error), "warn");
    } finally {
      setSaving(false);
    }
  };
  const choosePadType = async (type: XboxPadType) => {
    setSaving(true);
    try {
      if (type === "xbox360" && !await controllerDriverReady("xbox-360")) {
        void api.log("info", "virtual pad: xbox-360 driver missing, controller type left as it was");
        return setDriverNeeded("xbox-360");
      }
      await commitSettings((settings) => {
        const next = { ...settings.aster?.gameXboxPadType };
        if (type === "xbox360") next[current.id] = type;
        else delete next[current.id];
        return { ...settings, aster: { ...settings.aster, gameXboxPadType: next } };
      });
      // A game in progress gets the other pad at once: the one it has is taken away first.
      if (dualSenseAsXbox) {
        await gameDualSenseLive(current.id, false);
        await gameDualSenseLive(current.id, true);
      }
    } catch (error) {
      toast(errorText(error), "warn");
    } finally {
      setSaving(false);
    }
  };
  // Andrea, 19 Dec: an app can do without Aster's pad mouse and keyboard; on by default.
  const padControlOff = !!prefs?.appPadControlOff?.[current.id];
  const togglePadControl = async () => {
    setSaving(true);
    try {
      await commitSettings((settings) => {
        const next = { ...settings.aster?.appPadControlOff };
        if (padControlOff) delete next[current.id];
        else next[current.id] = true;
        return { ...settings, aster: { ...settings.aster, appPadControlOff: next } };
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
    // Pinning a game taken off Home brings it back.
    const removedAt = state.settings?.aster?.homeRemovedAt;
    const removal = !pins.includes(current.id) && removedAt?.[current.id]
      ? { homeRemovedAt: Object.fromEntries(Object.entries(removedAt).filter(([id]) => id !== current.id)) } : {};
    setSaving(true);
    try {
      await patchAster({ homePinnedGames: next, homePinAddedAt: dates, ...removal });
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
      // Issue #15: only from Home's row. The game leaves the row alone and comes back the next time it is played.
      ...(libraryGame && fromHome && !isRunning ? [{
        id: "home-remove", label: t("Remove from Home"), icon: glyph.homeRemove,
        run: () => { if (!saving) void removeFromHome(current).then((done) => { if (done) onClose(); }); },
      }] : []),
    ] : []),
    ...(appMenu && libraryGame ? [{ id: "remove-app", label: t("Remove"),
      icon: <path d="M4 6h16M9 6V3h6v3M6 6l1 14h10l1-14M10 10v6m4-6v6" />, run: () => setRemovalOpen(true) }] : []),
  ];
  const properties: Item[] = [
    // Name and «Sort as» are text fields always in view, like Launch options (Andrea, 21 Dec).
    // «Sort as», as in Steam: seen only here, it changes only the Library's alphabetical order.
    ...(libraryGame ? [{ id: "property-name", run: () => setEditing("property-name") },
      { id: "property-sort-name", run: () => setEditing("property-sort-name") },
      // «Tag» (Andrea, 21 Dec): a personal note shown over the cover when the game is selected.
      { id: "property-tag", run: () => setEditing("property-tag") }] : []),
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
    // Steam's «Move install folder», for every store where Aster can move a game safely: a popup
    // with the destinations, then the move runs in the RS menu.
    ...(movable?.id === current.id && movable.destinations.length && !moving ? [{ id: "property-move", label: t("Move install folder"),
      icon: glyph.move, run: () => setMoveOpen(true) }] : []),
    ...(movable?.id === current.id && movable.unavailable && !moving ? [{ id: "property-move", label: t("Move install folder"),
      icon: glyph.move, note: t(movable.unavailable), run: () => toast(t(movable.unavailable!), "warn", "system", current.id) }] : []),
    // Steam's «Verify integrity of game files», done by Aurelia; progress shows in the pill.
    ...(libraryGame && current.source === "steam" && current.installed ? [{ id: "property-verify", label: t("Verify game files"), icon: glyph.verify,
      run: () => void api.steamVerifyGame(current.id).catch((error) => toast(errorText(error), "warn")) }] : []),
    // The same for Ubisoft games, done by Aster from Ubisoft's manifest, and for the Epic and GOG
    // games Aster installed; progress shows in the pill.
    ...(libraryGame && checksOwnFiles && current.installed && ubisoftVerifiable === current.id ? [{ id: "property-verify",
      label: t("Verify game files"), icon: glyph.verify,
      run: () => void invoke("ubisoft_verify_game", { id: current.id }).catch((error) => toast(errorText(error), "warn")) }] : []),
    ...(localPath ? [{ id: "property-executable", label: t("Change executable"), icon: glyph.executable,
      run: () => { if (!saving) setChoosingExecutable(true); } }] : []),
    ...(libraryGame && !appMenu ? [{ id: "property-hidden", label: t("Hide game"), icon: glyph.hidden,
      checked: !!libraryGame.hidden, run: () => void toggleHidden() }] : []),
    ...(libraryGame && !appMenu && !current.site && desktopHdr != null ? [{
      id: "property-hdr", label: "HDR", icon: glyph.hdr, checked: hdrOverride ?? desktopHdr,
      note: t(hdrOverride == null ? "Follows the display's HDR setting." : "HDR changes only while this game is running."),
      run: () => void changeHdr(!(hdrOverride ?? desktopHdr)),
    }] : []),
    ...(libraryGame && !appMenu && !current.site && hdrOverride != null ? [{
      id: "property-hdr-reset", label: t("Use system HDR setting"), icon: glyph.systemHdr,
      run: () => { setPropertyFocus("property-hdr"); void changeHdr(); },
    }] : []),
    ...(eligible && dualSenseAsXbox != null ? [{ id: "property-dualsense-xbox", label: t("Use controller as Xbox One controller"), icon: XBOX_PAD_ICON,
      checked: dualSenseAsXbox, run: () => { if (!saving) void toggleDualSense(); } }] : []),
    ...(eligible && dualSenseAsXbox ? [{ id: "property-pad-type", run: () => setPadTypeOpen(true),
      note: t("Some games recognize only the Xbox 360 controller. If the controller does nothing in this game, choose Xbox 360.") }] : []),
    // Andrea, 16 Dec: an anti-cheat warned about Gears of War: E-Day. Off by default, one game at a time.
    ...(libraryGame && !appMenu && !current.site && !isEmulatedGame ? [{ id: "property-compositor-off",
      label: t("Turn off Aster's compositor"), icon: glyph.compositor, checked: compositorOff,
      note: t("If the game has an anti-cheat system or compatibility problems, turn this option on."),
      run: () => { if (!saving) void toggleCompositor(); } }] : []),
    ...(libraryGame && appMenu && !current.site ? [{ id: "property-pad-control",
      label: t("Mouse and keyboard with the controller"), icon: glyph.padControl, checked: !padControlOff,
      note: t("Aster moves the pointer and types for you in this app. Turn it off if the app already works with a controller."),
      run: () => { if (!saving) void togglePadControl(); } }] : []),
    ...(launchAvailable?.id === current.id && launchAvailable.available
      ? [{ id: "property-launch-options", run: () => setLaunchKeyboard(true) }] : []),
    // Tabler «external-link»: the game's page opens in the browser.
    ...(eligible ? [{ id: "property-pcgamingwiki", label: "PCGamingWiki", busy: wikiBusy,
      icon: <path d="M12 6h-6a2 2 0 0 0 -2 2v10a2 2 0 0 0 2 2h10a2 2 0 0 0 2 -2v-6M11 13l9 -9M15 4h5v5" />, run: openWiki }] : []),
    // Tabler «player-play».
    ...(libraryGame && steamWays && steamWays.options.length > 1 ? [{ id: "property-steam-way", label: t("Steam launch option"),
      icon: <path d="M7 4v16l13 -8z" />, note: steamWays.always && steamWays.options.includes(steamWays.always) ? steamWays.always : t("Ask every time"),
      run: () => setWayOpen(true) }] : []),
    ...(languages && libraryGame ? [{ id: "property-language", run: () => setLanguageOpen(true) }] : []),
  ];
  const rows = page === "properties" ? properties : actions;
  const index = Math.max(0, rows.findIndex((item) => item.id === focused));
  const selectedField = ownSurface ? rows[index]?.id : undefined;
  // Andrea, 22 Dec: a row's explanation opens right under that row, only while the pointer or the focus is on it.
  const noteRow = (rows.find((item) => item.id === hovered) ?? (ownSurface ? rows[index] : undefined))?.id;
  useLayoutEffect(() => {
    // A field keeps the caret only while it is the selected row.
    const active = document.activeElement;
    if (!editing && active instanceof HTMLInputElement && items.current?.contains(active)
      && active.dataset.gameMenuAction !== selectedField) body.current?.focus({ preventScroll: true });
  }, [selectedField, editing]);
  // The property fields save as they are typed (PropertyField): these only save, the keyboard stays open.
  // Each compares with what the store holds now, so a save that changes nothing isn't sent.
  const storedGame = () => useStore.getState().games.find((game) => game.id === current.id);
  const saveName = async (value: string) => {
    const name = value.trim();
    // An empty name is never saved: the last one stays.
    if (!libraryGame || !name || name === (storedGame()?.name ?? current.name)) return;
    try {
      useStore.setState({ games: await api.renameGame(current.id, name) });
    } catch (error) {
      toast(errorText(error), "warn");
    }
  };
  const saveSortName = async (value: string) => {
    const sortAs = value.trim();
    if (!libraryGame || sortAs === (storedGame()?.sortAs ?? "")) return;
    try {
      // The games come back in their new order and every list sorted by name follows at once.
      useStore.setState({ games: await api.setSortName(current.id, sortAs) });
    } catch (error) {
      toast(errorText(error), "warn");
    }
  };
  const saveTag = async (value: string) => {
    // Blank, spaces included, is no tag: the server removes it.
    const tag = value.trim();
    if (!libraryGame || tag === (storedGame()?.userTag?.trim() ?? "")) return;
    try {
      useStore.setState({ games: await api.setGameTag(current.id, tag) });
    } catch (error) {
      toast(errorText(error), "warn");
    }
  };
  const fields: Record<string, { label: string; saved: string; placeholder?: string; maxLength: number; save: (value: string) => Promise<void>;
    preview?: (value: string, field: React.RefObject<HTMLElement | null>, shown: boolean) => ReactNode }> = {
    "property-name": { label: t("Name"), saved: current.name, maxLength: 180, save: saveName },
    "property-sort-name": { label: t("Sort as"), saved: libraryGame?.sortAs ?? "", placeholder: current.name, maxLength: 180,
      save: saveSortName },
    "property-tag": { label: t("Tag"), saved: libraryGame?.userTag ?? "", placeholder: t("Add a personal note here"), maxLength: 180,
      save: saveTag, preview: (value, field, shown) => <TagPreview game={current} text={value} anchor={field} shown={shown && ownSurface} /> },
    "property-launch-options": { label: t("Launch options"), saved: savedOptions,
      placeholder: shortcutArguments?.id === current.id ? shortcutArguments.text : t("Example: -windowed"),
      maxLength: launchOptionsMaxLength, save: saveLaunchOptions },
  };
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
    // Andrea, 21 Dec: of a local or emulated game, «Local game» and «Installed» say nothing new. Only a store's
    // game names where it comes from, and a local one its state when its files are gone.
    ...(current.source !== "custom" ? [[t("Source"), sourceLabel(current)] as [string, ReactNode]] : []),
    ...(current.source !== "custom" || !current.installed
      ? [[t("Installation status"), current.installed ? t("Installed") : t("Game not installed")] as [string, ReactNode]] : []),
    ...(executablePath ? [[t("Executable"), <span className="game-menu-fact-file">
      <span className="game-menu-fact-file-name">{fileName(executablePath)}</span>
      <span className="game-menu-fact-file-path">{executablePath}</span>
    </span>] as [string, ReactNode]] : []),
    ...(rom?.id === current.id && rom.path ? [[t("ROM file"), <span className="game-menu-fact-file">
      <span className="game-menu-fact-file-name">{fileName(rom.path)}</span>
      <span className="game-menu-fact-file-path">{rom.path}</span>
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
            if (item.id === "property-language" && languages && libraryGame) return <GameLanguageField key={item.id} game={libraryGame}
              languages={languages} selected={selectedField === item.id} open={languageOpen && ownSurface}
              onOpen={() => setLanguageOpen(true)} onClose={() => setLanguageOpen(false)} onSelect={() => setPropertyFocus(item.id)} />;
            if (item.id === "property-pad-type") return <Fragment key={item.id}><GamePadTypeField type={padType}
              selected={selectedField === item.id} open={padTypeOpen && ownSurface}
              onOpen={() => setPadTypeOpen(true)} onClose={() => setPadTypeOpen(false)} onSelect={() => setPropertyFocus(item.id)}
              onChoose={(type) => { if (!saving) void choosePadType(type); }} />
              <div className={`game-property-note${noteRow === item.id ? " is-shown" : ""}`}>
                <p role="note" className="setting-sub">{item.note}</p>
              </div></Fragment>;
            const field = fields[item.id];
            if (field) return <PropertyField key={item.id} id={item.id} {...field} selected={selectedField === item.id}
              disabled={saving} keyboard={editing === item.id} onSelect={() => setPropertyFocus(item.id)}
              onCloseKeyboard={() => setEditing(null)} onLeave={() => body.current?.focus({ preventScroll: true })} />;
            const toggle = item.checked !== undefined;
            return <Fragment key={item.id}><button type="button" data-game-menu-action={item.id}
              role={toggle ? "switch" : undefined} aria-checked={item.checked} aria-busy={item.busy || undefined}
              aria-describedby={item.note ? `${noteId}-${item.id}` : undefined}
              onMouseEnter={() => setHovered(item.id)} onMouseLeave={() => setHovered((id) => id === item.id ? undefined : id)}
              className={`setting${toggle ? " game-property-toggle" : ""}${i === index ? " is-focused" : ""}`} onFocus={() => setFocused(item.id)}
              onClick={() => { setFocused(item.id); item.run(); }}>
              <span className="game-menu-mark"><MenuIcon>{item.icon}</MenuIcon></span>
              <span className="setting-label">{item.label}</span>
              {toggle && <span aria-hidden="true" className={`switch${item.checked ? " on" : ""}`}><span /></span>}
            </button>
            {page === "properties" && item.note && <div className={`game-property-note${noteRow === item.id ? " is-shown" : ""}`}>
              <p id={`${noteId}-${item.id}`} role="note" className="setting-sub">{item.note}</p>
            </div>}</Fragment>;
          })}
        </div>
      </div>
      {driverNeeded && <ControllerDriverNeeded id={driverNeeded} close={() => setDriverNeeded(null)} />}
      {wayOpen && steamWays && <SteamWayChooser name={current.name} ways={steamWays.options} always={steamWays.always}
        close={() => setWayOpen(false)} choose={(way) => {
          setWayOpen(false);
          void patchAster({ steamLaunchWays: { ...prefs?.steamLaunchWays, [current.id]: { options: steamWays.options, ...(way ? { always: way } : {}) } } }).catch(() => {});
        }} />}
      <AnimatePresence onExitComplete={() => { if (removed.current) onClose(); }}>
        {removalOpen && <AppRemovalConfirmation name={current.name}
          close={() => setRemovalOpen(false)} confirm={async () => {
            removed.current = await removeAppFromAster(current);
            setRemovalOpen(false);
          }} />}
      </AnimatePresence>
      <AnimatePresence>{moveOpen && <MoveInstallDialog key="move" game={current}
        destinations={movable?.id === current.id ? movable.destinations : undefined} onClose={() => setMoveOpen(false)} />}</AnimatePresence>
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

