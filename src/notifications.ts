import { create } from "zustand";
import { NoticeClocks } from "./noticeQueue";
import { t } from "./i18n";
import type { ControllerBattery, PadProfile } from "./padProfiles";

export type NotificationCategory = "system" | "installs" | "achievements" | "discord" | "steamFriends" | "stremio";
export type NoticeTheme = "glass" | "xbox" | "playstation" | "gog" | "epic" | "android16";
export const NOTICE_THEMES: Record<NoticeTheme, string> = {
  glass: "Aster", xbox: "XBOX", playstation: "PlayStation", gog: "GOG Galaxy", epic: "Epic Games", android16: "Android",
};
export const ACHIEVEMENT_PROVIDERS = {
  steam: "Steam", epic: "Epic Games", gog: "GOG", xbox: "Xbox", retroachievements: "RetroAchievements",
  ea: "EA app", battlenet: "Battle.net", rpcs3: "RPCS3", shadps4: "shadPS4", vita3k: "Vita3K", xenia: "Xenia",
} as const;
export type AchievementProvider = keyof typeof ACHIEVEMENT_PROVIDERS;
export type NoticeMedia = {
  /** The game at unlock time, independent of the description and current library. */
  gameTitle?: string;
  /** Only the square artwork slot, in priority order. Confirm the decoded shape before revealing. */
  squareCovers?: string[];
  /** Request 105: a controller that has just connected. Its Home button and battery are the whole notice. */
  controller?: { padId?: number; profile: PadProfile; battery: ControllerBattery };
  /** Gaming Mode's volume (Andrea, 14 Dec): the level somebody other than Aster's sliders has just set. */
  volume?: { level: number; muted: boolean };
  /** No sound: one already played for the same moment (a device coming on, request 106). */
  silent?: boolean;
  /** A fixed time on screen instead of the category's (the controller notice lasts three seconds). */
  duration?: number;
  /** Shown above the game or app in front as well, like an achievement: the answer to a pad shortcut made there. */
  overGame?: boolean;
  /** The pad's mouse and keyboard shortcut was used: whether the pad is now a mouse and keyboard. */
  padControl?: { mouse: boolean };
  /** Where selecting the notice leads, besides a game: «aster-update» opens Settings → Aster updates. */
  open?: "aster-update";
  icon?: string | null; /** An app the notice comes from (an AsterIcon brand, e.g. "stremio"): shown instead of the category's icon. */ brand?: string; detail?: string; eventId?: string; /** The game the notice is about: opening it in the history goes to that game. */ gameId?: string; kind?: "achievement" | "message" | "friend" | "invite" | "controller"; provider?: AchievementProvider };
const noticeSounds = import.meta.glob<string>(["./assets/notifications/*/*.wav", "!./assets/notifications/nintendo/*.wav"],
  { eager: true, query: "?url", import: "default" });

export type NotificationTone = "info" | "good" | "warn";
export type NotificationPosition = "top-right" | "top-center" | "top-left" | "bottom-right" | "bottom-center" | "bottom-left";
export interface NotificationPreference {
  showBanner: boolean;
  /** Andrea, 14 Dec: «solo banner». False keeps the notice out of the history. */
  keepHistory: boolean;
  duration: number;
  volume: number | null;
}
/** Andrea, 19 Dec: banners at 100 % (as before), 75 % or 50 % of their size, in Aster and over a game. */
export const NOTIFICATION_SIZES = [100, 75, 50] as const;
export type NotificationSize = typeof NOTIFICATION_SIZES[number];
type NotificationGlobal = { theme: NoticeTheme; volume: number; position: NotificationPosition; size: NotificationSize };
export type NoticeMessage = { key: string; vars?: Record<string, string | number> };
export const TEXTURE_SERVER_UNREACHABLE = "Cannot reach the Texture Pack server. If you use a VPN, try turning it off.";
export interface Notice {
  id: string;
  /** Confirmed Discord account at receipt. Never infer ownership from a display name. */
  discordAccount?: string;
  text: string;
  message?: NoticeMessage;
  tone: NotificationTone;
  category: NotificationCategory;
  at: number;
  media?: NoticeMedia;
}
type Banner = Notice & { theme: NoticeTheme; position?: NotificationPosition };
type Preferences = Record<NotificationCategory, NotificationPreference>;

export const NOTIFICATION_CATEGORIES: NotificationCategory[] = ["system", "installs", "achievements", "discord", "steamFriends", "stremio"];
export const NOTIFICATION_LABELS: Record<NotificationCategory, string> = {
  system: "System", installs: "Installs and downloads", achievements: "Achievements", discord: "Discord", steamFriends: "Steam Friends", stremio: "Stremio",
};
export const NOTICE_ICONS: Record<NotificationCategory, string> = {
  system: "notifications", installs: "download", achievements: "trophy", discord: "discord", steamFriends: "steam", stremio: "stremio",
};
export const NOTIFICATION_POSITIONS: NotificationPosition[] = ["top-left", "top-center", "top-right", "bottom-left", "bottom-center", "bottom-right"];
export const POSITION_LABELS: Record<NotificationPosition, string> = {
  "top-center": "Top center", "bottom-center": "Bottom center", "top-right": "Top right", "top-left": "Top left", "bottom-right": "Bottom right", "bottom-left": "Bottom left",
};
export const NOTIFICATION_DURATIONS = [2000, 3800, 4500, 6000, 9000];
const DEFAULT_NOTIFICATION_VOLUME = 100;
const NOTICE_TIMING: Record<NoticeTheme, [entrance: number, exit: number]> = {
  xbox: [1800, 1150], playstation: [1000, 500], gog: [1600, 500], epic: [920, 650],
  android16: [1300, 520], glass: [1400, 560],
};

const HISTORY_KEY = "aster.notificationHistory";
const ACHIEVEMENT_EVENTS_KEY = "aster.achievementNoticeIds";
const ACHIEVEMENT_EVENTS_LIMIT = 1024;
const ACHIEVEMENT_EVENTS_AGE = 24 * 60 * 60 * 1000;
const SETTINGS_KEY = "aster.notificationPreferences";
const LIMIT = 80;
const defaults: NotificationPreference = { showBanner: true, keepHistory: true, duration: 4500, volume: null };
const TONES: NotificationTone[] = ["info", "good", "warn"];

function load(key: string): unknown {
  try { return JSON.parse(localStorage.getItem(key) ?? "null"); }
  catch { return null; }
}

function save(key: string, data: unknown) {
  try { localStorage.setItem(key, JSON.stringify(data)); }
  catch { /* The current session remains usable if persistent storage is disabled. */ }
}

let achievementNotices: Map<string, number> | undefined;
function rememberAchievementNotice(id: string, at: number) {
  if (!achievementNotices) {
    achievementNotices = new Map();
    const stored = load(ACHIEVEMENT_EVENTS_KEY);
    if (Array.isArray(stored)) for (const entry of stored.slice(-ACHIEVEMENT_EVENTS_LIMIT)) {
      if (Array.isArray(entry) && /^[a-f0-9]{64}$/.test(entry[0]) && Number.isFinite(entry[1])) achievementNotices.set(entry[0], entry[1]);
    }
  }
  for (const [key, seen] of achievementNotices) {
    if (at - seen > ACHIEVEMENT_EVENTS_AGE || seen > at) achievementNotices.delete(key);
  }
  if (achievementNotices.has(id)) return false;
  achievementNotices.set(id, at);
  if (achievementNotices.size > ACHIEVEMENT_EVENTS_LIMIT) achievementNotices.delete(achievementNotices.keys().next().value!);
  save(ACHIEVEMENT_EVENTS_KEY, [...achievementNotices]);
  return true;
}

const volumeLevel = (value: unknown) => typeof value === "number" && Number.isFinite(value)
  ? Math.round(Math.max(0, Math.min(100, value))) : undefined;

function readGlobal(): NotificationGlobal {
  const saved = load(SETTINGS_KEY) as {
    global?: Partial<NotificationGlobal>;
    system?: { position?: NotificationPosition };
  } | null;
  const data = saved?.global;
  const position = [data?.position, saved?.system?.position]
    .find((candidate): candidate is NotificationPosition => !!candidate && NOTIFICATION_POSITIONS.includes(candidate));
  return {
    theme: data?.theme && Object.prototype.hasOwnProperty.call(NOTICE_THEMES, data.theme) ? data.theme : "glass",
    volume: volumeLevel(data?.volume) ?? DEFAULT_NOTIFICATION_VOLUME,
    position: position ?? (saved ? "bottom-right" : "top-right"),
    size: NOTIFICATION_SIZES.find((size) => size === data?.size) ?? 100,
  };
}

function readPreferences(): Preferences {
  const raw = load(SETTINGS_KEY) as Partial<Record<NotificationCategory, Partial<NotificationPreference>>> | null;
  const initial: Record<NotificationCategory, Partial<NotificationPreference>> = {
    system: { keepHistory: false, duration: 3800 },
    installs: {},
    achievements: { duration: 6000 },
    discord: { duration: 6000, volume: 100 },
    steamFriends: { duration: 6000 },
    stremio: { keepHistory: false },
  };
  return Object.fromEntries(NOTIFICATION_CATEGORIES.map((id) => {
    const data = (raw ?? initial)[id];
    return [id, {
      showBanner: data?.showBanner !== false || data?.keepHistory === false,
      keepHistory: data?.keepHistory !== false,
      duration: typeof data?.duration === "number" && NOTIFICATION_DURATIONS.includes(data.duration) ? data.duration : defaults.duration,
      volume: volumeLevel(data?.volume) ?? defaults.volume,
    }];
  })) as Preferences;
}

function readNoticeArchive() {
  const values = load(HISTORY_KEY);
  if (!Array.isArray(values)) return [];
  return values.filter((item): item is Notice => !!item && typeof item.id === "string"
    && typeof item.text === "string" && Number.isFinite(item.at) && Math.abs(item.at) <= 8.64e15
    && TONES.includes(item.tone) && NOTIFICATION_CATEGORIES.includes(item.category)
    // Andrea, 14 Dec: the notices about an app being closed or left in the background are gone, the saved ones too.
    && !/^(Closed .+|Closing .+…|.+ is running in the background without a window\. Close it from Control Center\.)$/.test(item.text)).slice(0, LIMIT);
}

// Keep one bounded archive. Publishing only the active view covers both the
// history and the widget, even after a restart before Discord has signed in.
let noticeArchive = readNoticeArchive();
let discordNoticeAccount: string | undefined;
function visibleNotice(entry: Notice) {
  return entry.category !== "discord" || (!!discordNoticeAccount && entry.discordAccount === discordNoticeAccount);
}
/** Andrea, 17 Dec: a new version of Aster is always shown, as a banner and in the history, whatever the
 *  user has chosen for the System category. */
function requiredNotice(entry: Pick<Notice, "media">) {
  return entry.media?.open === "aster-update";
}
function readHistory() {
  return noticeArchive.filter(visibleNotice);
}
/** Once Aster is up to date, the old «Aster X is available» leaves the history. */
export function dropAsterUpdateNotice() {
  if (!noticeArchive.some(requiredNotice)) return;
  noticeArchive = noticeArchive.filter((item) => !requiredNotice(item));
  save(HISTORY_KEY, noticeArchive);
  useNotifications.setState({ history: readHistory() });
}
export function setDiscordNoticeAccount(account?: string) {
  const verified = account && /^\d{16,20}$/.test(account) ? account : undefined;
  if (verified === discordNoticeAccount) return;
  discordNoticeAccount = verified;
  useNotifications.setState(state => ({
    history: readHistory(), banners: state.banners.filter(visibleNotice),
  }));
}

export const useNotifications = create(() => ({
  history: readHistory(),
  banners: [] as Banner[],
  preferences: readPreferences(),
  global: readGlobal(),
}));

export function setNotificationPreference(category: NotificationCategory, patch: Partial<NotificationPreference>) {
  const current = useNotifications.getState();
  const preferences = { ...current.preferences, [category]: { ...current.preferences[category], ...patch } };
  useNotifications.setState({ preferences });
  save(SETTINGS_KEY, { ...preferences, global: current.global });
}

export function setNotificationGlobal(values: Partial<NotificationGlobal>) {
  const state = useNotifications.getState();
  const global = { ...state.global, ...values };
  useNotifications.setState({ global });
  save(SETTINGS_KEY, { ...state.preferences, global });
}

export function removeNotification(id: string) {
  const state = useNotifications.getState();
  noticeArchive = noticeArchive.filter(entry => entry.id !== id || !visibleNotice(entry));
  save(HISTORY_KEY, noticeArchive);
  useNotifications.setState({ history: readHistory(), banners: state.banners.filter((entry) => entry.id !== id) });
}

export function clearNotificationHistory() {
  noticeArchive = noticeArchive.filter(entry => !visibleNotice(entry));
  save(HISTORY_KEY, noticeArchive);
  useNotifications.setState({ history: [] });
}

let sequence = 0;
let audio: AudioContext | undefined;
const decodedSounds = new Map<string, Promise<AudioBuffer>>();

function decodedNotice(output: AudioContext, url: string) {
  const existing = decodedSounds.get(url);
  if (existing) return existing;
  const decoded = fetch(url).then(response => {
    if (!response.ok) throw new Error("Notification sound unavailable");
    return response.arrayBuffer();
  }).then(bytes => output.decodeAudioData(bytes));
  decodedSounds.set(url, decoded);
  void decoded.catch(() => {
    if (decodedSounds.get(url) === decoded) decodedSounds.delete(url);
  });
  return decoded;
}

async function playNotice(theme: NoticeTheme, kind: string, volume: number) {
  const pack = `./assets/notifications/${theme}/`;
  const sound = noticeSounds[`${pack}${kind}.wav`] ?? noticeSounds[`${pack}system.wav`];
  if (volume <= 0 || !sound) return;
  try {
    if (!audio || audio.state === "closed") {
      audio = new AudioContext();
      decodedSounds.clear();
    }
    const output = audio;
    // A preview may be the gesture which enables playback. Resume before fetching or decoding.
    const resume = output.state === "running" ? Promise.resolve() : output.resume();
    const [buffer] = await Promise.all([decodedNotice(output, sound), resume]);
    if (output.state !== "running") return;
    const source = output.createBufferSource();
    source.buffer = buffer;
    const gain = output.createGain();
    gain.gain.value = volume / 100;
    source.connect(gain).connect(output.destination);
    source.onended = () => { source.disconnect(); gain.disconnect(); };
    source.start();
  } catch { /* Audio output may be unavailable while the notification can still render. */ }
}

// A provider can report many unlocks in one snapshot. Save history immediately,
// but give each banner its own time on screen, even above a game.
const unlockQueue: Array<{ entry: Notice; position?: NotificationPosition }> = [];
export const noticeClocks = new NoticeClocks();
let showingUnlock = false;
function nextUnlock() {
  if (showingUnlock) return;
  const next = unlockQueue.shift();
  if (!next) return;
  showingUnlock = true;
  showNotice(next.entry, false, next.position, () => { showingUnlock = false; nextUnlock(); });
}

export function notify(content: string | NoticeMessage, tone: NotificationTone = "info", category: NotificationCategory = "system", preview = false,
  media?: NoticeMedia, position?: NotificationPosition) {
  const cleaned = (typeof content === "string" ? content : t(content.key, content.vars)).trim().slice(0, 450);
  if (!cleaned) return;
  const current = useNotifications.getState();
  // A texture transfer can report an already translated error. Keep its key for
  // history and allow time to read the suggestion without changing preferences.
  const guidance = !preview && tone === "warn" && (category === "system" || category === "installs")
    && (cleaned === TEXTURE_SERVER_UNREACHABLE || cleaned === t(TEXTURE_SERVER_UNREACHABLE));
  const message = guidance ? { key: TEXTURE_SERVER_UNREACHABLE } : typeof content === "string" ? undefined : content;
  if (guidance) media = { ...media, duration: Math.max(8_000, media?.duration ?? current.preferences[category].duration) };
  const at = Date.now();
  if (!preview && category === "achievements" && media?.eventId && !rememberAchievementNotice(media.eventId, at)) return;
  const latest = current.history[0];
  if (!preview && latest?.text === cleaned && latest.category === category && at - latest.at < 800
    && latest.media?.gameId === media?.gameId && latest.media?.provider === media?.provider && latest.media?.detail === media?.detail
    && latest.media?.eventId === media?.eventId) return;
  const padId = media?.controller?.padId;
  // One banner for the pad's shortcut as well: pressed again, it changes in place.
  const id = media?.padControl ? "pad-control" : padId === undefined ? `${at.toString(36)}-${++sequence}` : `controller-${padId}`;
  const entry: Notice = { id, text: cleaned, message, tone, category, at, media };
  if (category === "discord") entry.discordAccount = discordNoticeAccount;
  // A controller coming on, or changing what it works as, is a passing sign, not something to find later in the history.
  const preference = current.preferences[category];
  const required = !preview && requiredNotice(entry);
  if (!preview && !media?.controller && !media?.padControl && (preference.keepHistory || required) && visibleNotice(entry)) {
    // The update notice comes back at every start: the history keeps only the latest one.
    const kept = required ? noticeArchive.filter((item) => !requiredNotice(item)) : noticeArchive;
    noticeArchive = [entry, ...kept].slice(0, LIMIT);
    save(HISTORY_KEY, noticeArchive);
    useNotifications.setState({ history: readHistory() });
  }
  if (category === "achievements" && !preview && preference.showBanner) {
    unlockQueue.push({ entry, position });
    nextUnlock();
    return;
  }
  showNotice(entry, preview, position);
}

/** An achievement that waited while a game held the screen in exclusive fullscreen (notice_overlay.rs),
 *  shown in Aster's own window now that the player is back. It is already in the history. */
export function showWaitingAchievement(payload: unknown) {
  const value = payload as Partial<Notice> | null;
  if (!value || value.category !== "achievements" || typeof value.text !== "string" || !value.text.trim()) return;
  const entry: Notice = {
    id: `${Date.now().toString(36)}-${++sequence}`, text: value.text.trim().slice(0, 450), tone: "good",
    category: "achievements", at: typeof value.at === "number" ? value.at : Date.now(), media: value.media,
  };
  const position = NOTIFICATION_POSITIONS.find(item => item === (value as { position?: unknown }).position);
  // Its sound already played at the unlock, from the first banner: shown now without it.
  unlockQueue.push({ entry: { ...entry, media: { ...entry.media, overGame: false, silent: true } }, position });
  nextUnlock();
}

function showNotice(entry: Notice, preview: boolean, position?: NotificationPosition, done?: () => void) {
  const { media, category, tone } = entry;
  const current = useNotifications.getState();
  const preference = current.preferences[category];
  const kind = media?.kind ?? (category === "achievements" ? "achievement" : tone === "warn" ? "warning" : category === "installs" ? "download" : "system");
  if (!preview && category === "achievements" && !preference.showBanner) {
    if (done) queueMicrotask(done);
    return;
  }
  const sound = media?.silent ? undefined
    : () => void playNotice(current.global.theme, kind, preference.volume ?? current.global.volume);
  // Without a banner the sound is the whole notice. With one, it plays as the banner comes in.
  if (!preview && !preference.showBanner && !requiredNotice(entry)) return sound?.();
  const reduceMotion = globalThis.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
  const [entrance, exit] = NOTICE_TIMING[current.global.theme];
  const duration = category === "achievements" ? preference.duration : media?.duration ?? preference.duration;
  // Achievement duration is time to read the fully opened banner, for every provider.
  const untilExit = reduceMotion ? duration : category === "achievements"
    ? entrance + duration : Math.max(entrance + 220, duration - exit);
  // An achievement, or a controller switched on, arrives while the game is in front and Aster's window is
  // behind it: the same banner is handed to the window that stays above the game. Aster in front keeps its own.
  const handover = !preview && (category === "achievements" || !!media?.controller || media?.brand === "battery" || !!media?.overGame);
  publishBanner({ ...entry, theme: current.global.theme, position }, untilExit, handover,
    done ? () => setTimeout(done, reduceMotion ? 0 : exit) : undefined, sound,
    preview || category === "achievements" || requiredNotice(entry));
}

/** A banner still waiting for room after this long is no longer news. It is dropped unseen and unheard;
 *  the history keeps it. Achievements and the notices Aster must show wait as long as it takes. */
const BANNER_WAIT_LIMIT = 10_000;

const VOLUME_NOTICE = "volume";
let lastMeterSample = 0;

function publishBanner(entry: Banner, stay: number, handover: boolean, done?: () => void, sound?: () => void, patient = true) {
  const remove = () => useNotifications.setState(state => ({
    banners: state.banners.filter(banner => banner !== entry),
  }));
  const relay = () => {
    if (!handover || !("__TAURI_INTERNALS__" in globalThis)) return;
    const { global } = useNotifications.getState();
    // Two changes can share a millisecond and reach the overlay out of order.
    // Order them before the asynchronous bridge without changing history dates.
    const meter = !!entry.media?.volume || !!entry.media?.padControl || entry.media?.controller?.padId !== undefined;
    if (meter) lastMeterSample = Math.max(lastMeterSample + 1, Math.trunc((performance.timeOrigin + performance.now()) * 1000));
    const sample = meter ? lastMeterSample : undefined;
    void import("@tauri-apps/api/core").then(({ invoke }) => invoke("notice_overlay_show", {
      notice: { ...entry, position: entry.position ?? global.position, stay, size: global.size, sample }, stay,
    })).catch(() => {});
  };
  // The sound belongs to the moment the banner comes in, not to the moment the notice was sent: several
  // at once used to ring together while their banners came one screen at a time.
  let entered = false;
  noticeClocks.put(entry.id, stay, remove, () => { entered = true; sound?.(); relay(); }, done);
  useNotifications.setState(state => ({ banners: state.banners.some(banner => banner.id === entry.id)
    ? state.banners.map(banner => banner.id === entry.id ? entry : banner)
    : [...state.banners, entry] }));
  if (!patient) setTimeout(() => {
    if (!entered && useNotifications.getState().banners.includes(entry)) remove();
  }, BANNER_WAIT_LIMIT);
}

/** Gaming Mode's volume, in the chosen notice theme: one banner that follows the level while it moves,
 *  silent and never kept in the history. Aster's own sliders never come here (volume_watch.rs). */
export function notifyVolume(level: number, muted: boolean) {
  if (!Number.isFinite(level)) return;
  const current = useNotifications.getState();
  const theme = current.global.theme;
  const volume = { level: Math.round(Math.max(0, Math.min(100, level))), muted: muted === true };
  const entry: Notice = { id: VOLUME_NOTICE, text: "Volume", tone: "info", category: "system", at: Date.now(),
    media: { volume, silent: true } };
  // Long enough to be read after its entrance, counted again from every change.
  const stay = Math.max(NOTICE_TIMING[theme][0] + 900, 2000);
  publishBanner({ ...entry, theme }, stay, true);
}

export function noticeCategoryText(notice: Pick<Notice, "category" | "media">) {
  const category = t(NOTIFICATION_LABELS[notice.category]);
  const provider = notice.media?.provider && ACHIEVEMENT_PROVIDERS[notice.media.provider];
  return provider ? `${category} · ${provider}` : category;
}

let systemPreview = 0;
export function previewNotification(category: NotificationCategory) {
  switch (category) {
    case "achievements":
      return notify({ key: "Example achievement" }, "good", category, true, { kind: "achievement", detail: t("Example of what the achievement is for") });
    case "discord":
      return notify({ key: "Example Discord message" }, "info", category, true, { kind: "message" });
    case "steamFriends":
      return notify({ key: "{name} invited you to play", vars: { name: "Giulia" } }, "info", category, true, { kind: "invite" });
    case "installs":
    case "stremio":
      return notify({ key: "Download complete" }, "good", category, true);
    default:
      // Repeated tests also preview controller and error sounds without adding another setting.
      switch (systemPreview++ % 3) {
        case 1: return notify({ key: "Controller connected" }, "info", category, true, { kind: "controller" });
        case 2: return notify({ key: "Example notification" }, "warn", category, true);
        default: return notify({ key: "Example notification" }, "info", category, true);
      }
  }
}


// Older histories stored an already formatted sentence. Recognize the stable formats
// so they can follow the current interface language without rewriting the saved entries.
export function noticeText({ text, message }: Notice): string {
  if (message && typeof message.key === "string" && message.key)
    return t(message.key, message.vars);
  if (text.startsWith("Couldn't check for updates:")) return t("Couldn't check for updates");
  if (text === "1 new game found") return t(text);
  const found = /^(\d+) new games found$/.exec(text);
  if (found) return t("{n} new games found", { n: Number(found[1]) });
  const added = /^Added (.+) to favorites$/.exec(text);
  if (added) return t("Added {name} to favorites", { name: added[1] });
  const removed = /^Removed (.+) from favorites$/.exec(text);
  if (removed) return t("Removed {name} from favorites", { name: removed[1] });
  const played = /^(.+): \+(\d+)\s+min played$/.exec(text);
  if (played) return t("{name}: +{min} min played", { name: played[1], min: Number(played[2]) });
  const appRemoved = /^Removed (.+) from Apps$/.exec(text);
  if (appRemoved) return t("Removed {name} from Apps", { name: appRemoved[1] });
  const appOpened = /^Opened (.+)$/.exec(text);
  if (appOpened) return t("Opened {name}", { name: appOpened[1] });
  const appClosed = /^Closed (.+)$/.exec(text);
  if (appClosed) return t("Closed {name}", { name: appClosed[1] });
  return t(text);
}
