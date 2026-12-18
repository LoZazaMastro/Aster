import { useEffect, useReducer, useRef } from "react";
import { discordInvoke, voiceListeners } from "./discord";
import type { DiscordEntry, DiscordMessage, DiscordProfile } from "./discord";

/* Discord's data for the tab, read by id through discord_api (discord_api.js inside the hidden page:
   the client's own stores and REST API). Every read is keyed by what it is for, e.g.
   "messages|<guild>/<channel>": a screen only ever shows the entry of its own key, so a slow answer for
   the previous server or conversation can never appear in the next one, and each key keeps its last
   answer, so coming back to a place shows it at once while it is read again. Every read ends: with data,
   or with an error the screen shows with «Try again», never with an endless skeleton. */

export type DiscordApiOp = "guilds" | "channels" | "events" | "messages" | "send" | "edit" | "delete" | "react" | "unreact" | "pin" | "unpin" | "unread"
  | "pins" | "threads" | "notify" | "notify-set" | "search" | "members" | "profile" | "author-profile" | "author-friend" | "author-dm" | "friend-activity" | "voice" | "voice-join" | "voice-leave" | "voice-mute" | "voice-deaf"
  | "voice-input-volume" | "voice-output-volume"
  | "call-start" | "call-accept" | "call-decline";
export type DiscordApiArgs = { guild?: string | null; channel?: string | null; message?: string | null; text?: string | null; value?: string | null };
/** Why a read failed: shown to the player as a sentence, see discordErrorText. */
export type DiscordApiError = "timeout" | "forbidden" | "notfound" | "unavailable" | "login" | "lost" | "ratelimited" | "indexing" | "failed" | "invalid"
  | "mic-denied" | "mic-missing" | "mic-busy" | "mic-error" | "rtc-failed" | "busy";
export class DiscordApiFailure extends Error {
  constructor(readonly code: DiscordApiError) { super(code); }
}

/** How long Aster waits for an answer before it shows an error; the native side gives up a moment earlier. */
const LIMITS: Partial<Record<DiscordApiOp, number>> = { search: 19_000, members: 13_000, "voice-join": 13_000 };
const DEFAULT_LIMIT = 12_000;

export async function discordApi<T>(op: DiscordApiOp, args: DiscordApiArgs = {}): Promise<T> {
  let timer = 0;
  const limit = new Promise<never>((_, reject) => { timer = window.setTimeout(() => reject(new DiscordApiFailure("timeout")), LIMITS[op] ?? DEFAULT_LIMIT); });
  try {
    const answer = await Promise.race([discordInvoke<{ ok: boolean; data?: T; error?: DiscordApiError } | null>("discord_api", {
      op, guild: args.guild ?? null, channel: args.channel ?? null, message: args.message ?? null, text: args.text ?? null, value: args.value ?? null,
    }), limit]);
    if (!answer || typeof answer !== "object") throw new DiscordApiFailure("unavailable");
    if (!answer.ok) throw new DiscordApiFailure(answer.error ?? "failed");
    return answer.data as T;
  } catch (error) {
    if (error instanceof DiscordApiFailure) throw error;
    throw new DiscordApiFailure("failed");
  } finally { window.clearTimeout(timer); }
}

export function discordErrorCode(error: unknown): DiscordApiError {
  const code = error instanceof DiscordApiFailure ? error.code : "failed";
  switch (code) {
    case "timeout": case "forbidden": case "notfound": case "unavailable": case "login":
    case "lost": case "ratelimited": case "indexing": case "invalid": case "mic-denied":
    case "mic-missing": case "mic-busy": case "mic-error": case "rtc-failed": case "busy": return code;
    default: return "failed";
  }
}
/** The sentence for an error, as an English key of the Discord catalogue. */
export function discordErrorText(code: DiscordApiError | undefined) {
  switch (code) {
    case "timeout": return "Discord took too long to answer";
    case "forbidden": return "You can’t see this in Discord";
    case "notfound": return "Discord can’t find this anymore";
    case "unavailable": case "lost": return "Discord is still loading";
    case "login": return "Discord session expired";
    case "ratelimited": return "Discord asked to slow down. Try again in a moment.";
    case "indexing": return "Discord is still preparing search here. Try again in a moment.";
    case "mic-denied": return "Allow microphone access in Windows settings, then try again.";
    case "mic-missing": return "Connect a microphone, then try again.";
    case "mic-busy": return "Check that another app isn’t using the microphone, then try again.";
    case "mic-error": return "Check your microphone in Windows sound settings, then try again.";
    case "rtc-failed": return "Discord couldn’t connect the call. Check your connection and try again.";
    case "busy": return "End the current Discord call or dismiss the other incoming call first.";
    default: return "Discord did not answer";
  }
}

// ---- What the reads return ----
export type DiscordVoiceUser = { id: string; name: string; avatar?: string; muted?: boolean; deafened?: boolean; video?: boolean; streaming?: boolean; speaking?: boolean };
export type DiscordChannels = { guild: string; channels: DiscordEntry[] };
export type DiscordMessages = { guild: string | null; channel: string; messages: DiscordMessage[]; canSend: boolean; canCall: boolean; typingUsers?: string[]; more?: boolean };
export type DiscordMemberGroup = { id: string; name?: string; count: number };
export type DiscordActivity = { type: number; name: string };
export type DiscordMember = { id: string; name: string; avatar?: string; status?: "online" | "idle" | "dnd" | "offline"; bot?: boolean; activity?: DiscordActivity; color?: string; group?: string };
export type DiscordMembers = { groups: DiscordMemberGroup[]; members: DiscordMember[]; partial?: boolean };
export type DiscordThread = { id: string; name: string; archived?: boolean; count?: number };
/** A channel's notifications: Discord's levels 0 all, 1 mentions, 2 nothing; null follows the server. */
export type DiscordNotify = { level: number | null; muted: boolean; guildLevel: number | null };
export type DiscordEvent = { id: string; name: string; time?: string; live?: boolean; detail?: string; count?: number };
export type DiscordSearch = { total: number; messages: DiscordMessage[] };
export type DiscordVoiceState = { available: boolean; channelId: string | null; guildId: string | null; channelName?: string; guildName?: string; connecting?: boolean;
  muted?: boolean; deafened?: boolean; users: DiscordVoiceUser[];
  inputVolume?: number; outputVolume?: number; connectedSince?: number;
  /** The signed-in account as the client's own user record has it. */
  self?: { id: string; avatar?: string } };
export type DiscordApiProfile = Omit<DiscordProfile, "activity"> & { activity?: DiscordActivity };

// ---- Keyed reads ----
type Entry = { data?: unknown; error?: DiscordApiError; at: number; loading?: boolean };
const entries = new Map<string, Entry>();
const listeners = new Map<string, Set<() => void>>();
/** Reads of a key are numbered: an older answer never replaces a newer one, whoever asked for it. */
const asked = new Map<string, number>();
const kept = new Map<string, number>();
function tell(key: string) { for (const listener of listeners.get(key) ?? []) listener(); }
/** The last answer kept for a key, if any. */
export function discordCached<T>(key: string): T | undefined { return entries.get(key)?.data as T | undefined; }
/** Changes what is kept for a key at once (a message sent, a reaction), until the next read replaces it. */
export function updateDiscordCache<T>(key: string, change: (current: T | undefined) => T | undefined) {
  const entry = entries.get(key);
  const data = change(entry?.data as T | undefined);
  entries.set(key, { ...entry, data, at: entry?.at ?? Date.now() });
  tell(key);
}
/** Asks every screen showing this key to read it again now. */
const reloads = new Map<string, Set<() => void>>();
export function reloadDiscord(key: string) { for (const reload of reloads.get(key) ?? []) reload(); }
export function forgetDiscordData() { entries.clear(); for (const key of listeners.keys()) tell(key); }

export type DiscordRead<T> = { data: T | undefined; error: DiscordApiError | undefined; loading: boolean; retry: () => void };
/** Reads `key` with `load` while `key` is set, again every `refresh` ms; null reads nothing. */
export function useDiscordRead<T>(key: string | null, load: () => Promise<T>, refresh = 0): DiscordRead<T> {
  const [, render] = useReducer((n: number) => n + 1, 0);
  const [attempt, retry] = useReducer((n: number) => n + 1, 0);
  const loader = useRef(load);
  loader.current = load;
  useEffect(() => {
    if (!key) return;
    let live = true, timer = 0, latest = 0;
    // The loader of the render that set this key: its arguments are this key's, whatever renders next.
    const load = loader.current;
    const listener = () => { if (live) render(); };
    const set = listeners.get(key) ?? new Set();
    set.add(listener);
    listeners.set(key, set);
    const read = async () => {
      window.clearTimeout(timer);
      const mine = (asked.get(key) ?? 0) + 1;
      asked.set(key, mine);
      latest = mine;
      const before = entries.get(key);
      entries.set(key, { ...before, at: before?.at ?? 0, loading: true, error: before?.data === undefined ? undefined : before.error });
      render();
      let next: Entry;
      try { next = { data: await load(), at: Date.now() }; }
      catch (error) { next = { data: entries.get(key)?.data, error: discordErrorCode(error), at: Date.now() }; }
      // An answer is kept under its own key even when the screen moved on; a newer answer of the same key wins.
      if (mine > (kept.get(key) ?? 0)) {
        kept.set(key, mine);
        entries.set(key, { ...next, loading: (asked.get(key) ?? 0) > mine });
        tell(key);
      }
      if (live && refresh && mine === latest) timer = window.setTimeout(() => void read(), next.error ? Math.max(refresh, 5000) : refresh);
    };
    const again = () => { if (live) void read(); };
    const reloadSet = reloads.get(key) ?? new Set();
    reloadSet.add(again);
    reloads.set(key, reloadSet);
    void read();
    return () => { live = false; window.clearTimeout(timer); set.delete(listener); reloadSet.delete(again); };
  }, [key, refresh, attempt]);
  const entry = key ? entries.get(key) : undefined;
  return { data: entry?.data as T | undefined, error: entry?.data === undefined ? entry?.error : undefined, loading: !!entry?.loading, retry };
}

// ---- Keys ----
export const keys = {
  guilds: () => "guilds",
  channels: (guild: string) => "channels|" + guild,
  messages: (guild: string | null, channel: string) => "messages|" + (guild ?? "@me") + "/" + channel,
  members: (guild: string, channel: string) => "members|" + guild + "/" + channel,
  pins: (guild: string | null, channel: string) => "pins|" + (guild ?? "@me") + "/" + channel,
  threads: (guild: string, channel: string) => "threads|" + guild + "/" + channel,
  notify: (guild: string, channel: string) => "notify|" + guild + "/" + channel,
  search: (guild: string | null, channel: string, query: string) => "search|" + (guild ?? "@me") + "/" + channel + "|" + query,
  profile: (channel: string) => "profile|" + channel,
  voice: () => "voice",
  events: (guild: string) => "events|" + guild,
};

export function useDiscordVoiceRead(active: boolean) {
  return useDiscordRead(active ? keys.voice() : null, () => discordApi<DiscordVoiceState>("voice"), 1500);
}

// A voice read started before an acknowledged change must never undo it.
function discardOldVoiceReads() {
  const key = keys.voice();
  kept.set(key, asked.get(key) ?? 0);
}
export async function discordVoiceVolume(channel: string, direction: "input" | "output", percent: number) {
  if (!channel || !Number.isFinite(percent)) return false;
  const value = Math.max(0, Math.min(100, Math.round(percent)));
  const key = keys.voice();
  const field = direction === "input" ? "inputVolume" : "outputVolume";
  try {
    const result = await discordApi<DiscordVoiceState>(direction === "input" ? "voice-input-volume" : "voice-output-volume", { channel, value: String(value) });
    if (result.channelId !== channel || result[field] == null || Math.abs(result[field] - value) > 1) return false;
    if (discordCached<DiscordVoiceState>(key)?.channelId === channel) {
      discardOldVoiceReads();
      updateDiscordCache<DiscordVoiceState>(key, (old) => old && ({ ...old, [field]: result[field] }));
    }
    return true;
  } catch { return false; }
  finally { reloadDiscord(key); }
}

// An action in either Discord surface refreshes all readers of the same live voice state.
voiceListeners.add(() => {
  discardOldVoiceReads();
  reloadDiscord(keys.voice());
  window.setTimeout(() => reloadDiscord(keys.voice()), 700);
});
