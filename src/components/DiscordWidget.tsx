import { discordContacts } from "../discordContacts";
import { useLayoutEffect, useRef, useState } from "react";
import { useIsPresent, useReducedMotion } from "motion/react";
import { isVoiceKind, discordChannels, discordSnapshot, discordVoice, joinDiscordVoice, openDiscordLogin, openDiscordTab, openDiscordWeb,
  queueDiscordConversation, queueDiscordPerson, useDiscordWidget, visibleDiscordPins } from "../discord";
import type { DiscordEntry, DiscordFriend, DiscordWidgetState, VoiceControl } from "../discord";
import { useDiscordVoiceRead } from "../discordData";
import { currentCall, CallLevel, CallTime } from "./DiscordCall";
import { DiscordAvatar, DiscordIcon, activityOf, discordGameLine, presenceOf, type DiscordIconName } from "./DiscordParts";
import { AsterLoader } from "./AsterLoader";
import { SetupScroll } from "./SetupScroll";
import { useHints, type Hint } from "./Hints";
import { AsterState, Panel } from "../design";
import { Bone } from "./SpotifyArtwork";
import { t } from "../i18n";
import { navigationScrollBehavior, useInput } from "../input";
import { useStore } from "../store";
import "./discord-widget.css";

/* Discord in the Control Center, expanded: what matters while playing, on one board in the same frame
   as the other expanded widgets (Weather). Three cards side by side:
   · the call — channel and server, who is in it and who is talking, microphone, audio and leave;
     out of a call (and under it) the voice channels where friends are, to join with A;
   · recent direct messages, unread first, opened in the Discord tab with A;
   · friends online, with what they are playing, written to with A.
   The board scrolls only in Aster's own scroller, and only when a card is longer than the frame. */

type Stop = { key: string; hint?: string; run?: () => void };
type LeaveCenter = (action: () => void, restore?: boolean) => void;
const NO_LINKS: import("../discord").DiscordLink[] = [];
const VOICE: Record<VoiceControl, { icon: [DiscordIconName, DiscordIconName]; label: string }> = {
  mic: { icon: ["mic", "mic-off"], label: "Microphone" }, sound: { icon: ["headphones", "headphones-off"], label: "Audio" }, leave: { icon: ["hangup", "hangup"], label: "Leave" },
};

/** Voice channels with people in them, across the servers whose channels are known; else those of the open server. */
function voiceChannels(state: DiscordWidgetState) {
  const found: { guild: DiscordEntry; channel: DiscordEntry }[] = [];
  for (const guild of state.guilds ?? []) {
    const list = state.guildId === guild.id && state.channels?.length ? state.channels : discordChannels(guild.id);
    for (const channel of list ?? []) if (isVoiceKind(channel.kind)) found.push({ guild, channel });
  }
  const [callChannel, callServer] = (state.voiceChannel ?? "").split(" / ");
  const here = (entry: { guild: DiscordEntry; channel: DiscordEntry }) => state.inCall && entry.channel.name === callChannel && (!callServer || entry.guild.name === callServer);
  const busy = found.filter((entry) => entry.channel.users?.length && !here(entry)).sort((a, b) => (b.channel.users?.length ?? 0) - (a.channel.users?.length ?? 0));
  if (busy.length) return busy.slice(0, 8);
  // Nobody in voice elsewhere: the voice channels of the call's server (to move), or of the open one (to join).
  const server = state.inCall && callServer ? state.guilds?.find((guild) => guild.name === callServer)?.id : undefined;
  const open = server ?? state.guildId ?? state.guilds?.[0]?.id;
  return found.filter((entry) => entry.guild.id === open && !here(entry)).slice(0, 6);
}

export function DiscordWidget({ back, leave, priority }: { back: () => void; leave: LeaveCenter; priority: number }) {
  const connected = useStore((store) => store.accounts?.discordLinked === true);
  const pins = useStore((store) => store.settings?.aster?.discordLinks ?? NO_LINKS);
  const present = useIsPresent();
  const reduced = useReducedMotion();
  const live = useDiscordWidget(connected && present, true);
  // The last known lists stand in while the hidden page answers, so the board opens already filled.
  const [snapshot] = useState(() => connected ? discordSnapshot() : null);
  const base = live ?? snapshot;
  const { data: read } = useDiscordVoiceRead(connected && present && !base?.requiresLogin);
  const call = currentCall(base, read);
  const [joining, setJoining] = useState<string>();
  const joinInFlight = useRef(false);
  const state: DiscordWidgetState | null = base?.requiresLogin ? null : read?.available ? {
    ...(base ?? { friends: [] }), inCall: !!call, voiceChannel: call?.name, participants: call?.people.map(p => p.name) ?? [],
    controls: call ? ["mic", "sound", "leave"] : [], muted: read.muted ?? base?.muted, deafened: read.deafened ?? base?.deafened,
  } : base;
  const signedOut = !connected || !!live?.requiresLogin;


  const [focus, setFocus] = useState("");
  const panel = useRef<HTMLElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const lastMove = useRef(-Infinity);

  // ---- What the board shows ----
  const visible = visibleDiscordPins(pins, state, connected);
  const known = new Map((state?.friends ?? []).map((friend) => [friend.id, friend]));
  const profiles = state?.friendsAll?.length ? state.friendsAll : state?.people ?? [];
  const pinsWithData = visible.map(pin => {
    const entry: DiscordFriend = { ...pin, ...known.get(pin.id) };
    const owner = state?.dmOwners?.[pin.id];
    return !entry.recipientId && owner && owner !== state?.accountId ? { ...entry, recipientId: owner } : entry;
  });
  const contacts = discordContacts([...pinsWithData, ...known.values()], profiles, state?.dmOwners);
  const pinned = pinsWithData.map(dm => ({ ...contacts.enrich(dm), pinned: true }));
  const rest = (state?.friends ?? []).filter((friend) => !friend.bot && !visible.some((pin) => pin.id === friend.id))
    .sort((a, b) => Number(!!b.unread) - Number(!!a.unread));
  const recent: (DiscordFriend & { pinned?: boolean })[] = [...pinned, ...rest.slice(0, Math.max(0, 12 - pinned.length))];
  const everyone = contacts.people;
  // A pinned friend is already in the messages, with the pin and the online dot: not listed twice.
  const pinnedShown = new Set(recent.filter((entry) => entry.pinned).map((entry) => entry.id));
  const online = everyone.filter((person) => { const presence = presenceOf(person); return !!presence && presence !== "offline" && !pinnedShown.has(contacts.match(person)?.id ?? ""); })
    .sort((a, b) => Number(!!discordGameLine(b)?.live) - Number(!!discordGameLine(a)?.live) || Number(!!activityOf(b)) - Number(!!activityOf(a))
      || a.name.localeCompare(b.name, undefined, { sensitivity: "base" }));
  // Offline friends Discord shows a recent game for follow the online ones, most recent first.
  const lately = everyone.filter((person) => presenceOf(person) === "offline" && !!discordGameLine(person) && !pinnedShown.has(contacts.match(person)?.id ?? ""))
    .sort((a, b) => (b.recentGame?.at ?? 0) - (a.recentGame?.at ?? 0)).slice(0, 8);
  const channels = state ? voiceChannels(state) : [];
  const faces = new Map<string, string | undefined>();
  for (const entry of [...everyone, ...(state?.friends ?? [])]) if (entry.avatar && !faces.has(entry.name)) faces.set(entry.name, entry.avatar);
  if (state?.accountName && state.accountAvatar) faces.set(state.accountName, state.accountAvatar);
  const muted = !!state?.muted || !!state?.deafened;
  const micHint = muted ? "Unmute microphone" : "Mute microphone";

  // ---- Actions ----
  const voice = (id: VoiceControl) => {
    if (!state) return;
    void discordVoice(id);
  };
  const join = (guild: DiscordEntry, channel: DiscordEntry) => {
    if (joinInFlight.current) return;
    joinInFlight.current = true;
    setJoining(channel.id);
    void joinDiscordVoice(guild.id, channel.id).finally(() => {
      joinInFlight.current = false;
      setJoining(undefined);
    });
  };
  const openConversation = (id: string) => leave(() => { queueDiscordConversation(id); openDiscordTab(); }, false);
  const writeTo = (person: DiscordEntry) => {
    const dm = contacts.match(person)?.id;
    leave(() => { if (dm) queueDiscordConversation(dm); else queueDiscordPerson(person.id); openDiscordTab(); }, false);
  };

  // ---- Focus stops, in three columns ----
  const stops: Record<string, Stop> = {};
  const stop = (key: string, hint: string | undefined, run: () => void) => { stops[key] = { key, hint, run }; return key; };
  const nav = (key: string, col: number) => ({ "data-dx-nav": key, "data-dx-col": col, tabIndex: -1,
    className: focus === key ? "is-focused" : undefined, onFocus: () => setFocus(key), onPointerDown: () => setFocus(key) });
  const element = (key: string) => panel.current?.querySelector<HTMLElement>(`[data-dx-nav="${CSS.escape(key)}"]`) ?? null;
  const all = () => Array.from(panel.current?.querySelectorAll<HTMLElement>("[data-dx-nav]") ?? []);

  const reveal = (target: HTMLElement, smooth: boolean) => {
    const viewport = scroller.current;
    if (!viewport?.contains(target)) return;
    const box = target.getBoundingClientRect(), view = viewport.getBoundingClientRect();
    const pad = Math.max(12, view.height * .035);
    let delta = 0;
    // The first stop of a card brings the card's title along, the last one the card's end.
    const card = target.closest<HTMLElement>(".cc-dx-card");
    const first = card && card.querySelector("[data-dx-nav]") === target;
    const top = first ? card.getBoundingClientRect().top : box.top;
    if (top < view.top + pad) delta = top - view.top - pad;
    else if (box.bottom > view.bottom - pad) delta = Math.min(box.bottom - view.bottom + pad, box.top - view.top - pad);
    if (Math.abs(delta) > 1) viewport.scrollBy({ top: delta, behavior: smooth ? navigationScrollBehavior(!!reduced) : "instant" });
  };
  const moveTo = (target: HTMLElement | null | undefined, smooth = true) => {
    if (!target?.dataset.dxNav) return "edge" as const;
    setFocus(target.dataset.dxNav);
    target.focus({ preventScroll: true });
    reveal(target, smooth);
  };
  /** Up and down follow the column; left and right go to the nearest stop of the next column that has any. */
  const next = (from: HTMLElement, direction: "up" | "down" | "left" | "right") => {
    const col = Number(from.dataset.dxCol);
    const list = all();
    if (direction === "up" || direction === "down") {
      const column = list.filter((item) => Number(item.dataset.dxCol) === col);
      const at = column.indexOf(from);
      // A row of keys (the call's controls) moves as one line: up and down leave it.
      const line = (item: HTMLElement) => Math.round(item.getBoundingClientRect().top);
      const step = direction === "down" ? 1 : -1;
      for (let index = at + step; index >= 0 && index < column.length; index += step) if (line(column[index]) !== line(from)) {
        const row = column.filter((item) => line(item) === line(column[index]));
        const x = from.getBoundingClientRect().left;
        return row.sort((a, b) => Math.abs(a.getBoundingClientRect().left - x) - Math.abs(b.getBoundingClientRect().left - x))[0];
      }
      return null;
    }
    const same = list.filter((item) => Number(item.dataset.dxCol) === col);
    const sideways = same.filter((item) => item !== from && Math.abs(item.getBoundingClientRect().top - from.getBoundingClientRect().top) < 4);
    const ahead = sideways.filter((item) => direction === "right" ? item.getBoundingClientRect().left > from.getBoundingClientRect().left : item.getBoundingClientRect().left < from.getBoundingClientRect().left)
      .sort((a, b) => Math.abs(a.getBoundingClientRect().left - from.getBoundingClientRect().left) - Math.abs(b.getBoundingClientRect().left - from.getBoundingClientRect().left));
    if (ahead[0]) return ahead[0];
    const y = from.getBoundingClientRect().top + from.getBoundingClientRect().height / 2;
    for (let other = col + (direction === "right" ? 1 : -1); other >= 0 && other <= 2; other += direction === "right" ? 1 : -1) {
      const column = list.filter((item) => Number(item.dataset.dxCol) === other);
      if (!column.length) continue;
      return column.sort((a, b) => Math.abs(a.getBoundingClientRect().top + a.getBoundingClientRect().height / 2 - y)
        - Math.abs(b.getBoundingClientRect().top + b.getBoundingClientRect().height / 2 - y))[0];
    }
    return null;
  };
  const firstStop = () => {
    const first = all()[0];
    if (!first) return;
    setFocus(first.dataset.dxNav!);
    first.focus({ preventScroll: true });
    scroller.current?.scrollTo({ top: 0, behavior: "instant" });
  };
  const active = present;
  useLayoutEffect(() => { if (active) firstStop(); }, [active]); // eslint-disable-line react-hooks/exhaustive-deps
  // Lists change while the page is open (a friend goes offline, a call ends): never lose the focus.
  const lastPlace = useRef<{ col: number; index: number } | null>(null);
  useLayoutEffect(() => {
    if (!active) return;
    const current = element(focus);
    if (current) {
      const col = Number(current.dataset.dxCol);
      lastPlace.current = { col, index: all().filter((item) => Number(item.dataset.dxCol) === col).indexOf(current) };
    }
    if (!current) {
      // The row that had the focus is gone: its neighbour in the same column takes it, not the
      // top of the page, where the next A would land on the call's controls.
      const place = lastPlace.current;
      const column = place ? all().filter((item) => Number(item.dataset.dxCol) === place.col) : [];
      const neighbour = place && column[Math.min(place.index, column.length - 1)];
      if (neighbour?.dataset.dxNav) { setFocus(neighbour.dataset.dxNav); neighbour.focus({ preventScroll: true }); reveal(neighbour, false); }
      else firstStop();
    }
    else {
      const active = current.ownerDocument.activeElement;
      if (active !== current && panel.current?.contains(active) !== true) current.focus({ preventScroll: true });
    }
  });

  useInput((action, repeat) => {
    if (action === "home") return false;
    if (action === "b") return back();
    const current = element(focus);
    if (!current) return "silent";
    if (action === "a") { stops[focus]?.run?.(); return; }
    if (action === "up" || action === "down" || action === "left" || action === "right") {
      const now = performance.now();
      const smooth = !repeat && now - lastMove.current >= 200;
      lastMove.current = now;
      return moveTo(next(current, action), smooth);
    }
    return "silent";
  }, priority, active);

  // ---- Board ----
  let body;
  if (signedOut) {
    const key = stop("signin", "Sign in to Discord", () => leave(connected ? () => void openDiscordWeb() : openDiscordLogin, false));
    body = <div className="cc-dx-signin">
      <Panel className="cc-dx-card is-signin" aria-label="Discord">
        <AsterState kind="empty" title={t(connected ? "Discord session expired" : "Discord isn’t connected")}
          body={t(connected ? "Sign in again to see your messages, friends and servers." : "Sign in to talk with friends while you play.")} />
        <button type="button" {...nav(key, 0)} className={"ui-row cc-dx-row cc-dx-action" + (focus === key ? " is-focused" : "")} onClick={stops[key].run}>
          <span className="cc-dx-row-copy"><strong>{t("Sign in to Discord")}</strong></span></button>
      </Panel>
    </div>;
  } else {
    const [callChannel, callServer] = (state?.voiceChannel ?? "").split(" / ");

    const callCard = call && state?.inCall ? <Panel className="cc-dx-card cc-dx-call" aria-label={t("Voice connected")}
      eyebrow={<span className="cc-dx-live"><DiscordIcon name="signal" />{t("Voice connected")}</span>} aside={<CallTime since={call.since} />}>
      <div className="cc-dx-call-title">
        <strong><DiscordIcon name="speaker" /><span>{callChannel || t("Voice call")}</span></strong>
        {callServer && <small>{callServer}</small>}
      </div>
      <ul className="cc-dx-people" aria-label={t("In the call")}>
        {call.people.slice(0, 10).map(person => <li key={person.id} className={person.speaking ? "is-speaking" : undefined}>
          <DiscordAvatar name={person.name} src={person.avatar ?? (call.voice ? undefined : faces.get(person.name))} size="md" />
          <span className="cc-dx-row-copy"><strong>{person.name}</strong>{person.speaking && <small>{t("Talking")}</small>}</span>
        </li>)}
        {state.participants.length > 10 && <li className="cc-dx-more">{t("+{count} more", { count: state.participants.length - 10 })}</li>}
      </ul>
      <div className="cc-dx-controls">{(["mic", "sound", "leave"] as VoiceControl[]).filter((id) => state.controls.includes(id)).map((id) => {
        const off = (id === "mic" && muted) || (id === "sound" && !!state.deafened);
        const hint = id === "mic" ? micHint : id === "sound" ? (state.deafened ? "Undeafen" : "Deafen") : "Disconnect voice";
        const key = stop("voice:" + id, hint, () => voice(id));
        return <button key={id} type="button" {...nav(key, 0)} className={"cc-dx-voice is-" + id + (off ? " is-off" : "") + (focus === key ? " is-focused" : "")}
          aria-label={t(hint)} aria-pressed={id === "leave" ? undefined : off} onClick={() => voice(id)}>
          <DiscordIcon name={VOICE[id].icon[off ? 1 : 0]} /><span>{t(VOICE[id].label)}</span>
        </button>;
      })}</div>
      {(["output", "input"] as const).map(direction => {
        const channel = call.voice?.channelId;
        const value = direction === "input" ? call.voice?.inputVolume : call.voice?.outputVolume;
        if (!channel || value == null || !Number.isFinite(value)) return null;
        const key = stop("voice:" + direction, "Volume", () => {});
        return <CallLevel key={channel + direction} nav={nav(key, 0)} direction={direction}
          channel={channel} value={value} active={active} priority={priority + 1} />;
      })}
    </Panel> : null;
    const channelsCard = <Panel className={"cc-dx-card cc-dx-channels" + (state?.inCall ? " is-under" : "")} aria-label={t("Voice channels")}
      eyebrow={<><DiscordIcon name="speaker" />{t("Voice channels")}</>}>
      {!state ? <SkeletonRows count={4} /> : channels.length ? <ul className="cc-dx-list">{channels.map(({ guild, channel }) => {
        const key = stop("ch:" + guild.id + "/" + channel.id, "Join voice", () => join(guild, channel));
        const users = channel.users ?? [];
        return <li key={key}><button type="button" {...nav(key, 0)} className={"ui-row cc-dx-row" + (focus === key ? " is-focused" : "")} onClick={stops[key].run}>
          <DiscordAvatar name={guild.name} src={guild.avatar} size="md" square />
          <span className="cc-dx-row-copy"><strong>{channel.name}</strong><small>{[guild.name, users.length ? t("{count} in voice now", { count: users.length }) : ""].filter(Boolean).join(" · ")}</small></span>
          {joining === channel.id ? <AsterLoader variant="inline" /> : !!users.length && <span className="cc-dx-stack" aria-label={users.join(", ")}>{users.slice(0, 4).map((user, at) =>
            <DiscordAvatar key={user + at} name={user} src={channel.userAvatars?.[at] ?? faces.get(user)} size="xs" />)}</span>}
        </button></li>;
      })}</ul> : <AsterState kind="empty" compact title={t("Nobody in voice")} body={t("Voice channels with friends in them show here.")} />}
    </Panel>;
    const unreadCount = recent.reduce((sum, entry) => sum + (entry.unread ?? 0), 0);
    body = <div className="cc-dx-board">
      <div className="cc-dx-column">{callCard}{(!state?.inCall || channels.length > 0) && channelsCard}</div>
      <Panel className="cc-dx-card cc-dx-dms" aria-label={t("Recent messages")}
        eyebrow={<><DiscordIcon name="message" />{t("Recent messages")}</>} aside={unreadCount > 0 && <span className="cc-dx-count">{t("{count} unread", { count: unreadCount })}</span>}>
        {!state ? <SkeletonRows count={6} /> : recent.length ? <ul className="cc-dx-list">{recent.map((entry) => {
          const key = stop("dm:" + entry.id, "Open chat", () => openConversation(entry.id));
          return <li key={entry.id}><button type="button" {...nav(key, 1)} className={"ui-row cc-dx-row" + (entry.unread ? " is-unread" : "") + (focus === key ? " is-focused" : "")} onClick={stops[key].run}>
            <DiscordAvatar name={entry.name} src={entry.avatar} size="md" status={presenceOf(entry)} badge={entry.unread} />
            <span className="cc-dx-row-copy"><strong>{entry.name}</strong></span>
            {entry.pinned && <span className="cc-dx-pin" title={t("Pinned conversation")}><DiscordIcon name="pin" /></span>}
          </button></li>;
        })}</ul> : <AsterState kind="empty" compact title={t("No conversations")} />}
      </Panel>
      <Panel className="cc-dx-card cc-dx-friends" aria-label={t("Online")}
        eyebrow={<><DiscordIcon name="users" />{t("{tab} — {count}", { tab: t("Online"), count: online.length })}</>}>
        {!state ? <SkeletonRows count={6} /> : online.length || lately.length ? <ul className="cc-dx-list">{[...online, ...lately].map((person, at) => {
          const key = stop("friend:" + person.id, "Write", () => writeTo(person));
          const game = discordGameLine(person);
          const doing = game?.text ?? activityOf(person);
          // The offline friends with a recent game are not «Online»: they get a heading of their own.
          return <li key={person.id}>{at === online.length && <div className="ui-eyebrow cc-dx-subhead">
            {t("{tab} — {count}", { tab: t("Played recently"), count: lately.length })}</div>}<button type="button" {...nav(key, 2)} className={"ui-row cc-dx-row" + (focus === key ? " is-focused" : "")} onClick={stops[key].run}>
            <DiscordAvatar name={person.name} src={person.avatar} size="md" status={presenceOf(person) ?? "online"} />
            <span className="cc-dx-row-copy"><strong>{person.name}</strong>{doing && <small className={game && !game.live ? undefined : "is-activity"}>{doing}</small>}</span>
            {game?.icon && <img className="cc-dx-game-icon" src={game.icon} alt="" decoding="async" referrerPolicy="no-referrer"
              onError={e => { e.currentTarget.hidden = true; }} />}
          </button></li>;
        })}</ul> : <AsterState kind="empty" compact title={t("Nobody online")} body={t("Friends who come online show here.")} />}
      </Panel>
    </div>;
  }

  const hint = stops[focus]?.hint;
  const hints: Hint[] = [];
  if (hint) hints.push(["a", hint]);
  hints.push(["b", "Back"], ["home", "Close"]);
  useHints(hints, priority, active);

  return <section className="cc-widget-page cc-dx-page" ref={panel} aria-label="Discord">
    <SetupScroll label="Discord" className="cc-dx-scroll" frameClassName="is-panel-list cc-dx-scroll-frame" viewportRef={scroller}>
      {body}
    </SetupScroll>
  </section>;
}

function SkeletonRows({ count }: { count: number }) {
  return <ul className="cc-dx-list" aria-hidden="true">{Array.from({ length: count }, (_, index) => <li key={index} className="ui-row cc-dx-row is-bone">
    <Bone round className="cc-dx-bone-avatar" />
    <span className="cc-dx-row-copy"><Bone className="cc-dx-bone-line" style={{ width: `${45 + (index * 23) % 40}%` }} /><Bone className="cc-dx-bone-line is-thin" style={{ width: `${30 + (index * 31) % 35}%` }} /></span>
  </li>)}</ul>;
}
