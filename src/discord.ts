import { useEffect, useState, useSyncExternalStore } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { api, isTauri } from "./api";
import { patchAster } from "./aster";
import { t } from "./i18n";
import { openAsterSettings } from "./settingsRoute";
import { gamesRunning, toast, useStore } from "./store";
import type { AccountsStatus, Game } from "./types";
import { notify, setDiscordNoticeAccount, setNotificationPreference, useNotifications } from "./notifications";
import { emptyGuildOrder, fillGuilds, learnGuildOrder, orderGuilds, parseGuildOrder } from "./discordGuildOrder";
import type { GuildOrder, GuildSource } from "./discordGuildOrder";

// In the browser (npm run dev) the hidden Discord WebView does not exist. With the localStorage flag
// "aster.mockDiscord" set, every discord_* command goes to the sample data of mockDiscord.ts instead;
// production builds drop the branch entirely.
const mockDiscord = import.meta.env.DEV && !isTauri && typeof localStorage !== "undefined"
  && !!localStorage.getItem("aster.mockDiscord") && localStorage.getItem("aster.mockDiscord") !== "0"
  ? import("./mockDiscord") : null;
/** Whether Discord's commands answer here: in Aster, or in the browser with the sample data. */
export const discordBridged = isTauri || !!mockDiscord;
/** `invoke` for the discord_* commands. */
export async function discordInvoke<T>(command: string, args: Record<string, unknown> = {}): Promise<T> {
  if (mockDiscord) return (await mockDiscord).mockDiscordInvoke<T>(command, args);
  return invoke<T>(command, args);
}

export const DISCORD_HOME = "https://discord.com/channels/@me";
export const DISCORD_LOGIN = "https://discord.com/login";
export const DISCORD_DOWNLOAD = "https://discord.com/download";

export type DiscordLink = { id: string; name: string; url: string; discordAccount?: string; avatar?: string };

const snowflake = /^[0-9]{16,20}$/;
const invite = /^[a-z0-9_-]{2,64}$/i;

export function discordLink(value: string) {
  try {
    const url = new URL(value.trim());
    if (url.protocol !== "https:" || url.username || url.password || url.port) return null;
    const path = url.pathname.split("/").filter(Boolean);
    if (url.hostname === "discord.gg" && path.length === 1 && invite.test(path[0])) {
      return `https://discord.gg/${path[0]}`;
    }
    if (url.hostname !== "discord.com" && url.hostname !== "www.discord.com") return null;
    if (path[0] === "invite" && path.length === 2 && invite.test(path[1])) return `https://discord.gg/${path[1]}`;
    if (path[0] !== "channels") return null;
    if (path[1] === "@me" && path.length <= 4 && path.slice(2).every((part) => snowflake.test(part))) {
      return `https://discord.com/${path.join("/")}`;
    }
    if ((path.length === 3 || path.length === 4) && path.slice(1).every((part) => snowflake.test(part))) {
      return `https://discord.com/${path.join("/")}`;
    }
    return null;
  } catch {
    return null;
  }
}

export function findDiscordApp(games: Game[]): Game | null {
  if (!isTauri) return null;
  return games.find((game) => game.kind === "app" && game.installed && !game.site && game.name.trim().toLowerCase() === "discord") ?? null;
}

export function openDiscordLogin() {
  openAsterSettings("accounts", "acc-discord");
  useStore.setState({ signInAsk: "discord" });
}

export async function openDiscordWeb() {
  if (discordBridged) {
    try {
      const accounts = await discordInvoke<AccountsStatus | null>("discord_open_login");
      if (accounts?.discordLinked) { await finishDiscordSignIn(accounts); return true; }
      return false;
    } catch {
      toast(t("Could not open Discord"), "warn");
      return;
    }
  }
  await openDiscordPage(DISCORD_HOME);
}

export async function openDiscordPage(page: typeof DISCORD_HOME | typeof DISCORD_LOGIN | typeof DISCORD_DOWNLOAD) {
  await api.openUrl(page).catch(() => toast(t("Could not open Discord"), "warn"));
}

export async function openDiscordLink(value: string) {
  const url = discordLink(value);
  if (!url) {
    toast(t("Use a Discord channel, direct message or invite link"), "warn");
    return;
  }
  await api.openUrl(url).catch(() => toast(t("Could not open Discord"), "warn"));
}

export async function finishDiscordSignIn(accounts: AccountsStatus) {
  const previous = useStore.getState().settings;
  const hiddenTabs = previous?.aster?.hiddenTabs;
  useStore.setState({ accounts });
  if (!accounts.discordLinked || !hiddenTabs?.includes("discord")) return;
  const request = patchAster({ hiddenTabs: hiddenTabs.filter((tab) => tab !== "discord") });
  const updated = useStore.getState().settings;
  try {
    await request;
  } catch (error) {
    if (useStore.getState().settings === updated) useStore.setState({ settings: previous });
    throw error;
  }
}

export type VoiceControl = "mic" | "sound" | "leave";
export type DiscordStatus = "online" | "idle" | "dnd" | "offline";
export type FriendsTab = "online" | "all" | "pending" | "blocked";
/** A channel's kind as Discord lists it; voice and stage channels are the ones to join. */
export type DiscordChannelKind = "text" | "voice" | "stage" | "forum" | "announcement" | "media";
export const isVoiceKind = (kind?: DiscordChannelKind) => kind === "voice" || kind === "stage";
/** What a friend plays now (with when the session began, the console it runs on and Discord's icon for it)
    and the last game Discord shows in their activity. Never invented: only what Discord's client holds. */
type DiscordGames = { gameName?: string; gameSince?: number; gamePlatform?: "xbox" | "playstation"; gameIcon?: string;
  recentGame?: { name: string; at: number; icon?: string } };
export type DiscordEntry = DiscordGames & { id:string; name:string; avatar?:string; detail?:string; dm?:string; messageable?:boolean; kind?:DiscordChannelKind; unread?:number;
  users?:string[]; userAvatars?:(string | null)[]; status?:DiscordStatus;
  /** Servers and channels: mentions (the red badge) and unread messages (bold, the white pill). */
  mentions?:number; hasUnread?:boolean;
  /** Channels: the category above them. Servers: the folder they are in. Members: the group they are listed under. */
  category?:string; folder?:string; group?:string;
  /** Friends page: a pending request, or a blocked user. */
  request?:"incoming"|"outgoing"; blocked?:boolean;
  /** A bot or an app, not a person. */
  bot?:boolean;
  /** Voice channels: who is in them, with microphone and headphones; whether the player may join, and how many fit. */
  voiceUsers?: { id: string; name: string; avatar?: string; muted?: boolean; deafened?: boolean; video?: boolean; streaming?: boolean; speaking?: boolean }[];
  locked?: boolean; limit?: number;
  /** Channels: the id of their category, and the topic under the name. */
  categoryId?: string; topic?: string };
let presenceReported = "";
export type DiscordFriend = DiscordLink & DiscordGames & { recipientId?: string; detail?: string; unread?: number; status?: DiscordStatus; bot?: boolean };
export type DiscordWidgetState = { requiresLogin?: boolean; inCall: boolean; controls: VoiceControl[]; participants: string[]; friends: DiscordFriend[]; currentId?: string; accountId?: string;
  /** Shared activity, keyed by user ID (never conversation ID). */
  friendActivity?: Record<string, DiscordGames & { status?: DiscordStatus }>;
  /** What the read of the friends' presence could see, in numbers only: for the log. */
  presenceReport?: string;
  /** One-to-one conversations the client has loaded, drawn or not: conversation ID → friend's user ID. */
  dmOwners?: Record<string, string>;
  accountName?: string; accountAvatar?: string; accountStatus?: DiscordStatus; accountNote?: string; accountNoteRead?: boolean; accountTag?: string; speaking?: string[];
  muted?: boolean; deafened?: boolean; voiceChannel?: string; settingsOpen?: boolean;
  guilds?:DiscordEntry[]; channels?:DiscordEntry[]; people?:DiscordEntry[]; events?:DiscordEntry[]; guildId?:string; home?:boolean;
  /** The friends page is open in Discord, on this tab. */
  friendsPage?: boolean; friendsTab?: FriendsTab;
  /** Microphone and headphones of Discord's own panel, there in a call and out of it. */
  panelControls?: VoiceControl[];
  /** The open server's scheduled events, when Discord lists any. */
  guildEvents?: { count?: number };
  /** Every friends tab as last read; `people` stays the online list. */
  friendLists?: Partial<Record<FriendsTab, DiscordEntry[]>>;
  /** The servers read in a whole pass, every folder included: the list can replace the one known so far. */
  guildsComplete?: boolean;
  /** Every friend, online or not, read from Discord's «All» tab a page at a time; complete after a whole pass. */
  friendsAll?: DiscordEntry[]; friendsAllComplete?: boolean;
  members?: DiscordEntry[]; membersShown?: boolean };
/** `key` is how Discord's API names the emoji: the character, or `name:id` for a server emoji. */
export type DiscordReaction = { emoji: string; key?: string; image?: string; count: number; me?: boolean };
export type DiscordEmbed = { title?: string; description?: string; provider?: string; url?: string; image?: string;
  author?: string; thumbnail?: string; color?: string; footer?: string; video?: boolean; fields?: { name: string; value: string; inline?: boolean }[] };
/** Names for the mentions in a message's text: <@user>, <@&role>, <#channel>. */
export type DiscordRefs = { users?: Record<string, string>; roles?: Record<string, { name: string; color?: string }>; channels?: Record<string, string> };
/** One message as discord_conversation.js reads it: `time` is ISO 8601, `avatar` and `images` are Discord CDN URLs. */
export type DiscordMessage = { id:string; author:string; text:string; mine?:boolean; avatar?:string; time?:string; images?:string[];
  /** A system message (someone joined…): `system` names what happened (true when only the text says it),
      `highlight` is the name to bold, `wave` whether it offers a wave. */
  system?: boolean | string; highlight?: string; wave?: boolean;
  reactions?: DiscordReaction[]; reply?: { author: string; text: string; id?: string; deleted?: boolean; attachment?: boolean }; embeds?: DiscordEmbed[];
  files?: { name: string; url: string; size?: number; video?: boolean }[];
  authorId?: string; bot?: boolean; edited?: string; forwarded?: boolean; pinned?: boolean;
  /** Link buttons under the message, and stickers. */
  links?: { label: string; url: string }[]; stickers?: { name: string; image?: string }[]; refs?: DiscordRefs };
export type DiscordConversation = { messages: DiscordMessage[]; canCall: boolean; canSend: boolean;
  /** «Someone is typing…» as Discord writes it, and the message being answered. */
  typing?: string; replying?: string };
export type DiscordPin = { id: string; author: string; text: string; time?: string; avatar?: string };
/** A user's profile as Discord's profile panel shows it. */
export type DiscordProfile = { name?: string; username?: string; pronouns?: string; about?: string; since?: string; activity?: string; color?: string;
  servers?: string[]; friends?: string[] };

// ---- Discord's user settings, as discord_settings.js reads them ----
export type DiscordSettingsSection = "account" | "profiles" | "privacy" | "voice" | "notifications" | "appearance" | "text" | "accessibility"
  | "language" | "activity" | "keybinds" | "advanced";
export type DiscordControl = { id: string; kind: "switch" | "slider" | "select" | "radio" | "text"; label: string; note?: string;
  value: boolean | number | string; text?: string; options?: string[]; disabled?: boolean };
export type DiscordSettingsPage = { section?: DiscordSettingsSection; title: string; controls: DiscordControl[] };

/** Runs an action that Discord answers in steps ("pending" until done), waiting between steps. */
export async function discordSteps<T>(command: string, args: Record<string, unknown>, tries = 7, pause = 320): Promise<T | false> {
  for (let attempt = 0; attempt < tries; attempt++) {
    const answer = await discordInvoke<T | "pending" | false | null>(command, args).catch(() => false as const);
    if (answer !== "pending") return answer ?? false;
    await new Promise((resolve) => window.setTimeout(resolve, pause));
  }
  return false;
}
const settingsQueue: { current: Promise<unknown> } = { current: Promise.resolve() };
/** One settings action at a time: Discord's page can only show one menu. */
export function discordSettings<T>(action: string, tries?: number) {
  const run = settingsQueue.current.then(() => discordSteps<T>("discord_widget", { action: "settings:" + action }, tries));
  settingsQueue.current = run.catch(() => undefined);
  return run;
}

/** The hidden Discord page has one account menu. Verify its value after the
 * click, without opening it again when the client takes time to acknowledge. */
export function changeDiscordStatus(kind: "presence" | "custom-status", value: string) {
  const generation = session;
  const account = lastState?.accountId || cache.accountId;
  const current = () => generation === session && !lastState?.requiresLogin
    && (!account || account === (lastState?.accountId || cache.accountId));
  const run = settingsQueue.current.then(async () => {
    const started = performance.now();
    const finish = (result: string) => {
      if (isTauri) void api.log("info", "discord profile " + kind + " result=" + result + " elapsed_ms=" + Math.round(performance.now() - started));
      if (current() && result !== "confirmed") toast(t("Discord did not answer"), "warn");
      return result === "confirmed";
    };
    const custom = kind === "custom-status";
    const target = custom ? Array.from(value.replace(/[\x00-\x1f\x7f-\x9f]/g, " ").trim()).slice(0, 128).join("") : value;
    const matches = (state: DiscordWidgetState) => custom ? state.accountNoteRead !== false && (state.accountNote || "") === target && (target !== "" || !!state.accountName)
      : state.accountStatus === (target === "invisible" ? "offline" : target);
    let clicked = false;
    for (let attempt = 0; attempt < 28 && current(); attempt++) {
      if (performance.now() - started > (clicked ? 7200 : 3600)) break;
      if (!attempt || clicked) {
        const sequence = ++issuedRead;
        const observed = await discordInvoke<DiscordWidgetState | null>("discord_widget", { action: "status" }).catch(() => null);
        if (!current() || observed?.requiresLogin || (account && observed?.accountId && observed.accountId !== account)) return false;
        if (!attempt && (!observed || (account && !observed.accountId))) return finish("unreadable");
        if (observed && (!account || observed.accountId === account) && matches(observed)) {
          if (sequence > appliedRead) { appliedRead = sequence; remember(observed); }
          return finish("confirmed");
        }
      }
      if (!clicked) {
        const reply = await discordInvoke<boolean | "pending">("discord_widget", { action: kind + ":" + target }).catch(() => false);
        if (!current()) return false;
        if (reply === true) clicked = true;
        else if (reply !== "pending" || attempt >= 11) return finish("menu");
      }
      await new Promise(resolve => window.setTimeout(resolve, 250));
    }
    return current() && finish("unconfirmed");
  });
  settingsQueue.current = run.catch(() => undefined);
  return run;
}

// ---- What the previous session saw ----
// Lists and the last conversations are kept in localStorage for the signed-in account, so the tab
// fills at once on the next start while the hidden page loads. Signing out of Discord clears them.
// Version 2: the lists of version 1 could hold a conversation read while Discord still showed the previous
// one (a direct message saved under a server channel), so they are dropped.
const CACHE_KEY = "aster.discordCache";
type Cache = { v: 2; accountId?: string; accountName?: string; accountAvatar?: string; friends: DiscordFriend[]; people: DiscordEntry[]; guilds: DiscordEntry[];
  channels: Record<string, DiscordEntry[]>; conversations: Record<string, DiscordConversation & { at: number }>;
  friendLists?: Partial<Record<FriendsTab, DiscordEntry[]>>; friendsAll?: DiscordEntry[]; dmOwners?: Record<string, string>; settings?: Partial<Record<DiscordSettingsSection, DiscordSettingsPage>> };
const emptyCache = (): Cache => ({ v: 2, friends: [], people: [], guilds: [], channels: {}, conversations: {} });
// A list survives a restart. Presence text and the game that was open do not.
function withoutActivity<T extends DiscordGames & { detail?: string }>(entry: T): T {
  return entry.gameName || entry.gameSince || entry.gameIcon || entry.gamePlatform || entry.recentGame || entry.detail
    ? { ...entry, gameName: undefined, gameSince: undefined, gamePlatform: undefined, gameIcon: undefined, recentGame: undefined, detail: undefined } : entry;
}
let cache: Cache = (() => {
  try {
    const saved = typeof localStorage !== "undefined" ? JSON.parse(localStorage.getItem(CACHE_KEY) ?? "null") : null;
    if (saved?.v !== 2) return emptyCache();
    const restored: Cache = { ...emptyCache(), ...saved };
    restored.friends = restored.friends.map(withoutActivity);
    restored.people = restored.people.map(withoutActivity);
    restored.friendsAll = restored.friendsAll?.map(withoutActivity);
    for (const list of Object.values(restored.friendLists ?? {})) list?.forEach((person, i) => { list[i] = withoutActivity(person); });
    return restored;
  } catch { return emptyCache(); }
})();
let saveTimer = 0;
function saveCache() {
  if (typeof window === "undefined" || saveTimer) return;
  saveTimer = window.setTimeout(() => {
    saveTimer = 0;
    try { localStorage.setItem(CACHE_KEY, JSON.stringify(cache)); } catch { /* full or unavailable: memory only */ }
  }, 800);
}
function clearCache() {
  dmPreviews.clear();
  cache = emptyCache();
  guildOrder = emptyGuildOrder();
  clientGuilds.clear();
  try { localStorage.removeItem(CACHE_KEY); localStorage.removeItem(ORDER_KEY); } catch { /* unavailable */ }
}

// ---- The order of the servers ----
// One remembered order for every list of servers Aster shows (discordGuildOrder.ts says how it is kept):
// the tab's server bar, the lists of the page's read behind the widgets, what the previous session saved.
const ORDER_KEY = "aster.discord.guildOrder";
let guildOrder: GuildOrder = (() => {
  try { return parseGuildOrder(typeof localStorage !== "undefined" ? JSON.parse(localStorage.getItem(ORDER_KEY) ?? "null") : null); }
  catch { return emptyGuildOrder(); }
})();
function learnGuilds(source: GuildSource) {
  const next = learnGuildOrder(guildOrder, { ...source, account: source.account ?? cache.accountId });
  if (next === guildOrder) return;
  guildOrder = next;
  try { localStorage.setItem(ORDER_KEY, JSON.stringify(next)); } catch { /* full or unavailable: memory only */ }
}
/** Any list of servers, in Discord's order as last known and with its folders. */
export function orderDiscordGuilds(guilds: readonly DiscordEntry[]): DiscordEntry[] { return orderGuilds(guilds, guildOrder); }
/** What discord_api.js answers for the servers: the list, every id in its order, whether that order is the
    player's own (`sorted`), whether it names its folders, whether servers are missing from the list (`partial`). */
export type DiscordGuildsAnswer = DiscordEntry[] | { guilds?: DiscordEntry[]; order?: string[]; sorted?: boolean; folders?: boolean; partial?: boolean };
export type DiscordGuildsRead = { guilds: DiscordEntry[]; order?: string[]; partial: boolean };
/** Takes a read of the servers from the client: its order is remembered when it is Discord's own. */
export function takeDiscordGuilds(answer: DiscordGuildsAnswer | null | undefined): DiscordGuildsRead {
  const read = Array.isArray(answer) ? { guilds: answer } : answer ?? {};
  const guilds = Array.isArray(read.guilds) ? read.guilds.filter((guild) => guild && typeof guild.id === "string" && guild.id) : [];
  const order = Array.isArray(read.order) && read.order.length ? read.order : undefined;
  if (guilds.length) learnGuilds({ entries: guilds, order, authority: read.sorted === true ? "client" : "none", folders: read.folders !== false });
  for (const guild of guilds) clientGuilds.set(guild.id, guild);
  return { guilds, order, partial: read.partial === true };
}
/** Every server the client listed in this session, as last read: stands in for one it has not loaded at the moment. */
const clientGuilds = new Map<string, DiscordEntry>();
/** The servers to show for a read of the client: in the remembered order; those the client has not loaded
    yet stay as they were last known (`known`), never dropped. Without a read, what is known. */
export function shownDiscordGuilds(read: DiscordGuildsRead | undefined, known: readonly DiscordEntry[] | undefined): DiscordEntry[] {
  if (!read?.guilds.length) return orderGuilds(known ?? [], guildOrder);
  return orderGuilds(read.partial ? fillGuilds(read.guilds, read.order, [...clientGuilds.values(), ...(known ?? [])]) : read.guilds, guildOrder);
}
function cacheState(next: DiscordWidgetState) {
  if (next.requiresLogin) return;
  if (next.accountId && cache.accountId && next.accountId !== cache.accountId) cache = emptyCache();
  if (next.accountId) cache.accountId = next.accountId;
  if (next.accountName) cache.accountName = next.accountName;
  if (next.accountAvatar) cache.accountAvatar = next.accountAvatar;
  if (next.friends.length) cache.friends = next.friends.slice(0, 60).map(withoutActivity);
  if (next.friendsAllComplete || next.people?.length) cache.people = (next.people ?? []).slice(0, 120).map(withoutActivity);
  if (next.friendsAll) cache.friendsAll = next.friendsAll.map(withoutActivity);
  if (next.dmOwners && Object.keys(next.dmOwners).length) cache.dmOwners = next.dmOwners;
  if (next.friendLists) cache.friendLists = Object.fromEntries(Object.entries(next.friendLists).map(([tab, list]) => [tab, list?.slice(0, 200).map(withoutActivity)]));
  if (next.guilds?.length) cache.guilds = next.guilds.slice(0, 100);
  // Channels are kept only from reads by server id (rememberDiscordChannels): the page's address can name
  // a server before its sidebar shows it, so a read of the page could file one server's list under another.
  saveCache();
}
/** The lists of the last session, as a state with nobody in a call. */
export function discordSnapshot(): DiscordWidgetState | null {
  if (lastState?.requiresLogin) return null;
  // The tab fades out while its live subscription is suspended. Keep the
  // current profile through that transition without writing it to disk.
  const profile = lastState?.accountId && lastState.accountId === cache.accountId ? lastState : undefined;
  if (!profile && !cache.friends.length && !cache.guilds.length && !cache.people.length && !cache.friendsAll?.length) return null;
  return { inCall: false, controls: [], participants: [], friends: cache.friends, people: cache.people, guilds: orderGuilds(cache.guilds, guildOrder),
    accountStatus: profile?.accountStatus, accountNote: profile?.accountNote,
    friendLists: cache.friendLists, friendsAll: cache.friendsAll, dmOwners: cache.dmOwners, accountId: cache.accountId, accountName: cache.accountName, accountAvatar: cache.accountAvatar };
}
/** The channels last seen for a server, in this session or the previous one. */
export function discordChannels(guild: string) { return cache.channels[guild]; }
/** Keeps a server's channels as read for that server id. The most recent servers stay; the oldest drops after twelve. */
export function rememberDiscordChannels(guild: string, channels: DiscordEntry[]) {
  const { [guild]: _, ...others } = cache.channels;
  cache.channels = Object.fromEntries([...Object.entries(others).slice(-11), [guild, channels.slice(0, 150)]]);
  saveCache();
}
/** A conversation as it was last read, so it opens on its messages while Discord answers. */
export function cachedDiscordConversation(key: string): DiscordConversation | undefined { return cache.conversations[key]; }
export function rememberDiscordConversation(key: string, conversation: DiscordConversation) {
  const kept = Object.entries(cache.conversations).filter(([id]) => id !== key).sort((a, b) => b[1].at - a[1].at).slice(0, 7);
  cache.conversations = Object.fromEntries([[key, { ...conversation, messages: conversation.messages.slice(-40), at: Date.now() }], ...kept]);
  saveCache();
}

// The last answer of the hidden Discord page, kept in memory only, so the tab and the widget open on
// what was known a moment ago instead of an empty loading screen. Friends and servers are only listed by
// Discord on some pages, so the last non-empty lists are kept while the hidden page shows another one.
let lastState: DiscordWidgetState | null = null;
let callSince: number | undefined;
/** When the current call started, if Aster saw it start. */
export function discordCallSince() { return callSince; }
const stateListeners = new Set<(state: DiscordWidgetState | null) => void>();

function watchSession(changed: () => void) {
  stateListeners.add(changed);
  return () => { stateListeners.delete(changed); };
}

// Follow session expiry without starting another Discord poll for every widget.
export function useDiscordSession() {
  const linked = useStore(state => state.accounts?.discordLinked === true);
  const expired = useSyncExternalStore(watchSession, () => lastState?.requiresLogin === true);
  return linked && !expired;
}

// Follow the existing Discord reads without opening a screen or starting a second poll.
// The banner can disappear just before the first voice-connected reply arrives.
export function useDiscordMusicHold(ringing: boolean) {
  const [voice, setVoice] = useState(() => !!lastState?.inCall);
  const [handoff, setHandoff] = useState(false);
  useEffect(() => {
    const changed = (state: DiscordWidgetState | null) => setVoice(!!state?.inCall && !state.requiresLogin);
    stateListeners.add(changed);
    changed(lastState);
    return () => { stateListeners.delete(changed); };
  }, []);
  useEffect(() => {
    if (ringing) { setHandoff(true); return; }
    if (!handoff) return;
    if (voice) { setHandoff(false); return; }
    const timer = window.setTimeout(() => setHandoff(false), 1200);
    return () => window.clearTimeout(timer);
  }, [ringing, handoff, voice]);
  return ringing || handoff || voice;
}

// ---- The hidden page's memory ----
// While no Discord screen is open and no call is on, the hidden page is asked to keep little memory
// (webview_memory.rs): it goes on running, so messages, notifications and presence keep arriving. It
// gets its memory back the moment a Discord screen opens or a call starts.
const DISCORD_LOW_AFTER = 45_000;
let discordScreens = 0;
let discordLowAsked = false;
let discordLowTimer = 0;
function discordMemory() {
  if (!isTauri) return;
  const needed = discordScreens > 0 || (!!lastState && !lastState.requiresLogin && lastState.inCall);
  if (needed) {
    window.clearTimeout(discordLowTimer);
    discordLowTimer = 0;
    if (discordLowAsked) { discordLowAsked = false; void invoke("discord_memory", { low: false }).catch(() => {}); }
  } else if (!discordLowAsked && !discordLowTimer) {
    discordLowTimer = window.setTimeout(() => {
      discordLowTimer = 0;
      discordLowAsked = true;
      // No hidden page yet: asked again after a later read.
      void invoke<boolean>("discord_memory", { low: true }).then((done) => { if (!done) discordLowAsked = false; }, () => { discordLowAsked = false; });
    }, DISCORD_LOW_AFTER);
  }
}

// ---- Keeping lists whole ----
// Discord draws only part of each list (the rows on screen, no servers inside a closed folder, no direct
// messages on a server page), and a reload of its page starts reading again from nothing. A list read in
// part never replaces a longer one: what is missing from it stays where it was, until a complete read.
/** `next` in its order, with what only `previous` has put back after the entry it followed there. */
export function mergeDiscordList<T extends { id: string }>(next: readonly T[], previous: readonly T[] | undefined, limit = 200): T[] {
  if (!previous?.length) return next.slice(0, limit);
  const out = [...next];
  const at = new Map(out.map((entry, index) => [entry.id, index]));
  previous.forEach((entry, index) => {
    if (at.has(entry.id)) return;
    let after = -1;
    for (let back = index - 1; back >= 0; back--) {
      const found = out.findIndex((item) => item.id === previous[back].id);
      if (found >= 0) { after = found; break; }
    }
    out.splice(after + 1, 0, entry);
    at.set(entry.id, after + 1);
  });
  return out.slice(0, limit);
}
const byName = (a: DiscordEntry, b: DiscordEntry) => a.name.localeCompare(b.name, undefined, { sensitivity: "base" });
/** Folds a fresh read into what was known: complete reads replace, partial ones only add and update. */
export function mergeDiscordState(next: DiscordWidgetState, previous: DiscordWidgetState | null): DiscordWidgetState {
  if (!previous || previous.requiresLogin || (next.accountId && previous.accountId && next.accountId !== previous.accountId)) return next;
  const guilds = next.guilds === undefined ? previous.guilds
    : next.guildsComplete && next.guilds.length ? next.guilds : mergeDiscordList(next.guilds, previous.guilds);
  // The cheap status read refreshes activity, but only a directory read
  // can positively clear the unread badge and update the conversation avatar.
  const lightweight = next.guilds === undefined && !next.friendsPage && next.people === undefined;
  const known = lightweight ? new Map(previous.friends.map(dm => [dm.id, dm])) : null;
  const read = known ? next.friends.map(dm => {
    const prior = known.get(dm.id);
    return { ...(prior && next.friendActivity ? withoutActivity(prior) : prior), ...dm };
  }) : next.friends;
  const retained = next.friendActivity ? previous.friends.map(withoutActivity) : previous.friends;
  const friends = read.length ? mergeDiscordList(read, retained, 60) : retained;
  let friendsAll = previous.friendsAll;
  if (next.friendsAll) {
    friendsAll = next.friendsAllComplete ? next.friendsAll
      : [...new Map([...(previous.friendsAll ?? []), ...next.friendsAll].map(person => [person.id, person])).values()].sort(byName);
  }
  if (friendsAll?.length && next.people?.length && next.friendsPage && (next.friendsTab ?? "online") === "online") {
    const visible = new Map(next.people.map(p => [p.id, p.name]));
    friendsAll = friendsAll.map(p => {
      const name = visible.get(p.id);
      return name && name !== p.name ? { ...p, name } : p;
    });
  }
  return { ...next, guilds, friends, friendsAll };
}

const gameOf = (current?: DiscordGames): DiscordGames => ({ gameName: current?.gameName, gameSince: current?.gameSince,
  gamePlatform: current?.gamePlatform, gameIcon: current?.gameIcon, recentGame: current?.recentGame });
function refreshDiscordActivity(next: DiscordWidgetState): DiscordWidgetState {
  const games = next.friendActivity;
  if (!games || next.requiresLogin) return next;
  const account = next.accountId;
  const excluded = new Set([...(next.friendLists?.blocked ?? []), ...(next.friendLists?.pending ?? [])].map(p => p.id));
  for (const list of [next.people, next.friendsAll]) {
    for (const person of list ?? []) if (person.blocked || person.bot || person.request) excluded.add(person.id);
  }
  const activity = (id?: string) => account && snowflake.test(account) && id && id !== account && snowflake.test(id)
    && !excluded.has(id) ? games[id] : undefined;
  const refresh = (person: DiscordEntry) => {
    const current = !person.blocked && !person.bot && !person.request ? activity(person.id) : undefined;
    if (!current && !person.gameName && !person.recentGame) return person;
    return { ...person, status: current?.status ?? person.status, ...gameOf(current),
      detail: current?.gameName || person.gameName ? undefined : person.detail };
  };
  // Lightweight reads can omit a pinned DM entirely. Restore its activity by
  // recipient, never by the channel ID, display name or list position.
  const friends = next.friends.map(dm => {
    if (dm.bot || !account || !snowflake.test(account) || dm.recipientId === account ||
        (dm.recipientId && excluded.has(dm.recipientId))) return withoutActivity(dm);
    const current = activity(dm.recipientId);
    if (!current) return dm;
    return { ...dm, status: current.status ?? dm.status, ...gameOf(current),
      detail: current.gameName || dm.gameName ? undefined : dm.detail };
  });
  return { ...next, friends, people: next.people?.map(refresh), friendsAll: next.friendsAll?.map(refresh),
    friendLists: next.friendLists && Object.fromEntries(Object.entries(next.friendLists).map(([tab, list]) => [tab, list?.map(refresh)])) };
}

function remember(next: DiscordWidgetState | null) {
  const previousAccount = lastState?.accountId || cache.accountId;
  const noticeAccount = next && !next.requiresLogin ? next.accountId : undefined;
  if (!noticeAccount || noticeAccount !== lastState?.accountId) {
    recentDiscordNotices.length = 0;
    dmPreviews.clear();
  }
  setDiscordNoticeAccount(noticeAccount);
  if (next?.accountId && previousAccount && next.accountId !== previousAccount) {
    lastState = null;
    callSince = undefined;
    pendingConversation = undefined;
    pendingPerson = undefined;
    clearCache();
  }
  // The page's server bar gives the order only after a whole pass, and only until the client gives its own.
  if (next && !next.requiresLogin && next.guilds?.length) learnGuilds({ entries: next.guilds, authority: next.guildsComplete ? "page" : "none", account: next.accountId });
  if (next && !next.requiresLogin) next = mergeDiscordState(next, lastState && !lastState.requiresLogin ? lastState : discordSnapshot());
  if (next && !next.requiresLogin) {
    // The friends page shows one tab at a time; every tab read is kept. A page read with no tab is "online".
    const lists = { ...(lastState?.requiresLogin ? undefined : lastState?.friendLists) };
    // An empty read is a page still drawing, not an empty list.
    if (next.friendsPage && next.people?.length) lists[next.friendsTab ?? "online"] = next.people;
    const tab = next.friendsTab ?? "online";
    // On the «All» tab the friends online are those of the whole list that are not offline.
    const online = tab === "all" && next.friendsAll?.length ? next.friendsAll.filter((person) => person.status && person.status !== "offline") : undefined;
    next = { ...next, friendLists: Object.keys(lists).length ? lists : cache.friendLists,
      people: next.friendsPage && tab !== "online" ? online : next.people };
  }
  if (next && !next.requiresLogin && lastState && !lastState.requiresLogin) {
    // While Discord's settings are open over its window, keep the call as it was last read.
    if (next.settingsOpen && lastState.inCall && !next.inCall) next = { ...next, inCall: true, controls: lastState.controls, participants: lastState.participants,
      voiceChannel: lastState.voiceChannel, muted: next.muted ?? lastState.muted, deafened: next.deafened ?? lastState.deafened };
    next = { ...next,
      people: next.friendsAllComplete || next.people?.length ? next.people : lastState.people,
      accountStatus: next.accountStatus ?? lastState.accountStatus, accountNote: next.accountNote ?? (next.accountName && next.accountNoteRead !== false ? undefined : lastState.accountNote),
      members: next.guildId ? next.members : lastState.members, membersShown: next.guildId ? next.membersShown : lastState.membersShown,
      guilds: next.guilds?.length ? next.guilds : lastState.guilds,
      friends: next.friends.length ? next.friends : lastState.friends,
      friendsAll: next.friendsAll ?? lastState.friendsAll,
      dmOwners: next.dmOwners ?? lastState.dmOwners,
      accountName: next.accountName ?? lastState.accountName, accountAvatar: next.accountAvatar ?? lastState.accountAvatar,
      // Directory fields stay when a lighter status poll answers in between.
      channels: next.channels ?? lastState.channels, guildId: next.guilds ? next.guildId : lastState.guildId };
  }
  if (next?.presenceReport && next.presenceReport !== presenceReported && /^[\w ,:/]{1,300}$/.test(next.presenceReport)) {
    presenceReported = next.presenceReport;
    api.log("info", "discord friends presence: " + presenceReported);
  }
  if (next?.friendActivity) next = refreshDiscordActivity(next);
  if (next && !next.requiresLogin && next.guilds) next = { ...next, guilds: orderGuilds(next.guilds, guildOrder) };
  if (next) cacheState(next);
  // A call's length is known only when Aster saw it begin; one already running has no timer.
  if (next && !next.requiresLogin) {
    if (!next.inCall) callSince = undefined;
    else if (!callSince && lastState && !lastState.requiresLogin && !lastState.inCall) callSince = Date.now();
  }
  lastState = next;
  discordMemory();
  for (const listener of stateListeners) listener(next);
  return next;
}
let issuedRead = 0, appliedRead = 0, session = 0;
export function forgetDiscordState() {
  session += 1;
  appliedRead = ++issuedRead;
  polling = null;
  prewarmed = false;
  callSince = undefined;
  pendingPerson = undefined;
  pendingConversation = undefined;
  remember(null);
  clearCache();
}
let polling: Promise<unknown> | null = null;
async function poll(directory: boolean) {
  const sequence = ++issuedRead;
  const request = discordInvoke<DiscordWidgetState | null>("discord_widget", {action: directory ? "directory" : "status"}).catch(() => undefined);
  polling = request;
  const next = await request;
  if (polling === request) polling = null;
  if (next !== undefined && sequence > appliedRead) {
    appliedRead = sequence;
    remember(next);
  }
}
export function refreshDiscordState(directory = true) { return poll(directory); }
// Observe existing reads without keeping a second polling loop alive.
export function observeDiscordState(listener: (state: DiscordWidgetState | null) => void) {
  stateListeners.add(listener);
  listener(lastState);
  return () => { stateListeners.delete(listener); };
}
export function useDiscordWidget(active: boolean, directory = false) {
  const [state, setState] = useState<DiscordWidgetState | null>(() => active ? lastState : null);
  useEffect(() => {
    if (!discordBridged || !active) { setState(null); return; }
    setState(lastState);
    let live = true;
    let timer = 0;
    stateListeners.add(setState);
    discordScreens += 1;
    discordMemory();
    async function refresh() {
      await poll(directory);
      if (!live) return;
      timer = window.setTimeout(refresh, 1700);
    }
    void refresh();
    return () => { live = false; stateListeners.delete(setState); window.clearTimeout(timer); discordScreens -= 1; discordMemory(); };
  }, [active,directory]);
  return state;
}
// Voice goes through the client's own voice actions (discord_api.js); Discord's buttons in the hidden page
// are the fallback for a client where those are not found.
const VOICE_OPS = { mic: "voice-mute", sound: "voice-deaf", leave: "voice-leave" } as const;
function voiceRequest(op: string, args: Record<string, unknown> = {}) {
  return discordInvoke<{ ok: boolean; error?: string; data?: { channelId: string | null; connecting?: boolean } } | null>("discord_api", { op, guild: null, channel: null, message: null, text: null, value: null, ...args })
    .catch(() => null);
}
async function voiceApi(op: string) {
  const answer = await voiceRequest(op);
  if (!answer) return false; // A lost reply is not permission to toggle twice.
  if (answer.error === "unavailable") return undefined;
  if (!answer.ok) return false;
  if (op === "voice-leave") return answer.data?.channelId === null;
  return true;
}
let voicePending = false;
export async function discordVoice(action: VoiceControl) {
  if (voicePending) return false;
  if (action === "leave") voiceJoin = undefined;
  voicePending = true;
  try {
    const applied = await voiceApi(VOICE_OPS[action]) ?? await discordInvoke<boolean>("discord_widget", {action}).catch(() => false);
    if (!applied) toast(t(action === "leave" ? "Could not leave the voice channel" : "Discord did not answer"), "warn");
    else void poll(false);
    if (applied) voiceListeners.forEach((listener) => listener());
    return applied;
  } finally { voicePending = false; }
}
let voiceJoin: { target: string; current: () => boolean; result: Promise<boolean> } | undefined;

async function requestVoiceJoin(guild: string, channel: string, current: () => boolean) {
  const answer = await voiceRequest("voice-join", { guild, channel });
  if (!current()) return false;
  const target = guild + "/" + channel;
  if (answer?.error === "unavailable") {
    // Only an explicit pre-action failure allows a click. Never retry a lost reply.
    const requested = await discordInvoke<boolean>("discord_widget", { action: "voice:" + target }).catch(() => false);
    if (!requested) return false;
  } else {
    if (!answer?.ok || answer.data?.channelId !== channel) return false;
    if (answer.data.connecting === false) return true;
    if (answer.data.connecting !== true) return false;
  }
  // Wait for the connection with read-only checks, even on a slow client.
  const deadline = performance.now() + 9000;
  for (let delay = 300; current() && performance.now() + delay <= deadline; delay = Math.min(750, delay + 75)) {
    await new Promise(resolve => window.setTimeout(resolve, delay));
    if (!current()) return false;
    if (await discordInvoke<boolean>("discord_widget", { action: "voice-confirm:" + target }).catch(() => false)) return true;
  }
  return false;
}

export async function joinDiscordVoice(guild: string, channel: string) {
  if (!snowflake.test(guild) || !snowflake.test(channel) || lastState?.requiresLogin) return false;
  const target = guild + "/" + channel;
  // The Servers tab and Control Center share one connection attempt.
  if (voiceJoin?.current()) return voiceJoin.target === target ? voiceJoin.result : false;
  const generation = session;
  const account = lastState?.accountId || cache.accountId;
  const current = (): boolean => voiceJoin?.result === result && generation === session && !lastState?.requiresLogin
    && (!account || account === (lastState?.accountId || cache.accountId));
  const result = requestVoiceJoin(guild, channel, current);
  voiceJoin = { target, result, current };
  try {
    const joined = await result;
    if (!current()) return false;
    if (!joined) toast(t("Could not join the voice channel"), "warn");
    else {
      void poll(true);
      voiceListeners.forEach((listener) => listener());
    }
    return joined;
  } finally { if (voiceJoin?.result === result) voiceJoin = undefined; }
}
/** Told when Aster changed the call (joined, left, muted), so the voice reads run again at once. */
export const voiceListeners = new Set<() => void>();

// Discord starts in its hidden WebView a few seconds after Aster when the account is linked, so the
// first visit to the tab or the Control Center finds the page already signed in and loaded.
const PREWARM_DELAY = 2500;
let prewarmed = false;
function prewarm(linked: boolean) {
  if (!discordBridged || !linked || prewarmed) return;
  prewarmed = true;
  if (isTauri) void discordInvoke("discord_widget", { action: "keep-alive" }).catch(() => undefined);
  const generation = session;
  const start = () => { if (prewarmed && generation === session) void poll(true); };
  window.setTimeout(() => "requestIdleCallback" in window ? window.requestIdleCallback(start, {timeout: 4000}) : start(), PREWARM_DELAY);
}
if (typeof window !== "undefined") {
  prewarm(useStore.getState().accounts?.discordLinked === true);
  // The sample data links Discord a moment after the store's own accounts arrive.
  const mockLinked = !!mockDiscord && localStorage.getItem("aster.mockDiscord") !== "signedout";
  useStore.subscribe((state) => {
    if (state.accounts?.discordLinked === true || (mockLinked && state.accounts)) prewarm(true);
    else if (state.accounts) {
      if (prewarmed || polling || lastState || cache.accountId || cache.friends.length || cache.guilds.length) forgetDiscordState();
    }
  });
}
export function visibleDiscordPins(pins: DiscordLink[] | undefined, state: DiscordWidgetState | null, connected: boolean) {
  if (!connected) return [];
  return (pins ?? []).filter(link => {
    if (!discordLink(link.url)) return false;
    if (link.discordAccount && link.discordAccount !== "visible" && state?.accountId) return link.discordAccount === state.accountId;
    return !!state?.friends.some(friend => friend.id === link.id);
  });
}
export async function pinDiscordFriend(friend: DiscordLink, accountId?: string) {
  if (!snowflake.test(friend.id) || friend.url !== DISCORD_HOME + "/" + friend.id) return;
  const pins = useStore.getState().settings?.aster?.discordLinks ?? [];
  const next = pins.some(p => p.id === friend.id) ? pins.filter(p => p.id !== friend.id) : [...pins, {id: friend.id, name: friend.name, url: friend.url, avatar: friend.avatar, discordAccount: accountId || "visible"}];
  await patchAster({discordLinks:next}).catch(() => toast(t("Could not save changes"), "warn"));
}
let pendingConversation: string | undefined;
/** Asks the next Discord screen that opens to show this conversation (the widget's expanded view does). */
export function queueDiscordConversation(id: string) { pendingConversation = id; pendingPerson = undefined; }
/** A friend without a known conversation: the tab asks Discord to open one with them. */
let pendingPerson: string | undefined;
export function queueDiscordPerson(id: string) { pendingPerson = id; pendingConversation = undefined; }
export function takeDiscordPerson() { const id = pendingPerson; pendingPerson = undefined; return id; }
export function takeDiscordConversation() {
  const id = pendingConversation;
  pendingConversation = undefined;
  return id;
}
export function openDiscordFriend(friend: DiscordLink) {
  if (snowflake.test(friend.id) && friend.url === DISCORD_HOME + "/" + friend.id) {
    pendingConversation = friend.id;
    openDiscordTab();
  } else void openDiscordLink(friend.url);
}
export const discordTabOpenListeners = new Set<() => void>();
export function openDiscordTab() {
  const { settings } = useStore.getState();
  const hidden = settings?.aster?.hiddenTabs?.includes("discord") ?? false;
  useStore.setState({ view: "discord", overlay: null, detailsId: null, detailsBackToSearch: false, resumeSearch: false, mediaFromHome: hidden, mediaFolderId: null });
  discordTabOpenListeners.forEach(listener => listener());
}


// ---- Opening the tab on a section ----
let pendingSection: "servers" | "dms" | "friends" | "settings" | undefined;
export function takeDiscordSection() { const section = pendingSection; pendingSection = undefined; return section; }
/** Opens the Discord tab on one of its sections, e.g. its user settings from Aster's own. */
export function openDiscordSection(section: "servers" | "dms" | "friends" | "settings") {
  pendingSection = section;
  openDiscordTab();
}

// ---- Aster's own notifications for Discord ----
// The hidden Discord page is read now and then even when no Discord screen is open; what changed since
// the last read becomes an Aster notification: new direct messages, server messages or mentions, friends
// coming online. Pinned conversations are the favourites.
export type DiscordNotifySettings = { dms: boolean; servers: "all" | "mentions" | "none"; online: "all" | "favorites" | "none"; sound: boolean; gameQuiet: boolean };
export const DISCORD_NOTIFY_DEFAULTS: DiscordNotifySettings = { dms: true, servers: "mentions", online: "favorites", sound: true, gameQuiet: true };
declare module "./types" {
  interface AsterSettings { discordNotify?: Partial<DiscordNotifySettings> }
}
export function discordNotifySettings(): DiscordNotifySettings {
  return { ...DISCORD_NOTIFY_DEFAULTS, ...useStore.getState().settings?.aster?.discordNotify };
}
const DISCORD_SOUND_LEVEL = "aster.discordSoundLevel";
export async function setDiscordNotify(patch: Partial<DiscordNotifySettings>) {
  const next = { ...discordNotifySettings(), ...patch };
  if (patch.sound !== undefined) {
    // The sound is the volume of Aster's Discord notifications.
    const volume = useNotifications.getState().preferences.discord.volume;
    // Turning the sound back on returns to the level it had, not to a fixed one.
    const remembered = Number(localStorage.getItem(DISCORD_SOUND_LEVEL));
    if (!patch.sound && volume) localStorage.setItem(DISCORD_SOUND_LEVEL, String(volume));
    setNotificationPreference("discord", { volume: patch.sound ? (volume || (remembered > 0 && remembered <= 100 ? remembered : 65)) : 0 });
  }
  await patchAster({ discordNotify: next }).catch(() => toast(t("Could not save changes"), "warn"));
}
let watched: DiscordWidgetState | null = null;
/** Compares two reads of the page and tells the player what is new. */
export function discordChanges(before: DiscordWidgetState | null, after: DiscordWidgetState, settings = discordNotifySettings()) {
  if (!before || before.requiresLogin || after.requiresLogin) return;
  if (!after.accountId || before.accountId !== after.accountId) return;
  const state = useStore.getState();
  if (settings.gameQuiet && gamesRunning(state).length) return;
  const favourites = new Set((state.settings?.aster?.discordLinks ?? []).map((link) => link.id));
  // Native notices carry message text from the live Discord client. The mock still exercises badges.
  if (!isTauri && settings.dms) for (const friend of after.friends) {
    const old = before.friends.find((entry) => entry.id === friend.id);
    if ((friend.unread ?? 0) > (old?.unread ?? 0)) notify({ key: "New message from {name}", vars: { name: friend.name } }, "info", "discord", false,
      { icon: friend.avatar ?? null, detail: friend.name, kind: "message" });
  }
  if (!isTauri && settings.servers !== "none" && before.guilds && after.guilds) for (const guild of after.guilds) {
    const old = before.guilds.find((entry) => entry.id === guild.id);
    if (!old) continue;
    if ((guild.mentions ?? 0) > (old.mentions ?? 0)) notify({ key: "You were mentioned in {name}", vars: { name: guild.name } }, "info", "discord", false,
      { icon: guild.avatar ?? null, detail: guild.name, kind: "message" });
    else if (settings.servers === "all" && guild.hasUnread && !old.hasUnread) notify({ key: "New messages in {name}", vars: { name: guild.name } }, "info", "discord", false,
      { icon: guild.avatar ?? null, detail: guild.name, kind: "message" });
  }
  if (settings.online !== "none") for (const friend of after.friends) {
    const old = before.friends.find((entry) => entry.id === friend.id);
    if (!old || !old.status || old.status !== "offline" || !friend.status || friend.status === "offline") continue;
    if (settings.online === "favorites" && !favourites.has(friend.id)) continue;
    notify({ key: "{name} is online", vars: { name: friend.name } }, "good", "discord", false, { icon: friend.avatar ?? null, detail: friend.name, kind: "friend" });
  }
}
stateListeners.add((next) => {
  if (!next || next.requiresLogin) { watched = next; return; }
  discordChanges(watched, next);
  watched = next;
});
// When no Discord screen asks, a slow read keeps the notifications coming.
const BACKGROUND_POLL = 15_000;
function pollForNotifications() {
  const state = useStore.getState();
  if (!discordBridged || state.accounts?.discordLinked !== true || polling) return;
  const settings = discordNotifySettings();
  // While a game is played with «quiet while playing» on, every notice of this read would be
  // dropped anyway: the hidden client is only kept alive, without scrolling through it.
  const quietGame = settings.gameQuiet && gamesRunning(state).length > 0;
  if (quietGame || (!settings.dms && settings.servers === "none" && settings.online === "none")) {
    // Voice is independent of notification settings. Recreate a lost workspace without reading any messages.
    // A remote hangup still has to release the music when notices and panels are off.
    if (lastState?.inCall && !discordScreens) void poll(false);
    else if (isTauri) void discordInvoke("discord_widget", { action: "keep-alive" }).catch(() => undefined);
    return;
  }
  void poll(true);
}
type DiscordNoticeSource = "client" | "webview";
type DiscordNoticeEvent = {
  id?: unknown; channel?: unknown; dm?: unknown; mentioned?: unknown;
  title?: unknown; body?: unknown; avatar?: unknown;
};
const recentDiscordNotices: Array<{ source: DiscordNoticeSource; body: string; title: string; at: number }> = [];

// Incoming excerpts are transient and scoped to the currently confirmed account.
const dmPreviews = new Map<string, DiscordMessage>();
export async function readDiscordExcerpts(account: string, channels: string) {
  if (!snowflake.test(account) || !channels || lastState?.accountId !== account || lastState.requiresLogin) return;
  const lines = await discordInvoke<Record<string, DiscordMessage & { deleted?: boolean }>>("discord_widget", { action: "inbox:" + account + "," + channels }).catch(() => null);
  if (!lines || lastState?.accountId !== account || lastState.requiresLogin || cache.accountId !== account) return;
  for (const id of channels.split(",")) {
    const line = lines[id];
    if (!line || !snowflake.test(line.id)) continue;
    if (line.deleted) {
      if (dmPreviews.get(id)?.id === line.id) dmPreviews.delete(id);
      const old = cachedDiscordConversation("@me/" + id);
      if (old?.messages.some(m => m.id === line.id)) {
        old.messages = old.messages.filter(m => m.id !== line.id);
        saveCache();
      }
      continue;
    }
    if (typeof line.text !== "string") continue;
    const before = dmPreviews.get(id);
    if (before && BigInt(before.id) > BigInt(line.id)) continue;
    dmPreviews.delete(id);
    const time = new Date(Number(BigInt(line.id) >> 22n) + 1420070400000).toISOString();
    dmPreviews.set(id, { ...line, time, text: Object.hasOwn(DISCORD_EMPTY_MESSAGE, line.text) ? t(DISCORD_EMPTY_MESSAGE[line.text]) : line.text });
    if (dmPreviews.size > 64) dmPreviews.delete(dmPreviews.keys().next().value!);
  }
}
export function discordMessagePreview(account: string | undefined, id: string) {
  if (!account || lastState?.accountId !== account || lastState.requiresLogin || account !== cache.accountId) return;
  const cached = cachedDiscordConversation("@me/" + id)?.messages.at(-1);
  const recent = dmPreviews.get(id);
  if (recent && (!cached || recent.id.length > cached.id.length || (recent.id.length === cached.id.length && recent.id > cached.id))) return recent;
  return cached;
}

function showDiscordMessage(payload: DiscordNoticeEvent | null, source: DiscordNoticeSource) {
  if (typeof payload?.title !== "string" || typeof payload.body !== "string") return;
  if (!lastState?.accountId || lastState.requiresLogin || !snowflake.test(lastState.accountId) || cache.accountId !== lastState.accountId) return;
  const title = payload.title.trim().slice(0, 180);
  const body = payload.body.trim().slice(0, 300);
  if (!title || !body) return;
  const settings = discordNotifySettings();
  const state = useStore.getState();
  if (settings.gameQuiet && gamesRunning(state).length) return;
  if (source === "client") {
    if (typeof payload.id !== "string" || !snowflake.test(payload.id)
      || typeof payload.channel !== "string" || !snowflake.test(payload.channel)
      || typeof payload.dm !== "boolean" || typeof payload.mentioned !== "boolean") return;
    if (payload.dm ? !settings.dms : settings.servers === "none"
      || settings.servers === "mentions" && !payload.mentioned) return;
  } else if (!settings.dms || settings.servers === "none") {
    // WebView2's platform fallback supplies no conversation type.
    return;
  }
  if (source === "client" && payload.dm === true && typeof payload.channel === "string" && typeof payload.id === "string"
    && lastState?.accountId && !lastState.requiresLogin && cache.accountId === lastState.accountId) {
    const channel = payload.channel;
    dmPreviews.delete(channel);
    dmPreviews.set(channel, { id: payload.id, author: title, text: Object.hasOwn(DISCORD_EMPTY_MESSAGE, body) ? t(DISCORD_EMPTY_MESSAGE[body]) : body, time: new Date().toISOString() });
    if (dmPreviews.size > 64) dmPreviews.delete(dmPreviews.keys().next().value!);
  }
  const normalized = body.replace(/\s+/g, " ");
  const now = Date.now();
  // WebView notifications have no message ID. Neither a shared display
  // name nor a short reply ("OK") alone identifies the same message.
  const otherSourceIndex = recentDiscordNotices.findIndex(item =>
    item.source !== source && now - item.at < 3000 && item.body === normalized && item.title === title);
  if (otherSourceIndex >= 0) {
    recentDiscordNotices.splice(otherSourceIndex, 1);
    return;
  }
  // A lively chat must not bury the screen or the history: at most three banners from one
  // conversation and six in all within eight seconds.
  const burst = recentDiscordNotices.filter(item => now - item.at < 8000);
  if (burst.length >= 6 || burst.filter(item => item.title === title).length >= 3) return;
  recentDiscordNotices.push({ source, body: normalized, title, at: now });
  if (recentDiscordNotices.length > 12) recentDiscordNotices.shift();
  const icon = typeof payload.avatar === "string" &&
    /^https:\/\/(?:cdn\.discordapp\.com|media\.discordapp\.net)\/avatars\/\d{16,20}\/[a-zA-Z0-9_]+\.png\?size=64$/.test(payload.avatar)
    ? payload.avatar : null;
  const marker = Object.hasOwn(DISCORD_EMPTY_MESSAGE, normalized) && DISCORD_EMPTY_MESSAGE[normalized];
  const detail = marker ? t(marker) : payload.body.trim().length > 300 ? `${Array.from(body).slice(0, 299).join("").trimEnd()}…` : body;
  // A name is never translated: as plain text «Online» or «Xbox» would be rewritten.
  notify({ key: "{name}", vars: { name: title } }, "info", "discord", false, {
    kind: "message", detail, icon, eventId: source === "client" ? payload.id as string : undefined,
  });
}
const DISCORD_EMPTY_MESSAGE: Record<string, string> = {
  "[[aster:attachment]]": "Sent an attachment",
  "[[aster:sticker]]": "Sent a sticker",
  "[[aster:poll]]": "Sent a poll",
};

if (typeof window !== "undefined") {
  window.setInterval(pollForNotifications, BACKGROUND_POLL);
  if (isTauri) {
    void listen<DiscordNoticeEvent>("aster-discord-message", ({ payload }) => {
      showDiscordMessage(payload, "client");
    }).catch(() => {});
    void listen<DiscordNoticeEvent>("discord-notification", ({ payload }) => {
      showDiscordMessage(payload, "webview");
    }).catch(() => {});
    let delivery = 0;
    void listen("aster-discord-activity", () => {
      if (delivery) return;
      delivery = window.setTimeout(async () => {
        await polling;
        delivery = 0;
        pollForNotifications();
      }, 240);
    }).catch(() => {});
  }
}
