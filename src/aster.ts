import type { InterfaceMusicSettings } from "./interfaceMusic";
import { api, isTauri } from "./api";
import type { ServiceLinks } from "./serviceLinks";
import { HOME_MEDIA, musicFolders } from "./homeMedia";
import { t } from "./i18n";
import { transitionTheme } from "./themeTransition";
import { commitSettings, saveSettings, useStore, type View } from "./store";
import type { AccountsStatus, AsterSettings, BuiltinTab, Game, Settings, TabRule, WidgetId } from "./types";

export const BUILTIN_TABS: { id: BuiltinTab; label: string; icon: string; optional?: boolean; required?: boolean }[] = [
  { id: "home", label: "Home", icon: "home" },
  // What to play this evening: a few installed games, each proposed for its own reason.
  { id: "tonight", label: "For you", icon: "clock" },
  { id: "library", label: "Library", icon: "library" },
  // Shown once a console game is in the library: every game, the favourites and one collection per console.
  { id: "emulation", label: "Emulation", icon: "arcade" },
  { id: "apps", label: "Apps", icon: "apps" },
  { id: "discord", label: "Discord", icon: "discord" },
  { id: "xboxstore", label: "Xbox Store", icon: "xbox" },
  { id: "gamepass", label: "XBOX Game Pass", icon: "gamepass" },
  { id: "steam", label: "Steam Store", icon: "steam" },
  { id: "music", label: "Music", icon: "music" },
  { id: "spotify", label: "Spotify", icon: "spotify", optional: true },
  { id: "youtubeMusic", label: "YouTube Music", icon: "youtubeMusic", optional: true },
  { id: "streaming", label: "Stremio", icon: "stremio" },
  { id: "news", label: "News", icon: "news" },
  { id: "settings", label: "Settings", icon: "settings", required: true },
];

export const DEFAULT_WIDGETS: WidgetId[] = ["activity", "weather", "news", "music", "audio", "apps", "notifications", "discord", "steamFriends", "lossless"];
export const widgetSettingsVersion = 3;
export function visibleWidgets(widgets?: WidgetId[], version?: number) {
  if (!widgets) return DEFAULT_WIDGETS;
  if ((version ?? 0) >= widgetSettingsVersion) return widgets;
  const olderDefault = DEFAULT_WIDGETS.slice(0, 6).every((id) => widgets.includes(id));
  const updated = new Set(widgets);
  if ((version ?? 0) < 2) {
    if (widgets.includes("activity")) updated.add("notifications");
    if (olderDefault) updated.add("discord");
  }
  // Migrate only the complete previous default. Keep a custom layout opt-in.
  if (DEFAULT_WIDGETS.every(id => id === "steamFriends" || id === "lossless" || updated.has(id))) updated.add("steamFriends");
  if (olderDefault || widgets.includes("audio")) updated.add("lossless");
  return [...updated];
}

export const DEFAULT_ACCENT = "#FFCF12";
export const ACCENTS = [
  ["Yellow", DEFAULT_ACCENT], ["Automatic", ""], ["Blue", "#4c85f2"], ["Green", "#329d71"], ["Orange", "#e78943"],
  ["Red", "#dc5964"], ["Purple", "#9a74e8"], ["Pink", "#d773ab"],
];

type TabOption = { id: View; label: string; icon: string; visible: boolean; available: boolean; required?: boolean };

export function legacyHiddenTabs(prefs?: AsterSettings) {
  return BUILTIN_TABS.filter(tab => tab.optional && (tab.id === "spotify" || tab.id === "youtubeMusic") &&
    prefs?.homeMedia?.[tab.id]?.shown === false).map(tab => tab.id);
}

export function tabOptions(settings: Settings | null, accounts: AccountsStatus | null, links: ServiceLinks, emulated = false) {
  const prefs = settings?.aster;
  const xbox = Boolean(accounts?.xboxGamertag?.trim()) && settings?.sources.xbox !== false;
  const availability: Partial<Record<BuiltinTab, boolean>> = {
    emulation: emulated,
    steam: accounts?.steam?.connected === true && settings?.sources.steam !== false,
    gamepass: xbox,
    xboxstore: xbox,
    music: musicFolders(prefs).some((folder) => folder.path.trim().length > 0),
    streaming: links.stremio || links.cinemaOffline,
    spotify: links.spotifyWeb || links.spotifyProfile || links.spotifyConnect,
    youtubeMusic: links.youtubeMusic,
    discord: accounts?.discordLinked === true,
  };
  const tabs: TabOption[] = BUILTIN_TABS.map((tab) => {
    const media = HOME_MEDIA.find((entry) => entry.id === tab.id);
    const saved = media ? prefs?.homeMedia?.[media.id] : undefined;
    const visible = tab.required || (prefs?.hiddenTabs ? !prefs.hiddenTabs.includes(tab.id) : !tab.optional || saved?.shown !== false);
    return { ...tab, visible, available: availability[tab.id] ?? true, icon: prefs?.tabIcons?.[tab.id] ?? (tab.id === "streaming" ? tab.icon : saved?.icon ?? tab.icon) };
  });
  for (const tab of prefs?.tabs ?? []) {
    tabs.push({ id: `custom:${tab.id}`, label: tab.name, icon: prefs?.tabIcons?.[`custom:${tab.id}`] ?? "collection", visible: !tab.hidden, available: true });
  }
  const order = new Map(prefs?.tabOrder?.map((id, index) => [id, index]));
  tabs.sort((a, b) => (order.get(a.id) ?? Infinity) - (order.get(b.id) ?? Infinity));
  if (order.has("apps") && !order.has("discord")) {
    const [discord] = tabs.splice(tabs.findIndex((tab) => tab.id === "discord"), 1);
    tabs.splice(tabs.findIndex((tab) => tab.id === "apps") + 1, 0, discord);
  }
  // A saved order from before the Tonight tab existed: it goes right after the Home.
  if (order.has("home") && !order.has("tonight")) {
    const [tonight] = tabs.splice(tabs.findIndex((tab) => tab.id === "tonight"), 1);
    tabs.splice(tabs.findIndex((tab) => tab.id === "home") + 1, 0, tonight);
  }
  // A saved order from before the Emulation tab existed: it goes right after the Library.
  if (order.has("library") && !order.has("emulation")) {
    const [emulation] = tabs.splice(tabs.findIndex((tab) => tab.id === "emulation"), 1);
    tabs.splice(tabs.findIndex((tab) => tab.id === "library") + 1, 0, emulation);
  }
  return tabs;
}

export function tabsFor(settings: Settings | null, accounts: AccountsStatus | null, links: ServiceLinks, emulated = false) {
  const options = tabOptions(settings, accounts, links, emulated);
  const shown = options.filter((tab) => tab.available && tab.visible);
  if (shown.some((tab) => !tab.required)) return shown;
  const home = options.find((tab) => tab.id === "home")!;
  return [{ ...home, visible: true }, ...shown];
}

export function tabName(tab: { id: View; label: string }) {
  return tab.id.startsWith("custom:") ? tab.label : t(tab.label);
}

export const HOME_PIN_LIMIT = 10;

// Setup and System must reflect the same saved choice, even during another settings write.
export function saveSetupPad(setupPad: boolean) {
  return commitSettings(current => ({ ...current, aster: { ...current.aster, setupPad } }));
}

export function patchAster(patch: Partial<AsterSettings>) {
  const prefs = useStore.getState().settings?.aster;
  return saveSettings({ aster: { ...prefs, ...patch } });
}

export async function persistInterfaceMusic(change: Partial<InterfaceMusicSettings>) {
  const previous = useStore.getState().settings?.aster?.interfaceMusic;
  const next = { ...previous, ...change };
  try { await patchAster({ interfaceMusic: next }); }
  catch (error) {
    const current = useStore.getState().settings;
    if (current?.aster?.interfaceMusic === next) {
      useStore.setState({ settings: { ...current, aster: { ...current.aster, interfaceMusic: previous } } });
    }
    throw error;
  }
}

/** How the PC starts. As a console, Windows starts Aster after sign-in instead of its desktop
    (shell_mode.rs); otherwise Aster is an ordinary app. Either way Aster no longer starts a second
    time from Windows' startup list. */
export async function saveStartupMode(enabled: boolean, options: Partial<AsterSettings> = {}) {
  const registered = await api.getAutostart();
  let previousShell: boolean | undefined;
  if (isTauri) {
    const { invoke } = await import("@tauri-apps/api/core");
    previousShell = await invoke<boolean>("shell_mode_status").catch(() => undefined);
    await invoke<boolean>("shell_mode_set", { enabled });
    if (registered) await api.setAutostart(false);
  } else if (registered !== enabled) await api.setAutostart(enabled);
  const previous = useStore.getState().settings;
  if (!!previous?.aster?.gamingModeDefault === enabled && !Object.keys(options).length) return;
  const pending = patchAster({ ...options, gamingModeDefault: enabled });
  const attempted = useStore.getState().settings;
  try {
    await pending;
  } catch (error) {
    if (useStore.getState().settings === attempted) useStore.setState({ settings: previous });
    if (previousShell !== undefined && previousShell !== enabled) {
      await (await import("@tauri-apps/api/core")).invoke("shell_mode_set", { enabled: previousShell }).catch(() => {});
    }
    if (registered !== (isTauri ? false : enabled)) await api.setAutostart(registered);
    throw error;
  }
}

export type StartupChoice = "off" | "desktop" | "gaming";

/** Whether Aster opens when the PC starts, and how: not at all, as an ordinary program from this user's
    startup list in Windows (Desktop Mode), or in place of the desktop (Gaming Mode). */
export async function saveStartupChoice(choice: StartupChoice) {
  await saveStartupMode(choice === "gaming");
  // saveStartupMode leaves Aster out of Windows' startup list: Desktop Mode is that entry.
  if (choice === "desktop") await api.setAutostart(true);
  api.log("info", `startup: Aster when the PC starts = ${choice}`);
}

export function setAsterTheme(theme: NonNullable<AsterSettings["theme"]>) {
  if ((useStore.getState().settings?.aster?.theme ?? "dark") === theme) return Promise.resolve();
  return transitionTheme(() => patchAster({ theme }));
}

export function matchesRule(game: Game, rule: TabRule): boolean {
  const value = rule.value?.trim().toLocaleLowerCase() ?? "";
  let matches: boolean;
  switch (rule.kind) {
    case "title": matches = game.name.toLocaleLowerCase().includes(value); break;
    case "source": matches = game.source === value; break;
    case "installed": matches = game.installed; break;
    case "favorite": matches = game.favorite; break;
    case "played": matches = game.playtimeMinutes > 0 || !!game.lastPlayed; break;
    case "unplayed": matches = game.playtimeMinutes === 0 && !game.lastPlayed; break;
    case "tag": matches = [...(game.tags ?? []), ...(game.genres ?? [])].some((tag) => tag.toLocaleLowerCase() === value); break;
    case "folder": matches = !!value && (game.installDir ?? "").toLocaleLowerCase().replaceAll("/", "\\").includes(value.replaceAll("/", "\\")); break;
    case "minutes": matches = !!value && Number.isFinite(Number(value)) && game.playtimeMinutes >= Number(value); break;
    case "size": matches = !!value && game.sizeBytes != null && Number.isFinite(Number(value)) && game.sizeBytes >= Number(value) * 1024 ** 3; break;
  }
  return rule.exclude ? !matches : matches;
}
