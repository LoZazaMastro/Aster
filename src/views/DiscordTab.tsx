import { useEffect, useEffectEvent, useLayoutEffect, useMemo, useRef, useState } from "react";
import { AnimatePresence } from "motion/react";
import { api } from "../api";
import { cachedDiscordConversation, discordChannels, discordInvoke, discordSnapshot, discordSteps, discordTabOpenListeners, discordVoice, isVoiceKind, joinDiscordVoice, openDiscordWeb,
  pinDiscordFriend, refreshDiscordState, rememberDiscordChannels, rememberDiscordConversation, takeDiscordConversation, useDiscordWidget, visibleDiscordPins, voiceListeners } from "../discord";
import type { DiscordConversation, DiscordEntry, DiscordFriend, DiscordMessage, DiscordWidgetState, VoiceControl } from "../discord";
import { DiscordApiFailure, discordApi, discordErrorCode, discordErrorText, keys, reloadDiscord, updateDiscordCache, useDiscordRead, useDiscordVoiceRead } from "../discordData";
import type { DiscordActivity, DiscordApiProfile, DiscordChannels, DiscordEvent, DiscordMessages, DiscordNotify, DiscordSearch, DiscordThread,
  DiscordVoiceUser } from "../discordData";
import { discordPlainText } from "../components/DiscordMarkup";
import { shownDiscordGuilds, takeDiscordGuilds, takeDiscordPerson, takeDiscordSection } from "../discord";
import type { DiscordGuildsAnswer } from "../discord";
import { FilterRibbon } from "../components/FilterRibbon";
import { SectionRibbon } from "../components/SectionRibbon";
import { useHints, type Hint } from "../components/Hints";
import { SetupScroll } from "../components/SetupScroll";
import { TextPrompt } from "../components/TextPrompt";
import { AsterLoader } from "../components/AsterLoader";
import { SetupAction } from "../components/SetupAction";
import { Bone, useLoadingSweep } from "../components/SpotifyArtwork";
import { DiscordAvatar as Avatar, DiscordIcon as Icon, DiscordMark, activityOf, discordGameLine, presenceOf, type DiscordIconName as IconName } from "../components/DiscordParts";
import { AsterState } from "../design";
import { nextCinemaFocus } from "./cinemaFocus";
import { ActionSheet, Chat, ChatSkeleton, MessagePicture, messagePictures, type Pending, type Sheet, type SideList } from "./DiscordChat";
import { DiscordSettings, presenceLabel, type SettingsDropdown, type SettingsPageId } from "./DiscordSettings";
import { locale, t } from "../i18n";
import { Layer, useInput, type Action } from "../input";
import { toast, useStore } from "../store";
import { DiscordAuthorProfile, type AuthorTarget } from "./DiscordAuthorProfile";
import "./discord-tab.css";

/* The Discord tab: Discord's own layout for each page (servers / channels / chat, direct messages beside
   their chat, the friends list with its tabs beside «Active now», user settings), drawn in Aster's style
   and driven by the pad as real columns. Data comes from the hidden Discord page (discord.ts). */

type Section = "servers" | "dms" | "friends" | "settings";
const SECTIONS: readonly { id: Section; label: string }[] = [
  { id: "servers", label: "Servers" }, { id: "dms", label: "Direct messages" }, { id: "friends", label: "Friends" }, { id: "settings", label: "Settings" },
];
type Prompt = { title: string; hint: string; initial: string; multiline?: boolean; done: (value: string) => void; cancel?: () => void };

// ---- Small pieces ----------------------------------------------------------------------------

/** Moves the scroll box that holds `item` just enough to show it clear of the fades. */
function reveal(item: HTMLElement) {
  const view = item.closest<HTMLElement>(".setup-scroll-viewport");
  if (!view) return;
  // A voice channel shows the people inside it along with it; a message its reactions.
  const whole = item.closest<HTMLElement>(".dc-voice-channel") ?? item;
  let box = whole.getBoundingClientRect();
  const reactions = item.matches(".dc-msg") ? item.nextElementSibling : null;
  if (reactions?.matches(".dc-reactions")) box = new DOMRect(box.left, box.top, box.width, reactions.getBoundingClientRect().bottom - box.top);
  const frame = view.getBoundingClientRect();
  const margin = Math.min(28, frame.height / 6);
  if (box.top < frame.top + margin) view.scrollTop += box.top - frame.top - margin;
  else if (box.bottom > frame.bottom - margin) view.scrollTop += Math.min(box.bottom - frame.bottom + margin, box.top - frame.top - margin);
}

function SkeletonRows({ count, lines = 2, square }: { count: number; lines?: number; square?: boolean }) {
  return <>{Array.from({ length: count }, (_, index) => <div key={index} className="dc-row is-bone" aria-hidden="true">
    <Bone round={!square} className={"dc-bone-avatar" + (square ? " is-square" : "")} />
    <span className="dc-bone-lines">
      <Bone className="dc-bone-line" style={{ width: `${48 + (index * 23) % 42}%` }} />
      {lines > 1 && <Bone className="dc-bone-line is-thin" style={{ width: `${30 + (index * 31) % 40}%` }} />}
    </span>
  </div>)}</>;
}

/** What someone is doing, as Discord words it under their name. */
export function activityText(activity?: DiscordActivity) {
  if (!activity?.name) return undefined;
  const words = ["Playing {name}", "Streaming {name}", "Listening to {name}", "Watching {name}", "{name}", "Competing in {name}"][activity.type] ?? "{name}";
  return t(words, { name: activity.name });
}
const NOTIFY_LEVELS = ["All messages", "Only @mentions", "Nothing"] as const;

// ---- Voice panel ---------------------------------------------------------------------------------

function VoicePanel({ state, owner, index, faces, onVoice }: {
  state: DiscordWidgetState; owner: string; index: number; faces: Map<string, string | undefined>; onVoice: (id: VoiceControl) => void;
}) {
  const muted = !!state.muted || !!state.deafened;
  const [channel, server] = (state.voiceChannel ?? "").split(" / ");
  const controls: [VoiceControl, IconName, string, boolean][] = [
    ["mic", muted ? "mic-off" : "mic", muted ? "Unmute microphone" : "Mute microphone", muted],
    ["sound", state.deafened ? "headphones-off" : "headphones", state.deafened ? "Undeafen" : "Deafen", !!state.deafened],
    ["leave", "hangup", "Disconnect voice", false],
  ];
  const people = state.participants.slice(0, 6);
  const talking = new Set(state.speaking ?? []);
  return <section className="dc-voice" data-dc-col={owner} data-dc-index={index} data-dc-voice aria-label={t("Voice connected")}>
    <div className="dc-voice-head">
      <span className="dc-voice-signal"><Icon name="signal" /></span>
      <span className="dc-voice-copy"><strong>{t("Voice connected")}</strong>{channel && <small>{channel}{server && <> · {server}</>}</small>}</span>
      {!!people.length && <span className="dc-voice-people" aria-label={state.participants.join(", ")}>
        {people.map((person) => <span key={person} className={"dc-voice-face" + (talking.has(person) ? " is-speaking" : "")}><Avatar name={person} src={faces.get(person)} size="xs" /></span>)}
        {state.participants.length > people.length && <span className="dc-voice-more">+{state.participants.length - people.length}</span>}
      </span>}
    </div>
    <div className="dc-voice-controls">{controls.filter(([id]) => state.controls.includes(id)).map(([id, icon, label, pressed]) =>
      <button key={id} type="button" className={"dc-voice-button is-" + id + (pressed ? " is-off" : "")} data-dc-item data-dc-key={"voice:" + id}
        data-dc-hint={label} aria-pressed={id === "leave" ? undefined : pressed} aria-label={t(label)} onClick={() => onVoice(id)}><Icon name={icon} /></button>)}
    </div>
  </section>;
}

// ---- The player's own panel ----------------------------------------------------------------------

/** Discord's panel at the bottom left: avatar with presence, name and custom status, microphone and headphones. */
function UserPanel({ state, owner, index, onVoice }: {
  state: DiscordWidgetState; owner: string; index: number; onVoice: (id: VoiceControl) => void;
}) {
  const muted = !!state.muted || !!state.deafened;
  const presence = state.accountStatus ?? "online";
  const controls = state.panelControls ?? state.controls.filter((id) => id !== "leave");
  return <section className="dc-user" data-dc-col={owner} data-dc-index={index} data-dc-voice aria-label={t("My account")}>
    <Avatar name={state.accountName ?? "Discord"} src={state.accountAvatar} size="md" status={presence} />
    <span className="dc-user-copy"><strong>{state.accountName ?? "Discord"}</strong>
      <small>{[t(presenceLabel(presence)), state.accountNote].filter(Boolean).join(" · ")}</small></span>
    <span className="dc-user-keys">
      {controls.includes("mic") && <button type="button" className={"dc-user-key" + (muted ? " is-off" : "")} data-dc-item data-dc-key="user:mic"
        data-dc-hint={muted ? "Unmute microphone" : "Mute microphone"} aria-pressed={muted} aria-label={t(muted ? "Unmute microphone" : "Mute microphone")}
        onClick={() => onVoice("mic")}><Icon name={muted ? "mic-off" : "mic"} /></button>}
      {controls.includes("sound") && <button type="button" className={"dc-user-key" + (state.deafened ? " is-off" : "")} data-dc-item data-dc-key="user:sound"
        data-dc-hint={state.deafened ? "Undeafen" : "Deafen"} aria-pressed={!!state.deafened} aria-label={t(state.deafened ? "Undeafen" : "Deafen")}
        onClick={() => onVoice("sound")}><Icon name={state.deafened ? "headphones-off" : "headphones"} /></button>}
    </span>
  </section>;
}

// ---- The tab -------------------------------------------------------------------------------------

/** `embedded`: the same tab inside the Control Center's Discord widget, with the Center's input priority;
    B from the first column goes back to the widget instead of leaving. */
export function DiscordTab({ active, embedded }: { active: boolean; embedded?: { priority: number; onExit: () => void } }) {
  const priority = embedded?.priority ?? Layer.view;
  const live = useDiscordWidget(active, true);
  const connected = useStore((s) => s.accounts?.discordLinked === true);
  const apiOn = active && connected && !live?.requiresLogin;
  // The call as the client's own voice stores tell it (discord_api.js); the page's buttons only when that is missing.
  const voiceRead = useDiscordVoiceRead(apiOn);
  const voiceNow = voiceRead.data?.available ? voiceRead.data : undefined;
  const lastVoiceReport = useRef("");
  useEffect(() => {
    if (!voiceNow) return;
    const report = voiceNow.channelId
      ? `${voiceNow.connecting ? "connecting" : "connected"} microphone=${voiceNow.muted ? "muted" : "unmuted"} output=${voiceNow.deafened ? "deafened" : "undeafened"}` : "";
    if (report === lastVoiceReport.current) return;
    lastVoiceReport.current = report;
    api.log("info", `discord call: voice ${report || "disconnected"}`);
  }, [voiceNow]);
  const guildsRead = useDiscordRead(apiOn ? keys.guilds() : null, () => discordApi<DiscordGuildsAnswer>("guilds").then(takeDiscordGuilds), 20_000);
  const saved = useStore((s) => s.settings?.aster?.discordLinks);
  // The previous session's lists stand in until the hidden page answers.
  const snapshot = useMemo(() => live ? null : discordSnapshot(), [live]);
  const page = live && !live.requiresLogin ? live : connected && !live?.requiresLogin ? snapshot : null;
  const readyVoice = !!voiceNow?.channelId && voiceNow.connecting === false;
  const base: DiscordWidgetState | null = page && voiceNow ? { ...page, inCall: readyVoice, controls: readyVoice ? ["mic", "sound", "leave"] : [],
    participants: voiceNow.users.map((user) => user.name), speaking: voiceNow.users.filter((user) => user.speaking).map((user) => user.name),
    muted: voiceNow.muted ?? page.muted, deafened: voiceNow.deafened ?? page.deafened, panelControls: ["mic", "sound"],
    voiceChannel: voiceNow.channelId ? [voiceNow.channelName, voiceNow.guildName].filter(Boolean).join(" / ") : undefined } : page;
  // The player's picture comes from the client's own user record when it has one: the page's panel does not
  // always draw a picture that can be read, and the panel then showed the default avatar for good.
  const selfAvatar = voiceRead.data?.self?.avatar;
  const state = base ? { ...base, accountAvatar: selfAvatar ?? base.accountAvatar } as DiscordWidgetState : null;
  const login = !connected || !!live?.requiresLogin;

  const pins = visibleDiscordPins(saved, state, connected);
  const known = new Map((state?.friends ?? []).map((friend) => [friend.id, friend]));
  const dms: (DiscordFriend & { pinned?: boolean })[] = [...pins.map((pin) => ({ ...pin, ...known.get(pin.id), pinned: true })),
    ...(state?.friends ?? []).filter((friend) => !pins.some((pin) => pin.id === friend.id))];
  const people = state?.people ?? [];
  // Friends: every friend from Discord's «All» list, online first; without it, those known to be online.
  const everyFriend = (state?.friendsAll?.length ? state.friendsAll : people).filter((person) => !person.request && !person.blocked);
  const isOnline = (person: DiscordEntry) => { const presence = presenceOf(person); return !!presence && presence !== "offline"; };
  const friendsOnline = [...everyFriend.filter(isOnline)].sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: "base" }));
  const friendsOffline = [...everyFriend.filter((person) => !isOnline(person))].sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: "base" }));
  // Servers in Discord's order with their folders, from the client; the page's own list until that answers.
  // Whatever the list comes from, it is shown in the one remembered order (discordGuildOrder.ts), so
  // servers never jump around when the source changes (at startup, or while Discord's page reloads).
  const guilds = useMemo(() => shownDiscordGuilds(guildsRead.data, state?.guilds), [guildsRead.data, state?.guilds]);
  // Faces for names that only come as text (voice users, call participants).
  const faces = new Map<string, string | undefined>();
  for (const entry of [...(voiceNow?.users ?? []), ...people, ...dms]) if (entry.avatar && !faces.has(entry.name)) faces.set(entry.name, entry.avatar);
  if (state?.accountName && state.accountAvatar) faces.set(state.accountName, state.accountAvatar);

  const [section, setSection] = useState<Section>("servers");
  const [dmId, setDmId] = useState<string>();
  const [guildId, setGuildId] = useState<string>();
  const [channelBy, setChannelBy] = useState<Record<string, string>>({});
  const [settingsPage, setSettingsPage] = useState<SettingsPageId>("account");
  // A reply being written: the message answered, in its conversation.
  const [replyTo, setReplyTo] = useState<{ key: string; message: DiscordMessage } | null>(null);
  // Older messages around one opened from search or pins, in place of the newest.
  const [around, setAround] = useState<{ key: string; id: string } | null>(null);
  const [prompt, setPrompt] = useState<Prompt | null>(null);
  const [busy, setBusy] = useState(false);
  const [pending, setPending] = useState<Pending[]>([]);
  const [opening, setOpening] = useState<string>();
  const [joining, setJoining] = useState<string>();
  const [signingIn, setSigningIn] = useState(false);
  const [sideOf, setSideOf] = useState<{ key: string; kind: "pins" | "threads" | "search" | "profile"; query?: string } | null>(null);
  // The action sheet: a message's menu, a picker of emoji, a channel's notifications, a friend's actions.
  type SheetState = { kind: "message" | "react" | "compose" | "notify" | "friend" | "gif" | "add"; key: string; id?: string; armed?: boolean;
    gifs?: { id: string; src: string }[] | null };
  const [sheetState, setSheet] = useState<SheetState | null>(null);
  const [threadBy, setThreadBy] = useState<Record<string, DiscordEntry>>({});
  const [eventsOf, setEventsOf] = useState<string | null>(null);
  // A message asked from search or pins that Discord is still loading: focus it once it is in the chat.
  const [jumpTo, setJumpTo] = useState<{ key: string; id: string; since: number } | null>(null);
  const [afterOpen, setAfterOpen] = useState<string | null>(null);
  const [author, setAuthor] = useState<AuthorTarget | null>(null);
  const [picture, setPicture] = useState<{ key: string; account?: string; id: string; index: number; host: HTMLElement } | null>(null);
  const [focusInfo, setFocusInfo] = useState<{ col?: string; index: number; hint?: string; voice?: boolean; modal?: boolean; adjust?: boolean; menu?: boolean; message?: string }>({ index: 0 });
  const writing = !!prompt;

  const root = useRef<HTMLElement>(null);
  useLoadingSweep(root, active);
  const chatView = useRef<HTMLDivElement>(null);
  const popupHost = useRef<HTMLDivElement>(null);
  const memory = useRef<Record<string, string>>({});
  const plan = useRef<{ col: string; key?: string } | null>({ col: "first" });
  const dropdownRef = useRef<SettingsDropdown | null>(null);
  const adjustRef = useRef<((key: string, step: -1 | 1) => boolean) | null>(null);
  // Asking for focus somewhere re-renders, so the plan applies even when nothing else changed.
  const [, rerender] = useState(0);
  function focusLater(col: string, key?: string) { plan.current = { col, key }; rerender((n) => n + 1); }

  // Defaults: the first conversation and the first server are selected until the player picks another.
  // Functional updates: a conversation asked from outside (the widget, a notification) in the same pass wins.
  useEffect(() => { if (!dmId && dms[0]) setDmId((current) => current ?? dms[0].id); }, [dmId, dms[0]?.id]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => { if (!guildId && guilds[0]) setGuildId((current) => current ?? guilds[0].id); }, [guildId, guilds[0]?.id]); // eslint-disable-line react-hooks/exhaustive-deps

  const channelId = guildId ? channelBy[guildId] : undefined;
  const target = section === "dms" ? (dmId ? { guild: null, channel: dmId } : null)
    : section === "servers" ? (guildId ? { guild: guildId, channel: channelId ?? null } : null)
    : section === "friends" ? { guild: null, channel: null } : null;
  const convKey = target?.channel ? (target.guild ?? "@me") + "/" + target.channel : undefined;

  // ---- Discord's data for what is on screen, each read keyed by its server and channel ----
  const channelsRead = useDiscordRead(apiOn && section === "servers" && guildId ? keys.channels(guildId) : null, () => {
    const guild = guildId!;
    return discordApi<DiscordChannels>("channels", { guild }).then((answer) => {
      if (answer?.guild !== guild || !Array.isArray(answer.channels)) throw new DiscordApiFailure("failed");
      rememberDiscordChannels(guild, answer.channels);
      return answer;
    });
  }, 4000);
  const eventsRead = useDiscordRead(apiOn && section === "servers" && guildId ? keys.events(guildId) : null,
    () => discordApi<DiscordEvent[]>("events", { guild: guildId }), 120_000);
  const listHere = guildId ? channelsRead.data?.channels ?? (channelsRead.error ? undefined : discordChannels(guildId)) : undefined;
  const channelHere = listHere?.find((entry) => entry.id === channelId && !isVoiceKind(entry.kind));
  // A forum lists posts, not messages: it opens on its threads.
  const forum = channelHere?.kind === "forum" || channelHere?.kind === "media";
  const aroundId = around && around.key === convKey ? around.id : undefined;
  const messagesRead = useDiscordRead(apiOn && target?.channel && !(section === "servers" && forum)
    ? keys.messages(target.guild, target.channel) + (aroundId ? "|around:" + aroundId : "") : null, () => {
    const { guild, channel } = target!, id = aroundId;
    return discordApi<DiscordMessages>("messages", { guild, channel, message: id, value: id ? "around" : null }).then((answer) => {
      if (answer?.channel !== channel || !Array.isArray(answer.messages)) throw new DiscordApiFailure("failed");
      return answer;
    });
  }, aroundId ? 0 : 3000);
  const replying = replyTo && replyTo.key === convKey ? replyTo.message : undefined;
  const read = messagesRead.data;
  const typing = read?.typingUsers?.length ? t(read.typingUsers.length > 1 ? "{names} are typing…" : "{names} is typing…", { names: read.typingUsers.join(", ") }) : undefined;
  const conversation: DiscordConversation | undefined = read ? { messages: read.messages, canSend: read.canSend, canCall: read.canCall, typing,
      replying: replying ? t("Replying to {name}", { name: replying.author }) : undefined }
    : convKey && !aroundId ? cachedDiscordConversation(convKey) : undefined;
  useEffect(() => {
    if (!read || aroundId || !convKey) return;
    rememberDiscordConversation(convKey, { messages: read.messages, canSend: read.canSend, canCall: read.canCall });
    // Messages sent from Aster leave the waiting list once Discord lists them.
    setPending((list) => list.filter((entry) => entry.key !== convKey || (Date.now() - entry.at < 15_000
      && !read.messages.some((message) => message.mine && message.text === entry.text && (!message.time || Date.parse(message.time) >= entry.at - 60_000)))));
  }, [read]); // eslint-disable-line react-hooks/exhaustive-deps

  const sideKind = sideOf && sideOf.key === convKey ? sideOf : forum && convKey ? { key: convKey, kind: "threads" as const } : undefined;
  const sideArgs = { guild: target?.guild ?? null, channel: target?.channel ?? null };
  const pinsRead = useDiscordRead(apiOn && sideKind?.kind === "pins" && target?.channel ? keys.pins(target.guild, target.channel) : null,
    () => discordApi<DiscordMessage[]>("pins", sideArgs));
  const threadsRead = useDiscordRead(apiOn && sideKind?.kind === "threads" && target?.guild && target.channel ? keys.threads(target.guild, target.channel) : null,
    () => discordApi<DiscordThread[]>("threads", sideArgs), 30_000);
  const searchRead = useDiscordRead(apiOn && sideKind?.kind === "search" && sideKind.query && target?.channel ? keys.search(target.guild, target.channel, sideKind.query) : null,
    () => discordApi<DiscordSearch>("search", { ...sideArgs, text: sideKind!.query }));
  const profileRead = useDiscordRead(apiOn && sideKind?.kind === "profile" && target?.channel && !target.guild ? keys.profile(target.channel) : null,
    () => discordApi<DiscordApiProfile>("profile", { channel: target!.channel }));
  const errorOf = (read: { error?: Parameters<typeof discordErrorText>[0] }) => read.error ? discordErrorText(read.error) : undefined;
  const sideShown: SideList | undefined = !sideKind ? undefined
    : sideKind.kind === "pins" ? { kind: "pins", messages: pinsRead.data ?? null, error: errorOf(pinsRead) }
    : sideKind.kind === "search" ? { kind: "search", query: sideKind.query, messages: searchRead.data?.messages ?? null, total: searchRead.data?.total, error: errorOf(searchRead) }
    : sideKind.kind === "threads" ? { kind: "threads", threads: threadsRead.data ?? null, error: errorOf(threadsRead) }
    : { kind: "profile", profile: profileRead.data ? { ...profileRead.data, activity: activityText(profileRead.data.activity) } : profileRead.error ? {} : null, error: errorOf(profileRead) };
  const sideRetry = sideKind?.kind === "pins" ? pinsRead.retry : sideKind?.kind === "search" ? searchRead.retry : sideKind?.kind === "threads" ? threadsRead.retry : profileRead.retry;
  const notifyKey = sheetState?.kind === "notify" && sheetState.key === convKey && target?.guild && target.channel ? keys.notify(target.guild, target.channel) : null;
  const notifyRead = useDiscordRead(apiOn ? notifyKey : null, () => discordApi<DiscordNotify>("notify", sideArgs));
  const sheetHere = sheetState && sheetState.key === (sheetState.kind === "friend" ? "friends" : convKey) ? sheetState : null;
  const menuFor = sheetHere && (sheetHere.kind === "message" || sheetHere.kind === "react") ? sheetHere.id : undefined;
  const menu = sheetHere;
  const visibleAuthor = active && !login && author && author.account === state?.accountId && author.guild === target?.guild && author.channel === target.channel && conversation?.messages.some(m => m.id === author.message && m.authorId === author.id) ? author : null;
  useLayoutEffect(() => { if (author && !visibleAuthor) setAuthor(null); }, [author, visibleAuthor]);
  function closeAuthor() {
    setAuthor(null);
    if (visibleAuthor) focusLater("chat", "msg:" + visibleAuthor.message);
  }
  const picturesOf = (id?: string) => id ? messagePictures(conversation?.messages.find(message => message.id === id)) : [];
  const pictures = picture && picture.key === convKey && picture.account === state?.accountId && !login
    ? picturesOf(picture.id) : [];
  const viewing = picture && pictures[picture.index] ? picture : null;
  function showPicture(id: string, url?: string) {
    if (!active || writing || menu || !convKey || !root.current) return;
    const sources = picturesOf(id);
    const index = url ? sources.indexOf(url) : 0;
    if (!sources[index]) return;
    const host = root.current.closest<HTMLElement>(".app") ?? root.current.ownerDocument.body;
    setPicture({ id, index, key: convKey, account: state?.accountId, host });
  }
  function closePicture() {
    if (!viewing) return;
    setPicture(null);
    focusLater("chat", "msg:" + viewing.id);
  }
  useLayoutEffect(() => {
    if (picture && !viewing) setPicture(null);
  }, [picture, viewing]);

  // The hidden Discord page follows what is on screen: Discord then marks it read and loads its member list,
  // and the few actions still done through its own buttons (calls, GIFs, waves) find it. What Aster shows is
  // read by id above, never from this page, so a page still showing the previous place changes nothing here.
  useEffect(() => {
    if (!active || login || !target || opening) return;
    const { guild, channel } = target;
    let live = true;
    const timer = window.setTimeout(() => {
      void discordInvoke("discord_workspace_panel", { bounds: null, channel, guild, refresh: !channel && !guild })
        .then(() => { if (live && (!channel || guild)) void refreshDiscordState(true); }).catch(() => undefined);
    }, 120);
    return () => { live = false; window.clearTimeout(timer); };
  }, [active, login, section, target?.guild, target?.channel, opening]); // eslint-disable-line react-hooks/exhaustive-deps

  // Aster's friends list is Discord's «All» tab, split by presence: keep that tab chosen in Discord while
  // the section shows (Discord may have drawn another one, or the page may still be loading).
  const allTabShown = state?.friendsPage && state.friendsTab === "all";
  useEffect(() => {
    if (!active || login || opening || section !== "friends" || allTabShown) return;
    let live = true, timer = 0, tries = 0;
    const press = async () => {
      const done = await discordInvoke<boolean>("discord_widget", { action: "friends:all" }).catch(() => false);
      if (!live) return;
      if (done) { void refreshDiscordState(true); return; }
      if (++tries < 20) timer = window.setTimeout(() => void press(), 600);
    };
    timer = window.setTimeout(() => void press(), 250);
    return () => { live = false; window.clearTimeout(timer); };
  }, [active, login, section, allTabShown, opening]);

  // A conversation opens on its newest message, and follows new ones unless the player is reading back.
  const newest = conversation?.messages[conversation.messages.length - 1]?.id;
  const shownKey = useRef<string | undefined>(undefined);
  useLayoutEffect(() => {
    const view = chatView.current;
    if (!view) return;
    const opened = shownKey.current !== convKey;
    shownKey.current = convKey;
    const reading = view.contains(document.activeElement) && document.activeElement?.matches(".dc-msg, .dc-reaction");
    // A message asked from search or pins is where the player lands, not the newest one.
    const jumping = !opened && !!plan.current?.key?.startsWith("msg:");
    if ((opened || !reading) && !menuFor && !viewing && !visibleAuthor && !jumping) view.scrollTo({ top: view.scrollHeight, behavior: opened ? "instant" : "smooth" });
  }, [convKey, newest, pending.length, !!conversation, sideShown === undefined]); // eslint-disable-line react-hooks/exhaustive-deps

  // A new conversation or channel: entering its column starts again from the composer, without menus.
  useEffect(() => { delete memory.current["dms:chat"]; }, [dmId]);
  useEffect(() => { delete memory.current["servers:chat"]; setEventsOf((current) => current === guildId && !channelId ? current : null); }, [channelId, guildId]);
  useEffect(() => { setSheet((current) => current?.kind === "friend" ? current : null); }, [convKey]);
  // A voice call asked from a friend's menu starts once the conversation is open.
  useEffect(() => {
    if (!afterOpen || convKey !== "@me/" + afterOpen || !conversation) return;
    setAfterOpen(null);
    void act("call");
  }, [afterOpen, convKey, !!conversation]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (!jumpTo) return;
    if (jumpTo.key !== convKey) { setJumpTo(null); return; }
    if (conversation?.messages.some((entry) => entry.id === jumpTo.id)) { setJumpTo(null); focusLater("chat", "msg:" + jumpTo.id); return; }
    if (messagesRead.error && !messagesRead.loading) { setJumpTo(null); setAround(null); toast(t(discordErrorText(messagesRead.error)), "warn"); focusLater("chat", "compose"); return; }
    const timeout = window.setTimeout(() => { setJumpTo(null); setAround(null); toast(t("Discord can’t find this message"), "warn"); }, Math.max(0, 14_000 - (Date.now() - jumpTo.since)));
    return () => window.clearTimeout(timeout);
  }, [jumpTo, convKey, conversation, messagesRead.error, messagesRead.loading]); // eslint-disable-line react-hooks/exhaustive-deps

  // Resolve only the requested person's DM. The hidden page's currentId may
  // still belong to an entirely different chat, even after a successful click.
  useEffect(() => {
    if (!opening) return;
    if (!active || login) { setOpening(undefined); return; }
    let live = true, timer = 0, routed = false, all = false;
    const fail = () => {
      if (!live) return;
      live = false;
      setOpening(undefined);
      toast(t("Discord did not open the conversation"), "warn");
    };
    const timeout = window.setTimeout(fail, 8000);
    const resolve = async () => {
      if (!live) return;
      const answer = await discordInvoke<unknown>("discord_widget", { action: "person:" + opening });
      if (!live) return;
      if (typeof answer === "string" && /^\d{16,20}$/.test(answer)) {
        live = false;
        openDm(answer, true);
        return;
      }
      if (answer === "friends" && !routed) {
        routed = true;
        await discordInvoke("discord_workspace_panel", { bounds: null, channel: null, guild: null, refresh: true });
      } else if (answer === "list") {
        if (!all) all = await discordInvoke<boolean>("discord_widget", { action: "friends:all" });
        if (live && all) void refreshDiscordState(true);
      } else if (answer !== "friends" && answer !== "waiting") { fail(); return; }
      if (live) timer = window.setTimeout(() => void resolve().catch(fail), answer === "waiting" ? 220 : 420);
    };
    void resolve().catch(fail);
    return () => { live = false; window.clearTimeout(timer); window.clearTimeout(timeout); };
  }, [opening, active, login]); // eslint-disable-line react-hooks/exhaustive-deps

  const openRequestedConversation = useEffectEvent(() => {
    const id = takeDiscordConversation();
    const person = takeDiscordPerson();
    const opened = takeDiscordSection();
    if (id) openDm(id, true);
    else if (person) { void message({ id: person, name: "", messageable: true }); }
    else if (opened) { setOpening(undefined); setSection(opened); plan.current = { col: "first" }; }
    else plan.current ??= { col: focusInfo.col ?? "first" };
  });
  useEffect(() => {
    if (!active) return;
    openRequestedConversation();
    const onOpen = () => openRequestedConversation();
    discordTabOpenListeners.add(onOpen);
    return () => { discordTabOpenListeners.delete(onOpen); };
  }, [active]);

  // ---- Focus: columns, memory, recovery ----
  const items = () => Array.from(root.current?.querySelectorAll<HTMLElement>("[data-dc-item]") ?? [])
    .filter((item) => item.checkVisibility({ visibilityProperty: true }) && !item.closest("[inert],[hidden]") && !item.matches(":disabled"));
  const colOf = (item: Element | null) => item?.closest<HTMLElement>("[data-dc-col]") ?? null;
  const indexOf = (item: Element | null) => Number(colOf(item)?.dataset.dcIndex ?? 0);
  function focusItem(item: HTMLElement | null | undefined) {
    if (!item) return false;
    item.focus({ preventScroll: true });
    reveal(item);
    return true;
  }
  /** Lands in a column on what was focused there last, else what is selected or its entry, else the first item. */
  function enterColumn(col: string, key?: string) {
    const all = items();
    const inColumn = all.filter((item) => colOf(item)?.dataset.dcCol === col && !colOf(item)?.hasAttribute("data-dc-voice"));
    const voice = all.filter((item) => colOf(item)?.dataset.dcCol === col);
    const remembered = key ?? memory.current[section + ":" + col];
    const pick = (remembered && (key ? voice : inColumn).find((item) => item.dataset.dcKey === remembered))
      || inColumn.find((item) => item.matches('[aria-current="true"],[aria-selected="true"]'))
      || inColumn.find((item) => item.hasAttribute("data-dc-entry"))
      || inColumn[0] || voice[0];
    return focusItem(pick);
  }
  function columns() {
    const order = new Map<string, number>();
    for (const element of root.current?.querySelectorAll<HTMLElement>("[data-dc-col]") ?? []) {
      if (!order.has(element.dataset.dcCol!)) order.set(element.dataset.dcCol!, Number(element.dataset.dcIndex ?? 0));
    }
    return [...order.entries()].sort((a, b) => a[1] - b[1]).map(([col]) => col);
  }
  function applyPlan() {
    if (!plan.current || !root.current) return;
    const cols = columns();
    if (!cols.length) return;
    const col = plan.current.col === "first" || !cols.includes(plan.current.col) ? cols[0] : plan.current.col;
    // A server just opened: its channels are still being read. The focus waits on the server for them,
    // instead of landing on the keys under the column (the microphone).
    if (col === "channels" && !plan.current.key && section === "servers" && guildId && !listHere && !channelsRead.error) return;
    // A conversation just opened lands on its composer: while its messages are read the composer is not there
    // yet, and the focus waits where it is instead of landing on another key of the chat (the call button).
    if (col === "chat" && plan.current.key === "compose" && !messagesRead.data && !messagesRead.error
      && !root.current.querySelector('[data-dc-col="chat"] [data-dc-key="compose"]')) return;
    if (enterColumn(col, plan.current.key)) plan.current = null;
  }
  useLayoutEffect(() => {
    if (!active || writing || viewing || visibleAuthor) return;
    applyPlan();
    // Never lost: if the focused row went away, land again in the column it was in.
    const focused = document.activeElement;
    if (!plan.current && (!focused || focused === document.body || !focused.isConnected)) {
      plan.current = { col: focusInfo.col ?? "first" };
      applyPlan();
    }
    // A row can change what A does without moving (a toggle pressed): read it again.
    const now = document.activeElement;
    if (now instanceof HTMLElement && root.current?.contains(now)) noteFocus(now.closest<HTMLElement>("[data-dc-item]"));
  });
  function onFocusIn(event: React.FocusEvent) { noteFocus((event.target as HTMLElement).closest<HTMLElement>("[data-dc-item]")); }
  /** Remembers the focused item in its column and keeps the hints in step with it. */
  function noteFocus(item: HTMLElement | null) {
    if (!item) return;
    const column = colOf(item);
    const col = column?.dataset.dcCol;
    // The voice panel keeps its own memory, so B from it goes back to the row the player left.
    if (col && item.dataset.dcKey && !column?.hasAttribute("data-dc-modal")) memory.current[section + ":" + col + (column?.hasAttribute("data-dc-voice") ? ":voice" : "")] = item.dataset.dcKey;
    const next = { col, index: indexOf(item), hint: item.dataset.dcHint, message: item.dataset.dcMessage, voice: !!column?.hasAttribute("data-dc-voice"),
      modal: !!column?.hasAttribute("data-dc-modal"), adjust: item.hasAttribute("data-dc-adjust"), menu: item.hasAttribute("data-dc-menu") };
    setFocusInfo((old) => old.col === next.col && old.index === next.index && old.hint === next.hint && old.voice === next.voice
      && old.modal === next.modal && old.adjust === next.adjust && old.menu === next.menu && old.message === next.message ? old : next);
  }
  // Moving over servers, channels and conversations only moves the focus: what is open beside the list
  // changes when the player presses A (or clicks) on a row, never by passing over it.

  function move(current: HTMLElement, direction: "up" | "down" | "left" | "right") {
    // A level: left and right change it.
    if ((direction === "left" || direction === "right") && current.hasAttribute("data-dc-adjust")
      && adjustRef.current?.(current.dataset.dcKey ?? "", direction === "left" ? -1 : 1)) return;
    const all = items();
    const column = colOf(current);
    const col = column?.dataset.dcCol;
    const same = all.filter((item) => colOf(item)?.dataset.dcCol === col);
    let next = nextCinemaFocus(same, current, direction);
    // From something wide (a row, the composer) into a row of keys: the row starts on its first key.
    if (next && (direction === "up" || direction === "down") && current.offsetWidth > next.offsetWidth * 1.8) {
      const top = next.getBoundingClientRect().top;
      next = same.filter((item) => Math.abs(item.getBoundingClientRect().top - top) < 4)
        .sort((a, b) => a.getBoundingClientRect().left - b.getBoundingClientRect().left)[0] ?? next;
    }
    if (next) { focusItem(next); return; }
    // A menu keeps the focus until it closes.
    if (direction === "up" || direction === "down" || column?.hasAttribute("data-dc-modal")) return "edge" as const;
    const cols = columns().filter((name) => name !== "menu");
    const at = cols.indexOf(col ?? "");
    for (let index = at + (direction === "left" ? -1 : 1); index >= 0 && index < cols.length; index += direction === "left" ? -1 : 1) {
      if (enterColumn(cols[index])) return;
    }
    return "edge" as const;
  }
  function back(current: HTMLElement) {
    const column = colOf(current);
    if (column?.hasAttribute("data-dc-modal")) { closeMenu(); return true; }
    if (column?.hasAttribute("data-dc-voice")) return enterColumn(columns()[0]) || false;
    if (column?.dataset.dcCol === "chat" && eventsOf && section === "servers") { setEventsOf(null); focusLater("channels", "events"); return true; }
    if (column?.dataset.dcCol === "chat" && sideShown !== undefined && !forum) { const kind = sideShown.kind; setSideOf(null); focusLater("chat", kind); return true; }
    const cols = columns().filter((name) => name !== "menu");
    const at = cols.indexOf(column?.dataset.dcCol ?? "");
    if (at > 0) return enterColumn(cols[at - 1]);
    return false;
  }
  function changeSection(next: Section) {
    if (next === section) return;
    setOpening(undefined);
    setSheet(null);
    plan.current = { col: "first" };
    setSection(next);
  }

  // ---- Actions ----
  function openDm(id: string, enter: boolean) {
    setOpening(undefined);
    setSection("dms");
    setDmId(id);
    if (enter) focusLater("chat", "compose"); else focusLater("list", "dm:" + id);
  }
  function message(person: DiscordEntry) {
    if (person.dm) { openDm(person.dm, true); return; }
    if (!person.messageable || !/^\d{16,20}$/.test(person.id)) return;
    setOpening(person.id);
  }
  async function act(action: "send" | "call", text?: string) {
    if (busy || !target?.channel || !convKey) return;
    setBusy(true);
    const key = convKey, { guild, channel } = target, answering = replying;
    if (action === "send" && text) setPending((list) => [...list, { key, text, at: Date.now() }]);
    try {
      if (action === "send" && text) {
        setReplyTo(null);
        setAround(null);
        const sent = await discordApi<DiscordMessage>("send", { guild, channel, text, message: answering?.id });
        updateDiscordCache<DiscordMessages>(keys.messages(guild, channel), (current) => current && !current.messages.some((entry) => entry.id === sent.id)
          ? { ...current, messages: [...current.messages, sent] } : current);
        setPending((list) => list.filter((entry) => entry.key !== key || entry.text !== text));
        reloadDiscord(keys.messages(guild, channel));
      } else {
        if (guild) return;
        api.log("info", "discord call: outgoing requested");
        if (!await discordApi<boolean>("call-start", { channel })) throw new DiscordApiFailure("failed");
        api.log("info", "discord call: outgoing confirmed");
        voiceListeners.forEach(listener => listener());
        void refreshDiscordState(false);
      }
    } catch (error) {
      if (action === "send") {
        setPending((list) => list.filter((entry) => entry.key !== key || entry.text !== text));
        if (answering) setReplyTo({ key, message: answering });
        toast(t(discordErrorText(discordErrorCode(error))), "warn");
      } else {
        const reason = discordErrorCode(error);
        api.log("warn", `discord call: outgoing failed reason=${reason}`);
        toast(t(reason === "login" ? "Sign in to Discord again to start calls."
          : reason === "failed" ? "Discord did not start the call" : discordErrorText(reason)), "warn");
      }
    } finally { setBusy(false); }
  }
  function write(initial = "") {
    const name = section === "servers" ? "#" + (currentChannel()?.name ?? "") : "@" + (dms.find((entry) => entry.id === dmId)?.name ?? "");
    setPrompt({ title: t("Write a message"), hint: conversation?.replying ?? name, initial, multiline: true,
      done: (value) => { focusLater("chat", "compose"); if (value.trim()) void act("send", value.trim()); },
      cancel: () => focusLater("chat", "compose") });
  }
  /** Reacts with an emoji, or takes Aster's reaction back; the chip changes at once. `emoji` is the API's key:
      the character, or `name:id` for a server emoji. */
  async function react(messageId: string, emoji: string) {
    if (!target?.channel || !convKey) return;
    const { guild, channel } = target;
    const key = keys.messages(guild, channel) + (aroundId ? "|around:" + aroundId : "");
    const entry = conversation?.messages.find((item) => item.id === messageId);
    const existing = entry?.reactions?.find((reaction) => (reaction.key ?? reaction.emoji) === emoji);
    const remove = !!existing?.me;
    const change = (list: DiscordMessages | undefined) => list && { ...list, messages: list.messages.map((item) => {
      if (item.id !== messageId) return item;
      const reactions = [...(item.reactions ?? [])];
      const at = reactions.findIndex((reaction) => (reaction.key ?? reaction.emoji) === emoji);
      if (at < 0) reactions.push({ emoji, key: emoji, count: 1, me: true });
      else reactions[at] = { ...reactions[at], count: reactions[at].count + (remove ? -1 : 1), me: !remove || undefined };
      return { ...item, reactions: reactions.filter((reaction) => reaction.count > 0) };
    }) };
    updateDiscordCache<DiscordMessages>(key, change);
    if (sheetState) closeMenu();
    try { await discordApi(remove ? "unreact" : "react", { guild, channel, message: messageId, value: emoji }); }
    catch (error) { toast(t(discordErrorText(discordErrorCode(error))), "warn"); }
    reloadDiscord(key);
  }
  function closeMenu() {
    const current = sheetState;
    setSheet(null);
    if (!current) return;
    if (current.kind === "friend") focusLater("list", "friend:" + current.id);
    else if (current.kind === "gif") {
      focusLater("chat", "gif");
      if (target?.channel) void discordInvoke("discord_conversation", { action: "close-panels", channel: target.channel, guild: target.guild }).catch(() => undefined);
    }
    else if (current.kind === "add") focusLater("chat", "add-friends");
    else if (current.id) focusLater("chat", (current.kind === "react" ? "react-add:" : "msg:") + current.id);
    else focusLater("chat", current.kind === "notify" ? "notify" : "emoji");
  }
  function answer(messageEntry: DiscordMessage) {
    if (!convKey) return;
    const key = convKey;
    setSheet(null);
    setReplyTo({ key, message: messageEntry });
    setPrompt({ title: t("Reply"), hint: t("Replying to {name}", { name: messageEntry.author }), initial: "", multiline: true,
      done: (value) => { focusLater("chat", "compose"); if (value.trim()) void act("send", value.trim()); else cancelReply(); },
      cancel: () => { cancelReply(); focusLater("chat", "msg:" + messageEntry.id); } });
  }
  function cancelReply() { setReplyTo(null); }

  /** Pinned messages or threads, in place of the messages; pressing again closes them. */
  function showSide(kind: "pins" | "threads" | "profile") {
    if (!target?.channel || !convKey) return;
    if (sideShown?.kind === kind && !(kind === "threads" && forum)) { setSideOf(null); focusLater("chat", kind); return; }
    setSideOf({ key: convKey, kind });
    focusLater("chat", kind);
  }
  /** Discord's search in this conversation: the words in Aster's keyboard, the results in place of the messages. */
  function search() {
    if (!target?.channel || !convKey) return;
    const key = convKey;
    if (sideShown?.kind === "search") { setSideOf(null); focusLater("chat", "search"); return; }
    const where = section === "servers" ? "#" + (currentChannel()?.name ?? "") : "@" + (dms.find((entry) => entry.id === dmId)?.name ?? "");
    setPrompt({ title: t("Search messages"), hint: where, initial: "",
      done: (value) => {
        const query = value.trim().slice(0, 100);
        if (query) setSideOf({ key, kind: "search", query });
        focusLater("chat", "search");
      },
      cancel: () => focusLater("chat", "search") });
  }
  const profile = () => showSide("profile");
  /** Discord's GIF picker: its trending pictures in a sheet over the composer. */
  async function gifs() {
    if (!target?.channel || !convKey) return;
    const { channel, guild } = target, key = convKey;
    setSheet({ kind: "gif", key, gifs: null });
    focusLater("menu");
    const list = await discordSteps<{ id: string; src: string }[]>("discord_conversation", { action: "gifs", channel, guild }, 14);
    setSheet((current) => current?.kind === "gif" && current.key === key ? { ...current, gifs: Array.isArray(list) ? list : [] } : current);
    focusLater("menu");
  }
  async function sendGif(id: string) {
    if (!target?.channel) return;
    setSheet(null);
    focusLater("chat", "gif");
    const done = await discordSteps<boolean>("discord_conversation", { action: "gif-send", channel: target.channel, guild: target.guild, emoji: id });
    toast(t(done === true ? "GIF sent" : "Discord did not send the GIF"), done === true ? "good" : "warn", done === true ? "discord" : "system");
  }
  /** Adds a friend to this direct message, through Discord's «Add friends to DM» popout. */
  async function addToDm(person: DiscordEntry) {
    if (!target?.channel || target.guild) return;
    setSheet(null);
    focusLater("chat", "add-friends");
    const done = await discordSteps<boolean>("discord_conversation", { action: "add-to-dm", channel: target.channel, guild: null, text: person.name.slice(0, 100) }, 12);
    toast(t(done === true ? "{name} added to the conversation" : "Could not add {name} to the conversation", { name: person.name }), done === true ? "good" : "warn", done === true ? "discord" : "system");
  }
  /** A search result or a pinned message: back to the chat, on that message; an older one loads with the messages around it. */
  function jump(id: string) {
    if (!target?.channel || !convKey) return;
    const key = convKey;
    if (!forum) setSideOf(null);
    if (conversation?.messages.some((entry) => entry.id === id)) { focusLater("chat", "msg:" + id); return; }
    setAround({ key, id });
    setJumpTo({ key, id, since: Date.now() });
  }
  /** One action on a message through Discord's API (pin, delete, edit). */
  async function messageAction(action: "pin" | "unpin" | "delete" | "edit", id: string, text?: string) {
    if (!target?.channel) return;
    const { guild, channel } = target;
    setSheet(null);
    focusLater("chat", action === "delete" ? "compose" : "msg:" + id);
    try {
      await discordApi(action, { guild, channel, message: id, text });
      const key = keys.messages(guild, channel) + (aroundId ? "|around:" + aroundId : "");
      updateDiscordCache<DiscordMessages>(key, (current) => current && { ...current, messages: action === "delete" ? current.messages.filter((entry) => entry.id !== id)
        : current.messages.map((entry) => entry.id !== id ? entry : action === "edit" ? { ...entry, text: text ?? entry.text, edited: new Date().toISOString() }
          : action === "pin" || action === "unpin" ? { ...entry, pinned: action === "pin" || undefined } : entry) });
      reloadDiscord(key);
      reloadDiscord(keys.pins(guild, channel));
      toast(t(action === "pin" ? "Message pinned" : action === "unpin" ? "Message unpinned" : action === "delete" ? "Message deleted" : "Message edited"), "good", "discord");
    } catch (error) { toast(t(discordErrorText(discordErrorCode(error))), "warn"); }
  }
  function notifications() {
    if (!target?.channel || !target.guild || !convKey) return;
    setSheet({ kind: "notify", key: convKey });
    focusLater("menu");
  }
  async function copyText(text: string) {
    try { await navigator.clipboard.writeText(text); toast(t("Text copied"), "good"); }
    catch {
      const area = Object.assign(document.createElement("textarea"), { value: text });
      document.body.append(area); area.select();
      const copied = document.execCommand("copy");
      area.remove();
      toast(t(copied ? "Text copied" : "Could not copy the text"), copied ? "good" : "warn");
    }
  }
  /** The sheet open now, built from its kind. */
  function sheetFor(current: SheetState | null): Sheet | undefined {
    if (!current) return undefined;
    if (current.kind === "friend") {
      const person = [...everyFriend, ...people].find((entry) => entry.id === current.id);
      if (!person) return undefined;
      const reach = () => { setSheet(null); if (person.dm) setAfterOpen(person.dm); void message(person); };
      return { title: person.name, rows: [
        { key: "write", label: t("Send a message"), icon: "message", run: () => { setSheet(null); void message(person); } },
        { key: "call", label: t("Start voice call"), icon: "phone", run: reach },
      ] };
    }
    if (current.kind === "notify") {
      const settings = notifyRead.data;
      const set = (value: string, done: string) => {
        if (!target?.guild || !target.channel || !notifyKey) return;
        const { guild, channel } = target, key = notifyKey;
        setSheet(null); focusLater("chat", "notify");
        updateDiscordCache<DiscordNotify>(key, (old) => old && (value === "mute" || value === "unmute" ? { ...old, muted: value === "mute" } : { ...old, level: value === "3" ? null : Number(value) }));
        void discordApi("notify-set", { guild, channel, value }).then(() => toast(t(done), "good", "discord"))
          .catch((error) => { reloadDiscord(key); toast(t(discordErrorText(discordErrorCode(error))), "warn"); });
      };
      const server = settings?.guildLevel != null ? t(NOTIFY_LEVELS[settings.guildLevel] ?? "All messages") : undefined;
      const levels = NOTIFY_LEVELS.map((label, level) => ({ key: "notify:" + level, label: t(label), icon: (["bell", "at", "close"] as const)[level],
        detail: t(["Every new message in this channel notifies you.", "Only messages that mention you, @everyone or one of your roles notify you.",
          "Messages in this channel never notify you."][level]), checked: settings?.level === level, run: () => set(String(level), "Notifications changed") }));
      return { title: t("Notification settings"), quote: currentChannel() ? "#" + currentChannel()!.name : undefined,
        loading: !settings && !notifyRead.error, error: !settings && notifyRead.error ? discordErrorText(notifyRead.error) : undefined, onRetry: notifyRead.retry,
        rows: settings ? [
          { key: "notify:default", label: t("Use server default"), icon: "settings" as const, checked: settings.level === null,
            detail: server ? t("Follows the server setting: {level}", { level: server }) : t("Follows the server setting."), run: () => set("3", "Notifications changed") },
          ...levels,
          { key: "notify:mute", label: t(settings.muted ? "Unmute channel" : "Mute channel"), icon: "bell-off" as const, checked: settings.muted,
            detail: t("A muted channel never notifies you and does not show as unread."), run: () => set(settings.muted ? "unmute" : "mute", settings.muted ? "Channel unmuted" : "Channel muted") },
        ] : [] };
    }
    if (current.kind === "gif") return { title: "GIF", rows: [], gifs: current.gifs ?? null, onGif: (id) => void sendGif(id) };
    if (current.kind === "add") {
      const here = dms.find((entry) => entry.id === dmId)?.name;
      const friends = everyFriend.filter((person) => person.name !== here && !person.bot);
      return { title: t("Add friends to DM"), rows: friends.map((person) => ({ key: "add:" + person.id, label: person.name, icon: "user-add" as const,
        detail: activityOf(person), face: { name: person.name, src: person.avatar, status: presenceOf(person) }, hint: "Add", run: () => void addToDm(person) })) };
    }
    if (current.kind === "compose") return { title: t("Emoji"), emoji: (emoji) => { setSheet(null); write(emoji + " "); }, rows: [] };
    const entry = conversation?.messages.find((item) => item.id === current.id);
    if (!entry) return undefined;
    const emoji = (char: string) => void react(entry.id, char);
    if (current.kind === "react") return { title: t("Add reaction"), quote: discordPlainText(entry.text, entry.refs), emoji, rows: [] };
    const canSend = !!conversation?.canSend;
    const rows: Sheet["rows"] = [];
    if (canSend && !entry.system) rows.push({ key: "reply", label: t("Reply"), icon: "reply", run: () => void answer(entry) });
    if (target?.guild && target.channel && entry.authorId && !entry.system) {
      const { guild, channel } = target, id = entry.authorId;
      rows.push({ key: "profile", label: t("View profile"), icon: "user", run: () => {
        if (!root.current) return;
        const host = root.current.closest<HTMLElement>(".app") ?? root.current.ownerDocument.body;
        setSheet(null);
        setAuthor({ host, guild, channel, message: entry.id, account: state?.accountId, id, name: entry.author, avatar: entry.avatar });
      } });
    }
    if (entry.text) rows.push({ key: "copy", label: t("Copy text"), icon: "copy", run: () => { closeMenu(); void copyText(discordPlainText(entry.text, entry.refs)); } });
    if (entry.mine && !entry.system) rows.push({ key: "edit", label: t("Edit message"), icon: "edit", run: () => {
      setSheet(null);
      setPrompt({ title: t("Edit message"), hint: "", initial: entry.text, multiline: true,
        done: (value) => { if (value.trim() && value.trim() !== entry.text) void messageAction("edit", entry.id, value.trim()); else focusLater("chat", "msg:" + entry.id); },
        cancel: () => focusLater("chat", "msg:" + entry.id) });
    } });
    rows.push({ key: "pin", label: t(entry.pinned ? "Unpin message" : "Pin message"), icon: "pins", run: () => void messageAction(entry.pinned ? "unpin" : "pin", entry.id) });
    if (entry.mine && !entry.system) rows.push({ key: "delete", label: t(current.armed ? "Press again to delete" : "Delete message"), icon: "trash", danger: true,
      run: () => { if (current.armed) void messageAction("delete", entry.id); else setSheet({ ...current, armed: true }); } });
    return { title: entry.author || t("Message"), quote: entry.text ? discordPlainText(entry.text, entry.refs) : t("Image"), emoji: canSend ? emoji : undefined, rows };
  }
  function voice(id: VoiceControl) {
    if (!state) return;
    if (id === "leave") plan.current = { col: focusInfo.col ?? "first" };
    void discordVoice(id);
  }
  async function join(guild: string, entry: DiscordEntry) {
    if (busy) return;
    if (entry.locked) { toast(t("You can’t join this voice channel"), "warn"); return; }
    if (entry.limit && (entry.voiceUsers?.length ?? entry.users?.length ?? 0) >= entry.limit) { toast(t("This voice channel is full"), "warn"); return; }
    setBusy(true);
    setJoining(entry.id);
    try { await joinDiscordVoice(guild, entry.id); }
    finally {
      reloadDiscord(keys.channels(guild));
      setJoining(undefined);
      setBusy(false);
    }
  }
  async function signIn() {
    if (signingIn) return;
    setSigningIn(true);
    try { await openDiscordWeb(); } finally { setSigningIn(false); }
  }
  /** The open server's channels: read for that server only, never another one's. */
  function channelList() { return listHere; }
  function currentChannel() {
    return channelHere ?? (guildId && threadBy[guildId]?.id === channelId ? threadBy[guildId] : undefined);
  }

  function openMessageMenu(item: HTMLElement) {
    const id = item.dataset.dcMessage;
    if (!convKey || !id || !item.hasAttribute("data-dc-item")) return;
    setSheet({ kind: "message", key: convKey, id });
    focusLater("menu");
  }

  function onMessageContextMenu(event: React.MouseEvent) {
    if (!active || writing || viewing || visibleAuthor) return;
    const item = (event.target as Element).closest<HTMLElement>(".dc-msg[data-dc-message]");
    if (!item && menu?.kind !== "message") return;
    event.preventDefault();
    event.stopPropagation();
    // The second click can land on the newly opened sheet or a different row.
    if (menu?.kind === "message") closeMenu();
    else if (item) openMessageMenu(item);
  }

  // ---- Pad ----
  const inCall = !!state?.inCall;
  const shoulder = embedded ? ["lt", "rt"] as const : ["lb", "rb"] as const;
  useInput((action: Action) => {
    if (viewing) {
      if (action === "b") return closePicture();
      if (action === "left" || action === "right") {
        const index = viewing.index + (action === "left" ? -1 : 1);
        if (!pictures[index]) return "edge";
        setPicture({ ...viewing, index });
        return;
      }
      return action === "home" || action === "view" ? false : "silent";
    }
    // An open list of choices takes the pad until it closes.
    const dropdown = dropdownRef.current;
    if (dropdown?.open) {
      if (action === "up" || action === "down") { dropdown.move(action === "up" ? -1 : 1); return; }
      if (action === "a") { dropdown.choose(); return "silent"; }
      if (action === "b") { dropdown.close(); return "silent"; }
      return "silent";
    }
    if (!login && !menu && (action === shoulder[0] || action === shoulder[1])) {
      const at = SECTIONS.findIndex((entry) => entry.id === section);
      changeSection(SECTIONS[(at + (action === shoulder[0] ? -1 : 1) + SECTIONS.length) % SECTIONS.length].id);
      return;
    }
    if (action === "menu" && !menu) {
      const focused = document.activeElement instanceof HTMLElement ? document.activeElement.closest<HTMLElement>("[data-dc-friend]") : null;
      if (focused) { setSheet({ kind: "friend", key: "friends", id: focused.dataset.dcFriend! }); focusLater("menu"); return; }
      const messageItem = document.activeElement instanceof HTMLElement ? document.activeElement.closest<HTMLElement>(".dc-msg[data-dc-message]") : null;
      if (messageItem && convKey) return openMessageMenu(messageItem);
    }
    const current = document.activeElement instanceof HTMLElement && root.current?.contains(document.activeElement)
      ? document.activeElement.closest<HTMLElement>("[data-dc-item]") : null;
    if (!current) {
      // Focus was elsewhere (a click outside, a row that went away): come back first.
      if (action === "b") { if (embedded) { embedded.onExit(); return; } return false; }
      plan.current = { col: focusInfo.col ?? "first" };
      applyPlan();
      return action === "a" || action === "up" || action === "down" || action === "left" || action === "right" ? "silent" : false;
    }
    if (action === "x" && current.dataset.dcMessage && !menu && picturesOf(current.dataset.dcMessage).length) {
      return showPicture(current.dataset.dcMessage);
    }
    if (action === "a") {
      if (current.matches(".dc-msg[data-dc-message]") && convKey) return openMessageMenu(current);
      if (current instanceof HTMLButtonElement) { current.click(); return; }
      return "silent";
    }
    if (action === "b") { if (back(current)) return; if (embedded) { embedded.onExit(); return; } return false; }
    // Moving on drops a landing still waiting for its list, so the focus is not pulled away later.
    if (action === "up" || action === "down" || action === "left" || action === "right") { plan.current = null; return move(current, action); }
    return false;
  }, priority, active && !writing && !visibleAuthor);

  const hints: Hint[] = [];
  if (focusInfo.hint && !login) hints.push(["a", focusInfo.hint]);
  if (!menu && !login && picturesOf(focusInfo.message).length) hints.push(["x", "Enlarge image"]);
  if (login) hints.push(["a", "Sign in"]);
  if (focusInfo.adjust) hints.push(["dpad", "Adjust"]);
  if (focusInfo.menu && !focusInfo.modal) hints.push(["menu", "More actions"]);
  if (!login && !focusInfo.modal) hints.push([[...shoulder], "Tabs"]);
  if (!login && (focusInfo.index > 0 || focusInfo.voice || focusInfo.modal || embedded)) hints.push(["b", focusInfo.modal ? "Close" : "Back"]);
  useHints(viewing ? pictures.length > 1 ? [["dpadx", "Browse"], ["b", "Close"]] : [["b", "Close"]] : hints, priority, active && !writing && !visibleAuthor);

  // ---- Pages ----
  // Discord's corner: the call (when there is one) above the player's own panel, under the first column.
  const voicePanel = (owner: string, index: number) => <div className="dc-dock">
    {state && inCall && state.controls.length > 0 && <VoicePanel state={state} owner={owner} index={index} faces={faces} onVoice={voice} />}
    {state && <UserPanel state={state} owner={owner} index={index} onVoice={voice} />}
  </div>;
  const chatProps = {
    error: messagesRead.error ? discordErrorText(messagesRead.error) : undefined, busy, pending: pending.filter((entry) => entry.key === convKey), inCall, viewport: chatView,
    context: !!aroundId, onPresent: () => { setAround(null); focusLater("chat", "compose"); }, onSideRetry: sideRetry,
    side: sideShown, menuFor, conversation, sheet: sheetHere && sheetHere.kind !== "friend" ? sheetFor(sheetHere) : undefined,
    onCall: () => void act("call"), onWrite: () => write(), onReply: (text: string) => void act("send", text), onRetry: messagesRead.retry,
    onPins: () => void showSide("pins"), onThreads: () => void showSide("threads"), onNotify: () => void notifications(),
    onOpenThread: (id: string, name: string) => { if (!guildId) return; setThreadBy((all) => ({ ...all, [guildId]: { id, name, kind: "text" } }));
      setChannelBy((all) => ({ ...all, [guildId]: id })); setSideOf(null); focusLater("chat", "compose"); },
    onImage: showPicture,
    onReact: (id: string, emoji: string) => void react(id, emoji),
    onAddReaction: (id: string) => { if (convKey) { setSheet({ kind: "react", key: convKey, id }); focusLater("menu"); } },
    onEmoji: () => { if (convKey) { setSheet({ kind: "compose", key: convKey }); focusLater("menu"); } },
    onWave: (entry: DiscordMessage) => { if (!target?.channel) return;
      void discordInvoke<boolean>("discord_conversation", { action: "wave", channel: target.channel, guild: target.guild, message: entry.id })
        .then((done) => toast(t(done ? "You waved" : "Discord did not send the wave"), done ? "good" : "warn", done ? "discord" : "system")).catch(() => undefined); },
    onCancelReply: cancelReply,
    onSearch: () => search(), onProfile: () => void profile(), onGifs: () => void gifs(), onJump: (id: string) => void jump(id),
    onAddFriends: () => { if (convKey) { setSheet({ kind: "add", key: convKey }); focusLater("menu"); } },
  };

  function dmsPage() {
    const current = dms.find((entry) => entry.id === dmId);
    const link = state?.friends.find((entry) => entry.id === dmId) ?? pins.find((entry) => entry.id === dmId);
    return <>
      <section className="dc-col dc-list-col" data-dc-col="list" data-dc-index={0} aria-label={t("Direct messages")}>
        <h2 className="dc-col-label">{t("Direct messages")}</h2>
        <SetupScroll label={t("Direct messages")} frameClassName="is-panel-list dc-scroll-frame" className="dc-scroll">
          {!state ? <SkeletonRows count={9} /> : dms.length ? dms.map((entry) => {
            const selected = entry.id === dmId;
            return <button key={entry.id} type="button" className={"dc-row dc-dm" + (entry.unread ? " is-unread" : "")} aria-current={selected || undefined}
              data-dc-item data-dc-key={"dm:" + entry.id} data-dc-hint="Open chat"
              onClick={() => openDm(entry.id, true)}>
              <Avatar name={entry.name} src={entry.avatar} status={presenceOf(entry)} badge={entry.unread} />
              <span className="dc-row-copy"><strong>{entry.name}</strong></span>
              {entry.pinned && <span className="dc-row-mark" title={t("Pinned conversation")}><Icon name="pin" /></span>}
            </button>;
          }) : <AsterState kind="empty" compact title={t("No conversations")} />}
        </SetupScroll>
      </section>
      {voicePanel("list", 0)}
      <section className="dc-col dc-chat" data-dc-col="chat" data-dc-index={1} aria-label={current?.name ?? t("Direct messages")}>
        {current || (dmId && conversation) ? <Chat {...chatProps} title={current?.name ?? ""} avatar={current?.avatar} status={presenceOf(current ?? {})}
          pinned={!!current?.pinned} canPin={!!link} onPin={() => { if (link) void pinDiscordFriend(link, state?.accountId); }} />
          : !state ? <><header className="dc-chat-head"><Bone round className="dc-bone-avatar is-lg" /><Bone className="dc-bone-line is-title" /></header><ChatSkeleton /></>
          : <div className="dc-chat-state"><AsterState kind="empty" title={t("No conversations")} /></div>}
      </section>
    </>;
  }

  function friendsPage() {
    const activeNow = friendsOnline.filter((person) => activityOf(person));
    const friendRow = (person: DiscordEntry, online: boolean) => {
      const can = !!person.dm || !!person.messageable;
      return <button key={person.id} type="button" className={"dc-row dc-friend" + (online ? "" : " is-offline")} data-dc-item data-dc-key={"friend:" + person.id}
        data-dc-friend={person.id} data-dc-menu="" data-dc-hint={can ? "Message" : undefined} aria-disabled={!can} onClick={() => void message(person)}>
        <Avatar name={person.name} src={person.avatar} status={online ? presenceOf(person) ?? "online" : "offline"} />
        <span className="dc-row-copy"><strong>{person.name}</strong>{(discordGameLine(person)?.text ?? activityOf(person)) && <small>{discordGameLine(person)?.text ?? activityOf(person)}</small>}</span>
        {can && <span className="dc-round" aria-hidden="true">{opening === person.id ? <AsterLoader variant="inline" decorative /> : <Icon name="message" />}</span>}
      </button>;
    };
    const known = everyFriend.length > 0;
    return <>
      <section className="dc-col dc-friends-col" data-dc-col="list" data-dc-index={0} aria-label={t("Friends")}>
        <SetupScroll label={t("Friends")} frameClassName="is-panel-list dc-scroll-frame" className="dc-scroll">
          {!known && !state?.friendsAllComplete ? <><Bone className="dc-bone-line is-group" /><SkeletonRows count={7} /></>
            : !known ? <AsterState kind="empty" compact title={t("No friends visible")} />
            : <>
              <div className="dc-friend-group" role="group" aria-label={t("Online")}>
                <h3 className="dc-group-label">{t("{tab} — {count}", { tab: t("Online"), count: friendsOnline.length })}</h3>
                {friendsOnline.length ? friendsOnline.map((person) => friendRow(person, true))
                  : <p className="dc-friend-none">{t("Nobody online")}</p>}
              </div>
              {!!friendsOffline.length && <div className="dc-friend-group is-rest" role="group" aria-label={t("Offline")}>
                <div className="dc-friend-divider" role="separator" />
                <h3 className="dc-group-label">{t("{tab} — {count}", { tab: t("Offline"), count: friendsOffline.length })}</h3>
                {friendsOffline.map((person) => friendRow(person, false))}
              </div>}
            </>}
        </SetupScroll>
        {sheetHere?.kind === "friend" && sheetFor(sheetHere) && <ActionSheet sheet={sheetFor(sheetHere)!} />}
      </section>
      {voicePanel("list", 0)}
      <section className="dc-col dc-active-col" data-dc-col="active" data-dc-index={1} aria-label={t("Active now")}>
        <h2 className="dc-col-title">{t("Active now")}</h2>
        <SetupScroll label={t("Active now")} frameClassName="is-panel-list dc-scroll-frame" className="dc-scroll">
          {!state ? <div className="dc-cards"><SkeletonRows count={3} /></div> : activeNow.length ? <div className="dc-cards">{activeNow.map((person) =>
            <button key={person.id} type="button" className="dc-card" data-dc-item data-dc-key={"active:" + person.id}
              data-dc-hint={person.dm || person.messageable ? "Message" : undefined} onClick={() => void message(person)}>
              <span className="dc-card-who"><Avatar name={person.name} src={person.avatar} status={presenceOf(person) ?? "online"} />
                <span className="dc-row-copy"><strong>{person.name}</strong></span></span>
              <span className="dc-card-activity"><span className="dc-card-art">{discordGameLine(person)?.icon
                ? <img src={discordGameLine(person)!.icon} alt="" decoding="async" referrerPolicy="no-referrer" onError={e => { e.currentTarget.hidden = true; }} />
                : <Icon name="gamepad" />}</span><span>{discordGameLine(person)?.text ?? activityOf(person)}</span></span>
            </button>)}</div>
            : <div className="dc-quiet"><AsterState kind="empty" compact title={t("It’s quiet for now…")}
              body={t("When a friend starts an activity, like playing a game or hanging out in voice, it shows here.")} /></div>}
        </SetupScroll>
      </section>
    </>;
  }

  function serversPage() {
    const guild = guilds.find((entry) => entry.id === guildId);
    const list = channelList();
    const channel = currentChannel();
    const here = (entry: DiscordEntry) => inCall && (voiceNow?.channelId ? voiceNow.channelId === entry.id
      : state?.voiceChannel === entry.name || !!state?.voiceChannel?.startsWith(entry.name + " / "));
    // Channels under their categories, in Discord's order; without categories, text and voice apart.
    const categorised = !!list?.some((entry) => entry.category);
    const groups: { id: string; name: string; entries: DiscordEntry[] }[] = [];
    for (const entry of list ?? []) {
      const id = categorised ? entry.categoryId ?? entry.category ?? "" : isVoiceKind(entry.kind) ? "voice" : "text";
      const name = categorised ? entry.category ?? "" : isVoiceKind(entry.kind) ? t("Voice channels") : t("Text channels");
      const last = groups[groups.length - 1];
      if (last && last.id === id) last.entries.push(entry); else groups.push({ id, name, entries: [entry] });
    }
    // Servers in a folder sit together, as in Discord.
    const bar: { folder?: string; entries: DiscordEntry[] }[] = [];
    for (const entry of guilds) {
      const last = bar[bar.length - 1];
      if (entry.folder && last?.folder === entry.folder) last.entries.push(entry); else bar.push({ folder: entry.folder, entries: [entry] });
    }
    const events = eventsRead.data;
    const eventsCount = events?.length || (state?.guildId === guildId ? state?.guildEvents?.count : undefined);
    const eventsShown = eventsOf !== null && eventsOf === guildId;
    const guildButton = (entry: DiscordEntry) => {
      const selected = entry.id === guildId;
      return <button key={entry.id} type="button" className={"dc-guild" + (entry.hasUnread ? " is-unread" : "")} aria-current={selected || undefined} aria-label={entry.name}
        data-dc-item data-dc-key={"guild:" + entry.id} data-dc-hint="Open"
        onClick={() => { setGuildId(entry.id); focusLater("channels"); }}>
        <span className="dc-guild-pill" aria-hidden="true" />
        <Avatar name={entry.name} src={entry.avatar} size="lg" square badge={entry.mentions} />
      </button>;
    };
    const kindIcon = (entry: DiscordEntry): IconName | null => entry.kind === "announcement" ? "megaphone" : entry.kind === "forum" ? "forum" : entry.kind === "media" ? "image"
      : entry.kind === "stage" ? "stage" : entry.kind === "voice" ? "speaker" : null;
    const voiceRow = (user: DiscordVoiceUser) => <li key={user.id} className={user.speaking ? "is-speaking" : undefined}>
      <span className="dc-voice-face"><Avatar name={user.name} src={user.avatar ?? faces.get(user.name)} size="sm" /></span>
      <span className="dc-voice-name">{user.name}</span>
      <span className="dc-voice-flags">
        {user.streaming && <span className="dc-live">{t("LIVE")}</span>}
        {user.video && <Icon name="video" />}
        {user.muted && !user.deafened && <span title={t("Muted")}><Icon name="mic-off" /></span>}
        {user.deafened && <span title={t("Deafened")}><Icon name="headphones-off" /></span>}
      </span>
    </li>;
    return <>
      <nav className="dc-col dc-guilds" data-dc-col="guilds" data-dc-index={0} aria-label={t("Servers")}>
        <SetupScroll label={t("Servers")} frameClassName="is-panel-list dc-scroll-frame" className="dc-scroll dc-guild-scroll">
          {!guilds.length && guildsRead.error ? <span className="dc-guild-retry"><button type="button" className="dc-tool" data-dc-item data-dc-key="guilds-retry"
            data-dc-hint="Try again" aria-label={t(discordErrorText(guildsRead.error))} onClick={guildsRead.retry}><Icon name="arrow" /></button></span>
            : !state && !guilds.length ? Array.from({ length: 6 }, (_, index) => <Bone key={index} className="dc-guild-bone" />)
            : bar.map((group, index) => group.folder ? <div key={"folder:" + index} className="dc-guild-folder" role="group" aria-label={group.folder}>
              <span className="dc-guild-folder-mark" title={group.folder}><Icon name="folder" /></span>{group.entries.map(guildButton)}</div>
              : group.entries.map(guildButton))}
        </SetupScroll>
      </nav>
      <section className="dc-col dc-channels" data-dc-col="channels" data-dc-index={1} aria-label={guild?.name ?? t("Servers")}>
        <h2 className="dc-col-title dc-server-name">{guild?.name ?? (state ? "" : <Bone className="dc-bone-line is-title" />)}</h2>
        <SetupScroll key={guildId ?? "none"} label={guild?.name ?? t("Servers")} frameClassName="is-panel-list dc-scroll-frame" className="dc-scroll dc-channel-scroll">
          {!!eventsCount && <button type="button" className="dc-channel dc-channel-events" aria-current={eventsShown || undefined}
            data-dc-item data-dc-key="events" data-dc-hint="Open" onClick={() => { if (guildId) { setEventsOf(guildId); focusLater("chat"); } }}>
            <span className="dc-channel-icon"><Icon name="calendar" /></span><span className="dc-channel-name">{t("Events")}</span>
            <span className="dc-mention is-quiet">{eventsCount}</span>
          </button>}
          {!list ? channelsRead.error ? <div className="dc-chat-state"><AsterState kind="error" compact title={t(discordErrorText(channelsRead.error))}
              actions={<SetupAction compact data-dc-item data-dc-key="channels-retry" data-dc-entry="" data-dc-hint="Try again" onClick={channelsRead.retry}>{t("Try again")}</SetupAction>} /></div>
            : <><Bone className="dc-bone-line is-group" /><SkeletonRows count={4} lines={1} square /><Bone className="dc-bone-line is-group" /><SkeletonRows count={3} lines={1} square /></>
            : !list.length ? <AsterState kind="empty" compact title={t("No channels")} /> : groups.map((group) =>
            <div key={group.id} className="dc-group" role="group" aria-label={group.name || guild?.name}>
              {group.name && <h3 className="dc-group-label">{group.name}</h3>}
              {group.entries.map((entry) => {
                const icon = kindIcon(entry);
                if (!isVoiceKind(entry.kind)) {
                  const selected = entry.id === channelId;
                  const open = () => { if (guildId) setChannelBy((all) => ({ ...all, [guildId]: entry.id }));
                    setEventsOf(null); focusLater("chat", entry.kind === "forum" || entry.kind === "media" ? undefined : "compose"); };
                  return <button key={entry.id} type="button" className={"dc-channel" + (entry.hasUnread || entry.mentions ? " is-unread" : "")} aria-current={selected || undefined}
                    data-dc-item data-dc-key={"ch:" + entry.id} data-dc-hint={entry.kind === "forum" || entry.kind === "media" ? "Open posts" : "Open chat"}
                    onClick={open}>
                    {icon ? <span className="dc-channel-icon"><Icon name={icon} /></span> : <span className="dc-hash" aria-hidden="true">#</span>}
                    <span className="dc-channel-name">{entry.name}</span>
                    {!!entry.mentions && <span className="dc-mention" aria-label={t("{count} mentions", { count: entry.mentions })}>{entry.mentions}</span>}
                  </button>;
                }
                const inside = here(entry);
                const people = entry.voiceUsers ?? (entry.users ?? []).map((name, at) => ({ id: name + at, name, avatar: entry.userAvatars?.[at] ?? undefined }));
                const full = !inside && !!entry.limit && people.length >= entry.limit;
                const blocked = !inside && (!!entry.locked || full);
                return <div key={entry.id} className={"dc-voice-channel" + (inside ? " is-here" : "") + (blocked ? " is-locked" : "")}>
                  <button type="button" className="dc-channel is-voice" data-dc-item data-dc-key={"ch:" + entry.id}
                    data-dc-hint={inside ? "Voice controls" : blocked ? undefined : entry.kind === "stage" ? "Join stage" : "Join voice"} aria-disabled={busy || blocked}
                    onClick={() => { if (inside) focusLater("channels", "voice:mic"); else if (guildId && !blocked) void join(guildId, entry); }}>
                    <span className="dc-channel-icon"><Icon name={icon ?? "speaker"} /></span><span className="dc-channel-name">{entry.name}</span>
                    {joining === entry.id ? <AsterLoader variant="inline" decorative /> : inside ? <span className="dc-here">{t("You are here")}</span>
                      : entry.locked ? <span className="dc-channel-lock" title={t("You can’t join this voice channel")}><Icon name="lock" /></span>
                      : entry.limit ? <span className={"dc-voice-limit" + (full ? " is-full" : "")}>{people.length}/{entry.limit}</span> : null}
                  </button>
                  {!!people.length && <ul className="dc-voice-users" aria-label={people.map((user) => user.name).join(", ")}>{people.slice(0, 10).map(voiceRow)}
                    {people.length > 10 && <li className="dc-voice-users-more">+{people.length - 10}</li>}</ul>}
                </div>;
              })}
            </div>)}
        </SetupScroll>
      </section>
      {voicePanel("channels", 1)}
      <section className="dc-col dc-chat" data-dc-col="chat" data-dc-index={2} aria-label={eventsShown ? t("Events") : channel ? "#" + channel.name : guild?.name ?? t("Servers")}>
        {eventsShown ? <>
          <header className="dc-chat-head"><span className="dc-hash is-title"><Icon name="calendar" /></span>
            <span className="dc-chat-title"><strong>{t("Events")}</strong><small>{guild?.name}</small></span></header>
          <SetupScroll label={t("Events")} frameClassName="is-panel-list dc-messages-frame" className="dc-messages dc-pins">
            {!events ? eventsRead.error ? <div className="dc-chat-state"><AsterState kind="error" compact title={t(discordErrorText(eventsRead.error))}
                actions={<SetupAction compact data-dc-item data-dc-key="events-retry" data-dc-entry="" data-dc-hint="Try again" onClick={eventsRead.retry}>{t("Try again")}</SetupAction>} /></div>
              : <div className="dc-chat-state" tabIndex={-1} data-dc-item data-dc-key="events-wait"><AsterLoader variant="block" delay={200} /></div>
              : !events.length ? <div className="dc-chat-state" tabIndex={-1} data-dc-item data-dc-key="events-empty"><AsterState kind="empty" compact title={t("No upcoming events")} /></div>
              : events.map((event) => <article key={event.id} className="dc-pin dc-event" tabIndex={-1} data-dc-item data-dc-key={"event:" + event.id}>
                <small className="dc-event-time"><Icon name="calendar" />{event.live ? t("Happening now") : event.time ? new Date(event.time).toLocaleString(locale(),
                  { weekday: "short", day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" }) : ""}{event.count ? " · " + t("{count} interested", { count: event.count }) : ""}</small>
                <strong>{event.name}</strong>{event.detail && <span className="dc-msg-text">{event.detail}</span>}
              </article>)}
          </SetupScroll>
        </> : channel ? <Chat {...chatProps} title={channel.name} channel server={guild?.name} canPin={false} onPin={() => {}} />
          : <div className="dc-chat-state dc-server-welcome">{guild ? <>
            <Avatar name={guild.name} src={guild.avatar} size="xl" square />
            <h2>{t("Welcome to {name}", { name: guild.name })}</h2>
            <p>{t("Pick a text channel to read the chat, or join a voice channel to talk.")}</p>
            {!!list?.some((entry) => entry.users?.length) && <p className="dc-welcome-live"><span className="dc-live-dot" aria-hidden="true" />
              {t("{count} in voice now", { count: list.reduce((sum, entry) => sum + (entry.users?.length ?? 0), 0) })}</p>}
          </> : !state ? <Bone round className="dc-bone-avatar is-xl" /> : <AsterState kind="empty" title={t("No servers")} />}</div>}
      </section>
    </>;
  }

  if (login) {
    return <main ref={root} className={"aster-tab-page discord-tab is-login" + (embedded ? " is-embedded" : "")} aria-label="Discord" onFocus={onFocusIn}>
      <header className="dc-page-header"><h1>Discord</h1></header>
      <div className="dc-stage is-login" data-dc-col="login" data-dc-index={0}>
        <div className="dc-login">
          <span className="dc-login-mark"><DiscordMark /></span>
          <h2>{t(connected ? "Discord session expired" : "Sign in to Discord")}</h2>
          <p>{t(connected ? "Sign in again to see your messages, friends and servers." : "Sign in to see your messages, friends and servers in Aster.")}</p>
          <SetupAction className="dc-login-button" data-dc-item data-dc-key="signin" data-dc-entry aria-busy={signingIn}
            onClick={() => void signIn()}>{signingIn && <AsterLoader variant="inline" decorative />}{t("Sign in to Discord")}</SetupAction>
        </div>
      </div>
    </main>;
  }

  const counts: Partial<Record<Section, number>> = state ? { servers: guilds.length, dms: dms.length, friends: friendsOnline.length } : {};
  const tabs = SECTIONS.map(({ id, label }) => ({ id, label: t(label), count: counts[id] }));
  return <main ref={root} className={"aster-tab-page discord-tab" + (embedded ? " is-embedded" : "")} aria-label="Discord" aria-busy={!state}
    onFocus={onFocusIn} onContextMenu={onMessageContextMenu} data-section={section} inert={!!viewing || !!visibleAuthor}>
    {embedded
      ? <FilterRibbon items={tabs} value={section} label="Discord" onSelect={changeSection} showAll />
      : <SectionRibbon active={active && !writing && !menu && !visibleAuthor && !viewing} preserveSpace={false} items={tabs} value={section} label="Discord" onSelect={changeSection} showAll />}
    <div className={"dc-stage is-" + section + (inCall ? " has-voice" : "")}>
      {section === "servers" ? serversPage() : section === "dms" ? dmsPage() : section === "friends" ? friendsPage()
        : <><DiscordSettings active={active && section === "settings"} state={state} page={settingsPage} setPage={setSettingsPage} voice={voice}
          focusLater={focusLater} dropdownRef={dropdownRef} adjustRef={adjustRef} popupHost={popupHost}
          prompt={(title, initial, done) => setPrompt({ title, hint: "", initial, done: (value) => { focusLater("pane", "custom"); done(value); }, cancel: () => focusLater("pane", "custom") })} />
          {voicePanel("nav", 0)}</>}
    </div>
    <div ref={popupHost} className="dc-popups" />
    <AnimatePresence>{visibleAuthor && <DiscordAuthorProfile key={visibleAuthor.message} target={visibleAuthor} priority={priority}
      close={closeAuthor} openDm={id => { setAuthor(null); openDm(id, true); }} />}</AnimatePresence>
    <AnimatePresence>{active && viewing && <MessagePicture host={viewing.host} src={pictures[viewing.index]}
      count={pictures.length} index={viewing.index} close={closePicture} />}</AnimatePresence>
    {prompt && <TextPrompt title={prompt.title} hint={prompt.hint} initial={prompt.initial} multiline={prompt.multiline} maxLength={prompt.multiline ? 2000 : 128}
      onDone={(value) => { const current = prompt; setPrompt(null); if (value === null) current.cancel?.(); else current.done(value); }} />}
  </main>;
}
