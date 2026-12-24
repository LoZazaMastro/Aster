import { invoke } from "@tauri-apps/api/core";
import { useIsPresent, useReducedMotion } from "motion/react";
import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore, type RefObject } from "react";
import { isLocalArt, thumbSrc } from "../artLoader";
import { Panel } from "../design";
import { t } from "../i18n";
import { navigationScrollBehavior, useInput } from "../input";
import { useSteamFriends } from "../steamFriends";
import { libraryGame, onlineFaces, type FriendView } from "../steamFriendsModel";
import { openGameDetails, openSignIn, useStore } from "../store";
import { AsterLoader } from "./AsterLoader";
import { DiscordIcon } from "./DiscordParts";
import { SourceIcon } from "./Glyph";
import { useHints } from "./Hints";
import { SetupScroll } from "./SetupScroll";
import { AwaitedPicture, Bone } from "./SpotifyArtwork";
import { TextPrompt } from "./TextPrompt";
import "./discord-parts.css";
import "./steam-friends.css";

// Tabler outlines: «phone», «phone-off», «headset», «message-2».
const icons = {
  phone: ["M5 4h4l2 5l-2.5 1.5a11 11 0 0 0 5 5l1.5 -2.5l5 2v4a2 2 0 0 1 -2 2a16 16 0 0 1 -15 -15a2 2 0 0 1 2 -2"],
  "phone-off": ["M3 21l18 -18", "M5.831 14.161a15.946 15.946 0 0 1 -2.831 -8.161a2 2 0 0 1 2 -2h4l2 5l-2.5 1.5c.108 .22 .223 .435 .345 .645m1.751 2.277c.843 .84 1.822 1.544 2.904 2.078l1.5 -2.5l5 2v4a2 2 0 0 1 -2 2a15.963 15.963 0 0 1 -10.344 -4.657"],
  headset: ["M4 14v-3a8 8 0 1 1 16 0v3", "M18 19c0 1.657 -2.686 3 -6 3", "M4 14a2 2 0 0 1 2 -2h1a2 2 0 0 1 2 2v3a2 2 0 0 1 -2 2h-1a2 2 0 0 1 -2 -2v-3", "M15 14a2 2 0 0 1 2 -2h1a2 2 0 0 1 2 2v3a2 2 0 0 1 -2 2h-1a2 2 0 0 1 -2 -2v-3"],
  "message-2": ["M8 9h8", "M8 13h6", "M9 18h-3a3 3 0 0 1 -3 -3v-8a3 3 0 0 1 3 -3h12a3 3 0 0 1 3 3v8a3 3 0 0 1 -3 3h-3l-3 3l-3 -3"],
};
function Icon({ name }: { name: keyof typeof icons }) {
  return <svg className="dc-icon" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" strokeWidth="2"
    strokeLinecap="round" strokeLinejoin="round">{icons[name].map(d => <path key={d} d={d} />)}</svg>;
}

type Leave = (action: () => void, restore?: boolean, showMain?: boolean) => void;
type History = {
  messages: { text: string; mine: boolean; timestamp: number; invite?: number }[];
  elsewhere?: boolean;
  voiceActive: boolean;
  canVoice: boolean;
  canSend: boolean;
};

// The native bridge scopes each opaque key to both accounts. Keep only the
// requested contact and the control needed to end a call across panel changes.
let requestedContact = "";
type Call = { active?: string; pending?: string; failed?: string };
let call: Call = {};
const observers = new Set<() => void>();
function subscribe(notify: () => void) {
  observers.add(notify);
  return () => { observers.delete(notify); };
}
function publish(next: Call) {
  call = next;
  observers.forEach(notify => notify());
}
function useCall() {
  return useSyncExternalStore(subscribe, () => call);
}
async function changeCall(key: string, active: boolean) {
  if (call.pending || (active ? !!call.active : key !== call.active)) return;
  publish({ active: call.active, pending: key });
  try {
    const confirmed = await invoke<boolean>("steam_chat_voice", { key, active });
    publish({ active: confirmed ? key : undefined, failed: confirmed === active ? undefined : key });
  } catch {
    publish({ active: call.active, failed: key });
  }
}

function status(person: FriendView) {
  if (person.playing) return person.title || t("In game");
  return t(({ online: "Online", idle: "Away", dnd: "Busy", offline: "Offline" })[person.status]);
}

function Person({ friend }: { friend: FriendView }) {
  const initials = Array.from(friend.name.trim()).slice(0, 2).join("").toUpperCase() || "?";
  const fallback = <span className="dc-avatar-initials">{initials}</span>;
  return <>
    <span className="dc-avatar" aria-hidden="true">
      <span className="dc-avatar-face">{friend.avatar
        ? <AwaitedPicture candidates={[friend.avatar]} fallback={fallback} /> : fallback}</span>
      <span className={"dc-presence is-" + friend.status} data-playing={friend.playing} />
    </span>
    <span className="sf-label">
      <strong dir="auto">{friend.name}</strong>
      <small dir="auto" data-playing={friend.playing} data-status={friend.status}>{status(friend)}</small>
    </span>
  </>;
}

type FriendList = ReturnType<typeof useSteamFriends>;
function ListState({ feed, preview, leave }: { feed: FriendList; preview?: boolean; leave: Leave }) {
  const { views, failed, connected, retry } = feed;
  // Only the very first read of an account waits here: later starts open on the saved list.
  // The full page draws the rows' shape, as the Discord board does; the small card a loader.
  if (connected && !failed && !views) return preview ? <AsterLoader delay={200} label={t("Loading…")} />
    : <div className="sf-people sf-bones" aria-hidden="true">{Array.from({ length: 6 }, (_, index) =>
      <span key={index} className="sf-person is-bone"><Bone round className="sf-bone-avatar" />
        <span className="sf-label"><Bone className="sf-bone-line" style={{ width: `${45 + (index * 23) % 40}%` }} />
          <Bone className="sf-bone-line is-thin" style={{ width: `${30 + (index * 31) % 35}%` }} /></span>
      </span>)}</div>;
  const label = !connected ? "Sign in to Steam to see your friends." : failed ? "Steam friends unavailable"
    : views?.length ? "Nobody online" : "No friends yet";
  return <div className="cc-widget-state sf-empty">
    <p>{t(label)}</p>
    {connected && failed && <button className="sf-action" type="button" onClick={retry}
      data-cc-widget-control={preview ? "steam-retry" : undefined} data-sf="retry">{t("Retry")}</button>}
    {!connected && <button className="sf-action" type="button" onClick={() => leave(() => openSignIn("steam"), false, true)}
      data-cc-widget-control={preview ? "steam-signin" : undefined} data-sf="signin">{t("Sign in to Steam")}</button>}
  </div>;
}

function HangUp({ preview }: { preview?: boolean }) {
  const voice = useCall();
  const key = voice.active;
  if (!key) return null;
  return <button type="button" className="sf-action sf-end" data-sf="end" aria-disabled={!!voice.pending}
    data-cc-widget-control={preview ? "steam-end" : undefined} onClick={() => void changeCall(key, false)}>
    <Icon name="phone-off" /><span>{t("Leave voice chat")}</span>
  </button>;
}

/** The friend's game behind their name: the library's own picture, else Steam's small wide capsule. */
function FriendScene({ person }: { person: FriendView }) {
  const local = useStore(s => {
    const game = person.libraryId ? s.games.find(entry => entry.id === person.libraryId && !entry.hidden) : undefined;
    return game && [...game.art.hero, ...game.art.cover].find(src => /^[A-Za-z]:[\\/]/.test(src) && isLocalArt(src));
  });
  const choices = [local && thumbSrc(local, 640),
    person.appid ? `https://cdn.cloudflare.steamstatic.com/steam/apps/${person.appid}/capsule_616x353.jpg` : undefined].filter(Boolean) as string[];
  const [at, setAt] = useState(0);
  const [loaded, setLoaded] = useState(false);
  const src = choices[at];
  return src ? <img key={src} src={src} alt="" decoding="async" referrerPolicy="no-referrer" hidden={!loaded}
    onLoad={() => setLoaded(true)} onError={() => { setLoaded(false); setAt(index => index + 1); }} /> : null;
}

// The same card as Discord's: the friend in evidence over their game, the faces, the messages.
export function SteamFriendsPreview({ active, leave, expand }: { active: boolean; leave: Leave; expand: () => void }) {
  const host = useRef<HTMLDivElement>(null);
  const feed = useSteamFriends(host);
  const voice = useCall();
  const friends = onlineFaces(feed.views ?? [], 24);
  const [picked, setPicked] = useState("");
  const face = friends.find(friend => friend.key === picked) ?? friends[0];
  const last = useRef<HTMLElement | null>(null);
  useLayoutEffect(() => {
    const node = host.current;
    if (!active || !node || !last.current || last.current.isConnected || node.ownerDocument.activeElement !== node.ownerDocument.body) return;
    (node.querySelector<HTMLElement>("button[data-cc-widget-control]") ?? node.closest<HTMLElement>("[data-widget]"))?.focus({ preventScroll: true });
    last.current = null;
  });
  const open = (friend: FriendView) => { requestedContact = friend.key; expand(); };
  const reveal = (button: HTMLButtonElement) => {
    const row = button.parentElement;
    if (!row) return;
    if (button.offsetLeft < row.scrollLeft) row.scrollLeft = button.offsetLeft;
    else if (button.offsetLeft + button.offsetWidth > row.scrollLeft + row.clientWidth) row.scrollLeft = button.offsetLeft + button.offsetWidth - row.clientWidth;
  };
  const presence = (friend: FriendView) => t(({ online: "Online", idle: "Away", dnd: "Busy", offline: "Offline" })[friend.status]);
  return <div className="sf-mini" ref={host} onFocus={event => { last.current = event.target; }}>
    <div className="cc-discord-faces-panel">
      <div className="cc-social-header">
        <strong><SourceIcon source="steam" />{t("Steam Friends")}</strong>
        {feed.views && <span><b>{t("{count} online", { count: friends.length })}</b></span>}
      </div>
      <div className="cc-social-home">
        {face ? <>
          <div key={face.key} className="cc-friend-spotlight">
            <button className="cc-spotlight-hit" type="button" tabIndex={-1} onClick={() => open(face)}
              aria-label={[face.name, face.playing ? face.title || t("In game") : presence(face)].join(" · ")} />
            <div className="cc-friend-scene" aria-hidden="true">{face.playing && <FriendScene key={face.key + ":" + (face.appid ?? "")} person={face} />}</div>
            <div className="cc-friend-info" aria-live="polite">
              <small><i data-presence={face.status} data-playing={face.playing} />{face.playing ? t("Playing") : presence(face)}</small>
              <b dir="auto">{face.name}</b>
              {face.playing && <span><DiscordIcon name="gamepad" /><span dir="auto">{face.title || t("In game")}</span></span>}
            </div>
          </div>
          <div className="cc-discord-faces-grid" role="group" aria-label={t("Friends")}>
            {friends.map(friend => {
              const initials = Array.from(friend.name.trim()).slice(0, 2).join("").toUpperCase() || "?";
              const fallback = <span className="dc-avatar-initials">{initials}</span>;
              return <button key={friend.key} type="button" className="cc-discord-face" data-cc-widget-control={"steam-" + friend.key}
                aria-current={friend === face} aria-label={friend.name + ", " + (friend.playing ? friend.title || t("In game") : presence(friend))}
                onFocus={event => { setPicked(friend.key); reveal(event.currentTarget); }} onMouseEnter={() => setPicked(friend.key)}
                onClick={() => open(friend)}>
                <span><span className="dc-avatar is-lg" aria-hidden="true">
                  <span className="dc-avatar-face">{friend.avatar ? <AwaitedPicture candidates={[friend.avatar]} fallback={fallback} /> : fallback}</span>
                  <span className={"dc-presence is-" + friend.status} data-playing={friend.playing} /></span>
                  {friend.playing && <span className="cc-discord-playing" aria-hidden="true"><DiscordIcon name="gamepad" /></span>}</span>
                <b dir="auto">{friend.name}</b>
              </button>;
            })}
          </div>
        </> : <ListState feed={feed} preview leave={leave} />}
        {voice.active ? <HangUp preview /> : face && <button type="button" className="cc-inbox-open" data-cc-widget-control="steam-messages" onClick={expand}>
          <DiscordIcon name="message" />{t("Messages")}
        </button>}
      </div>
    </div>
  </div>;
}

// Only an explicit selection fetches chat. A pending reply belongs to a
// single reading of a single contact, even across a quick A → B → A switch.
function useChat(key: string, active: boolean, host: RefObject<HTMLElement | null>) {
  const [result, setResult] = useState<{ key: string; history?: History }>();
  const [revision, setRevision] = useState(0);
  useEffect(() => {
    if (!active || !key) { setResult(undefined); return; }
    const view = host.current?.ownerDocument ?? document;
    let live = true;
    let pending = false;
    async function read() {
      if (pending || view.hidden) return;
      pending = true;
      const before = call;
      try {
        const history = await invoke<History>("steam_chat_history", { key });
        if (!live) return;
        setResult({ key, history });
        if (call === before && !call.pending) {
          if (history.voiceActive && !call.active) publish({ active: key });
          if (!history.voiceActive && call.active === key) publish({});
        }
      } catch {
        if (live) setResult({ key });
      } finally { pending = false; }
    }
    void read();
    const timer = window.setInterval(read, 20_000);
    view.addEventListener("visibilitychange", read);
    return () => {
      live = false;
      window.clearInterval(timer);
      view.removeEventListener("visibilitychange", read);
    };
  }, [key, active, revision, host]);
  return { chat: result?.key === key ? result : undefined, refresh: () => setRevision(n => n + 1) };
}

const sending = new Set<string>();
function Composer({ contact, refresh, priority }: { contact: FriendView; refresh: () => void; priority: number }) {
  const [draft, setDraft] = useState("");
  const [editing, setEditing] = useState(false);
  const [pending, setPending] = useState(false);
  const [failed, setFailed] = useState(false);
  const write = useRef<HTMLButtonElement>(null);
  const returning = useRef(false);
  useLayoutEffect(() => {
    if (editing || !returning.current) return;
    returning.current = false;
    const button = write.current;
    if (button && button.ownerDocument.activeElement === button.ownerDocument.body) button.focus({ preventScroll: true });
  }, [editing]);
  const invalid = draft.trimStart().startsWith("/") || /[\[\]\p{Cc}]/u.test(draft);
  async function send() {
    const key = contact.key;
    if (!draft.trim() || invalid || pending || sending.has(key)) return;
    sending.add(key);
    setPending(true);
    setFailed(false);
    try {
      await invoke("steam_chat_send", { key, text: draft });
      setDraft("");
      refresh();
    } catch { setFailed(true); }
    finally { sending.delete(key); setPending(false); }
  }
  return <>
    {(failed || invalid) && <small role="alert">{t(invalid
      ? "Only plain text is supported. Remove brackets and any leading slash." : "Message delivery not confirmed")}</small>}
    <div className="sf-compose">
      <button ref={write} type="button" className="sf-action" data-sf="write" aria-disabled={pending}
        onClick={() => { if (!pending) setEditing(true); }}>
        <span dir="auto">{draft || t("Write a message…")}</span><Icon name="message-2" />
      </button>
      {draft && !invalid && <button type="button" className="sf-action" data-sf="send" onClick={() => void send()} aria-disabled={pending}>
        {t(pending ? "Sending…" : "Send")}
      </button>}
    </div>
    {editing && <TextPrompt title={contact.name} hint={t("Write a message…")} initial={draft} maxLength={500}
      inputPriority={priority + 1} passHome onDone={value => {
        if (value !== null) { setDraft(value); setFailed(false); }
        returning.current = true;
        setEditing(false);
      }} />}
  </>;
}

function ChatLog({ history }: { history: History }) {
  const games = useStore(s => s.games);
  const view = useRef<HTMLDivElement>(null);
  const end = useRef(true);
  useLayoutEffect(() => {
    const node = view.current;
    if (node && end.current) node.scrollTop = node.scrollHeight;
  }, [history]);
  return <div ref={view} className="sf-chat-log" role="log" aria-label={t("Messages")} tabIndex={-1}
    data-sf={history.canSend ? undefined : "log"}
    onScroll={event => {
      const node = event.currentTarget;
      end.current = node.scrollHeight - node.clientHeight - node.scrollTop < 6;
    }}>
    {history.messages.map((message, index) => {
      const title = message.invite ? libraryGame(games, message.invite)?.name : undefined;
      return <p dir="auto" key={message.timestamp + ":" + index} data-mine={message.mine}>
        {message.invite ? <>{t("Game invite")}{title && <> · <bdi>{title}</bdi></>}</> : message.text}
      </p>;
    })}
    {!history.messages.length && <small>{t("No messages yet")}</small>}
  </div>;
}

function FriendGame({ person, leave }: { person: FriendView; leave: Leave }) {
  const game = useStore(s => person.libraryId ? s.games.find(entry => entry.id === person.libraryId && !entry.hidden) : undefined);
  const path = game && [...game.art.hero, ...game.art.cover].find(src => /^[A-Za-z]:[\\/]/.test(src) && isLocalArt(src));
  return <div className="sf-game">
    {path && <AwaitedPicture key={path} candidates={[thumbSrc(path, 640)]} />}
    <strong dir="auto">{status(person)}</strong>
    {game && <button type="button" className="sf-action" data-sf="game"
      onClick={() => leave(() => openGameDetails(game), false, true)}>{t("Game details")}</button>}
  </div>;
}

export function SteamFriendsWidget({ back, leave, priority }: { back: () => void; leave: Leave; priority: number }) {
  const host = useRef<HTMLElement>(null);
  const feed = useSteamFriends(host);
  const people = feed.views ?? [];
  const [picked, setPicked] = useState(() => requestedContact);
  const selected = people.find(p => p.key === picked);
  const present = useIsPresent();
  const reduced = useReducedMotion();
  const voice = useCall();
  const { chat, refresh } = useChat(selected?.key ?? "", present, host);
  const [focus, setFocus] = useState("");
  const openingChat = useRef("");
  const lastFriend = useRef(0);
  const lastCard = useRef<HTMLElement | null>(null);

  useLayoutEffect(() => { requestedContact = ""; }, []);
  const controls = (column: HTMLElement) => Array.from(column.querySelectorAll<HTMLElement>("[data-sf]"));
  function move(button: HTMLElement, smooth = false) {
    button.focus({ preventScroll: true });
    button.scrollIntoView({ block: "nearest", behavior: smooth ? navigationScrollBehavior(!!reduced) : "instant" });
  }
  useLayoutEffect(() => {
    const panel = host.current;
    if (!present || !panel) return;
    const items = controls(panel);
    if (!items.length) return;
    const current = items.find(item => item.dataset.sf === focus);
    if (openingChat.current && openingChat.current === selected?.key && focus === "friend-" + selected.key) {
      const action = items.find(item => item.closest(".sf-chat"));
      if (action) { openingChat.current = ""; move(action); return; }
      if (!chat) return;
    }
    openingChat.current = "";
    const active = panel.ownerDocument.activeElement;
    if (current) {
      lastCard.current = current.closest<HTMLElement>(".sf-card");
      if (focus.startsWith("friend-")) lastFriend.current = items.indexOf(current);
      if (active === panel.ownerDocument.body) move(current);
    } else {
      // When a contact disappears, keep the same row. Send and the voice
      // actions are replaced in place at the bottom of their own card.
      const card = lastCard.current;
      const kept = card && panel.contains(card) ? controls(card) : [];
      const sameCard = card?.classList.contains("sf-list")
        ? kept[Math.min(lastFriend.current, kept.length - 1)] : kept.at(-1);
      const friends = items.filter(item => item.dataset.sf?.startsWith("friend-"));
      move(sameCard ?? items.find(item => item.dataset.sf === "friend-" + picked)
        ?? friends[Math.min(lastFriend.current, friends.length - 1)] ?? items[0]);
    }
  });

  useInput((action, repeat) => {
    if (action === "home") return false;
    if (action === "b") return back();
    const panel = host.current;
    if (!panel) return "silent";
    const current = controls(panel).find(item => item.dataset.sf === focus);
    if (!current) return "silent";
    if (action === "a") { if (!repeat) current.click(); return; }
    const card = current.closest<HTMLElement>(".sf-card");
    if (!card) return "silent";
    if ((action === "right" && focus === "write") || (action === "left" && focus === "send")) {
      const adjacent = card.querySelector<HTMLElement>(action === "right" ? '[data-sf="send"]' : '[data-sf="write"]');
      if (adjacent) { move(adjacent); return; }
    }
    if (action === "left" || action === "right" || action === "lb" || action === "rb") {
      const columns = Array.from(panel.querySelectorAll<HTMLElement>(".sf-card")).filter(node => controls(node).length);
      const next = columns[columns.indexOf(card) + (action === "left" || action === "lb" ? -1 : 1)];
      if (!next) return "edge";
      const items = controls(next);
      move(items.find(item => item.dataset.sf === "friend-" + picked) ?? items[0]);
      return;
    }
    if (action === "up" || action === "down") {
      const items = controls(card);
      const next = items[items.indexOf(current) + (action === "up" ? -1 : 1)];
      if (next) { move(next, !repeat); return; }
      const log = card.querySelector<HTMLElement>(".sf-chat-log");
      if (!log) return "edge";
      log.scrollBy({ top: log.clientHeight * (action === "up" ? -.75 : .75), behavior: navigationScrollBehavior(!!reduced) });
      return;
    }
    return "silent";
  }, priority, present);
  useHints(focus && focus !== "log" ? [["a", "Select"], ["b", "Back"], ["home", "Close"]] : [["b", "Back"], ["home", "Close"]], priority, present);

  return <section ref={host} className="cc-widget-page sf-page" aria-label={t("Steam Friends")}
    onFocus={event => { if (event.target.dataset.sf) setFocus(event.target.dataset.sf); }}>
    <Panel className="sf-card sf-list" title={<><SourceIcon source="steam" />{t("Friends")}</>}
      aside={feed.views && <small>{t("{count} online", { count: people.filter(p => p.status !== "offline").length })}</small>}>
      {people.length ? <SetupScroll label={t("Friends")} frameClassName="is-panel-list" className="sf-people">
        {people.map(person =>
          <button type="button" key={person.key} data-sf={"friend-" + person.key} className="sf-person"
            aria-current={person === selected} onClick={() => {
              openingChat.current = person.key;
              setPicked(person.key);
              if (person === selected) {
                const target = host.current?.querySelector<HTMLElement>(".sf-chat [data-sf]");
                if (target) { openingChat.current = ""; move(target); }
              }
            }}>
            <Person friend={person} />
          </button>)}
      </SetupScroll> : <ListState feed={feed} leave={leave} />}
    </Panel>
    <Panel className="sf-card sf-chat" aria-label={t("Messages")}>
      {selected ? <>
        <header className="sf-person"><Person friend={selected} /></header>
        {!chat ? <AsterLoader delay={200} label={t("Loading…")} /> : chat.history ? <>
          <ChatLog key={"log-" + selected.key} history={chat.history} />
          {chat.history.canSend && <Composer contact={selected} key={selected.key} priority={priority} refresh={refresh} />}
        </> : <div className="sf-empty">
          <span>{t("Steam chat unavailable")}</span>
          <button type="button" data-sf="read" className="sf-action" onClick={refresh}>{t("Retry")}</button>
        </div>}
      </> : <div className="sf-empty"><Icon name="message-2" /><strong>{t("Messages")}</strong>
        {people.length > 0 && <span>{t("Choose a friend")}</span>}</div>}
    </Panel>
    <Panel className="sf-card sf-voice" aria-label={t("Voice chat")}>
      {selected?.playing && <FriendGame person={selected} leave={leave} />}
      <div className="sf-voice-info">
        <Icon name="headset" />
        <strong>{t(voice.active ? "In voice chat" : "Voice chat")}</strong>
        {voice.active && <span dir="auto">{people.find(p => p.key === voice.active)?.name}</span>}
        {voice.failed && (voice.failed === voice.active || voice.failed === selected?.key) && <small role="alert">{t("Voice chat failed")}</small>}
        {!voice.active && chat && !chat.history?.canVoice && <small>{chat.history?.elsewhere ? t("Already in another voice chat") : t("Voice chat unavailable")}</small>}
      </div>
      {voice.active ? <HangUp /> : selected && chat?.history?.canVoice &&
        <button type="button" className="sf-action" data-sf="voice" aria-disabled={!!voice.pending}
          onClick={() => void changeCall(selected.key, true)}>
          <Icon name="phone" />{t("Start voice chat")}
        </button>}
    </Panel>
  </section>;
}
