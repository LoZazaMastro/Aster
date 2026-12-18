import { useLayoutEffect, useRef, type RefObject } from "react";
import { createPortal } from "react-dom";
import { AnimatePresence, motion, useIsPresent, useReducedMotion } from "motion/react";
import { ease, screenEntryDuration } from "../motion";
import type { DiscordConversation, DiscordMessage, DiscordProfile, DiscordStatus } from "../discord";
import type { DiscordThread } from "../discordData";
import { DiscordMarkup, discordPlainText } from "../components/DiscordMarkup";
import { DiscordAvatar as Avatar, DiscordIcon as Icon, type DiscordIconName } from "../components/DiscordParts";
import { AwaitedPicture, Bone } from "../components/SpotifyArtwork";
import { SetupScroll } from "../components/SetupScroll";
import { SetupAction } from "../components/SetupAction";
import { PanelRowButton } from "../components/PanelList";
import { AsterLoader } from "../components/AsterLoader";
import { AsterState } from "../design";
import { locale, t } from "../i18n";

/* A Discord conversation in Aster: messages grouped by author as in Discord, system messages with their
   wave, reactions, the message answered, link previews and files; pinned messages and threads; the
   composer with emoji and quick replies; and the action sheets (message, channel notifications, friend).
   Every control carries data-dc-item, so the tab's column navigation reaches it. */

export const QUICK_REPLIES = ["On my way!", "Give me 5 minutes", "Playing now, I’ll write later", "Join me in voice?"] as const;
/** The emoji of the pickers, with Discord's name for its own picker search. */
export const EMOJI = [["👍", "thumbsup"], ["❤️", "heart"], ["😂", "joy"], ["😮", "open_mouth"], ["😢", "cry"], ["🔥", "fire"], ["🎮", "video_game"], ["🎉", "tada"],
  ["😀", "grinning"], ["😉", "wink"], ["😍", "heart_eyes"], ["🤔", "thinking"], ["😎", "sunglasses"], ["😴", "sleeping"], ["🙏", "pray"], ["👏", "clap"],
  ["👋", "wave"], ["💯", "100"], ["✅", "white_check_mark"], ["❌", "x"], ["🏆", "trophy"], ["⭐", "star"], ["🍕", "pizza"], ["🐐", "goat"]] as const;
/** Messages of one author closer than this read as one group, as in Discord. */
const GROUP_GAP = 7 * 60_000;
export type Pending = { key: string; text: string; at: number };
/** What shows in place of the messages: pinned messages, search results, threads or a profile; null while
    Discord is asked, with `error` (an English key) when it did not answer. */
export type SideList = ({ kind: "pins" | "search"; query?: string; total?: number; messages: DiscordMessage[] | null }
  | { kind: "threads"; threads: DiscordThread[] | null }
  | { kind: "profile"; profile: DiscordProfile | null }) & { error?: string };
export type SheetRow = { key: string; label: string; icon: DiscordIconName; run: () => void; danger?: boolean; checked?: boolean; detail?: string;
  /** A person's face in place of the icon, and what A does when it is not the label. */
  face?: { name: string; src?: string; status?: DiscordStatus }; hint?: string };
export type Sheet = { title: string; quote?: string; emoji?: (emoji: string, name: string) => void; rows: SheetRow[];
  /** Rows still asked of Discord, or the error (an English key) when it did not answer, with a retry. */
  loading?: boolean; error?: string; onRetry?: () => void;
  /** GIFs to send, null while Discord's picker loads. */
  gifs?: { id: string; src: string; label?: string }[] | null; onGif?: (id: string) => void };

function clock(iso?: string) {
  const date = iso ? new Date(iso) : null;
  return date && !Number.isNaN(date.getTime()) ? date.toLocaleTimeString(locale(), { hour: "2-digit", minute: "2-digit" }) : "";
}
function dayKey(iso?: string) { const date = iso ? new Date(iso) : null; return date && !Number.isNaN(date.getTime()) ? date.toDateString() : ""; }
export function stamp(iso?: string) {
  const time = clock(iso);
  if (!time) return "";
  const date = new Date(iso!), today = new Date(), yesterday = new Date();
  yesterday.setDate(today.getDate() - 1);
  if (date.toDateString() === today.toDateString()) return t("Today at {time}", { time });
  if (date.toDateString() === yesterday.toDateString()) return t("Yesterday at {time}", { time });
  return date.toLocaleDateString(locale(), { day: "2-digit", month: "2-digit", year: "numeric" }) + " " + time;
}
/** Discord's day separator: «8 luglio», with the year when it is not this year, «11 aprile 2025». */
export function dayLabel(iso?: string, now = new Date()) {
  const date = iso ? new Date(iso) : null;
  if (!date || Number.isNaN(date.getTime())) return "";
  return date.toLocaleDateString(locale(), { day: "numeric", month: "long", ...(date.getFullYear() === now.getFullYear() ? {} : { year: "numeric" }) });
}
const host = (url?: string) => { try { return url ? new URL(url).hostname.replace(/^www\./, "") : ""; } catch { return ""; } };

export function ChatSkeleton() {
  return <div className="dc-chat-bones" aria-hidden="true">{[3, 1, 2, 2].map((lines, group) => <div key={group} className="dc-msg-bone">
    <Bone round className="dc-bone-avatar" />
    <span className="dc-bone-lines">
      <Bone className="dc-bone-line is-name" style={{ width: `${14 + group * 5}%` }} />
      {Array.from({ length: lines }, (_, line) => <Bone key={line} className="dc-bone-line" style={{ width: `${40 + ((group + 1) * (line + 2) * 17) % 50}%` }} />)}
    </span>
  </div>)}</div>;
}

/** An action sheet over the foot of a column, like a console's context menu: quick emoji, then rows. */
export function ActionSheet({ sheet }: { sheet: Sheet }) {
  return <footer className="dc-msg-menu" data-dc-col="menu" data-dc-index={9} data-dc-modal role="menu" aria-label={sheet.title}>
    <p className="dc-msg-menu-quote"><strong>{sheet.title}</strong>{sheet.quote && <> {sheet.quote}</>}</p>
    {sheet.emoji && <div className="dc-msg-menu-emoji" role="group" aria-label={t("Add reaction")}>
      {EMOJI.map(([emoji, name], index) => <SetupAction compact key={name} className="dc-emoji-key" role="menuitem" data-dc-item data-dc-key={"emoji:" + name}
        data-dc-entry={index === 0 ? "" : undefined} data-dc-hint="Select" aria-label={emoji} onClick={() => sheet.emoji?.(emoji, name)}>{emoji}</SetupAction>)}
    </div>}
    {sheet.gifs !== undefined && <SetupScroll label="GIF" frameClassName="is-panel-list dc-sheet-frame" className="dc-gif-grid">
      {sheet.gifs === null ? <div className="dc-gif-wait" tabIndex={-1} data-dc-item data-dc-key="gif-wait" data-dc-entry=""><AsterLoader variant="block" delay={150} /></div>
        : !sheet.gifs.length ? <AsterState kind="empty" compact title={t("No GIFs")} />
        : sheet.gifs.map((gif, index) => <button key={gif.id} type="button" className="dc-gif" role="menuitem" data-dc-item data-dc-key={"gif:" + gif.id}
          data-dc-entry={index === 0 ? "" : undefined} data-dc-hint="Send" aria-label={gif.label ?? "GIF"} onClick={() => sheet.onGif?.(gif.id)}>
          <AwaitedPicture candidates={[gif.src]} fallback={<span className="dc-shot-missing"><Icon name="image" /></span>} />
        </button>)}
    </SetupScroll>}
    {sheet.loading && <div className="dc-sheet-wait" tabIndex={-1} data-dc-item data-dc-key="sheet-wait" data-dc-entry=""><AsterLoader variant="block" delay={150} /></div>}
    {sheet.error && <div className="dc-sheet-wait"><AsterState kind="error" compact title={t(sheet.error)} actions={sheet.onRetry && <SetupAction compact data-dc-item
      data-dc-key="sheet-retry" data-dc-entry="" data-dc-hint="Try again" onClick={sheet.onRetry}>{t("Try again")}</SetupAction>} /></div>}
    {!!sheet.rows.length && <SetupScroll label={sheet.title} frameClassName="is-panel-list dc-sheet-frame" className="dc-msg-menu-rows">
      {sheet.rows.map((row, index) => <PanelRowButton key={row.key} role={row.checked === undefined ? "menuitem" : "menuitemradio"} aria-checked={row.checked}
        className={(row.danger ? "is-danger " : "") + (row.checked ? "is-checked" : "")} row={{ label: row.label, detail: row.detail, value: row.checked ? <Icon name="check" /> : undefined }}
        leading={row.face ? <Avatar name={row.face.name} src={row.face.src} status={row.face.status} /> : <span className="dc-setting-icon"><Icon name={row.icon} /></span>}
        data-dc-item data-dc-key={"sheet:" + row.key}
        data-dc-entry={!sheet.emoji && sheet.gifs === undefined && index === 0 ? "" : undefined} data-dc-hint={row.hint ?? (row.checked !== undefined ? "Select" : row.label)} onClick={row.run} />)}
    </SetupScroll>}
  </footer>;
}

type ChatProps = {
  title: string; avatar?: string; channel?: boolean; status?: DiscordStatus; detail?: string; server?: string;
  conversation?: DiscordConversation; busy: boolean; pending: Pending[];
  /** Why the messages could not be read (an English key), shown with «Try again» when there are none to show. */
  error?: string;
  /** Older messages around one opened from search or pins: a bar offers to go back to the newest. */
  context?: boolean; onPresent?: () => void; onSideRetry?: () => void;
  pinned?: boolean; canPin: boolean; inCall: boolean;
  /** Pinned messages or threads shown in place of the messages; items null while Discord is asked. */
  side?: SideList;
  /** The action sheet open over the composer, and the message it is about. */
  sheet?: Sheet; menuFor?: string;
  onCall: () => void; onPin: () => void; onWrite: () => void; onReply: (text: string) => void; onRetry: () => void;
  onPins: () => void; onThreads: () => void; onNotify: () => void; onOpenThread: (id: string, name: string) => void;
  onSearch: () => void; onProfile: () => void; onAddFriends: () => void; onGifs: () => void; onJump: (id: string) => void;
  onReact: (message: string, emoji: string, name?: string) => void; onAddReaction: (message: string) => void; onEmoji: () => void;
  onWave: (message: DiscordMessage) => void; onCancelReply: () => void;
  onImage: (message: string, url: string) => void;
  viewport: RefObject<HTMLDivElement | null>;
};

function Tool({ id, icon, label, on, disabled, onClick }: { id: string; icon: DiscordIconName; label: string; on?: boolean; disabled?: boolean; onClick: () => void }) {
  return <button type="button" className={"dc-tool" + (on ? " is-on" : "")} data-dc-item data-dc-key={id} data-dc-hint={label} aria-pressed={on}
    aria-label={t(label)} aria-disabled={disabled} onClick={onClick}><Icon name={icon} /></button>;
}

const SIDE_TITLES = { pins: "Pinned messages", threads: "Threads", search: "Search" } as const;

/** Discord's user profile beside a direct message: banner, avatar with presence, names, activity, about me, servers in common. */
function ProfileCard({ title, avatar, status, detail, profile }: { title: string; avatar?: string; status?: DiscordStatus; detail?: string; profile: DiscordProfile | null }) {
  const since = (iso?: string) => { const date = iso ? new Date(iso) : null; return date && !Number.isNaN(date.getTime())
    ? date.toLocaleDateString(locale(), { day: "numeric", month: "short", year: "numeric" }) : iso; };
  return <article className="dc-profile-card">
    <span className="dc-profile-card-banner" aria-hidden="true" style={profile?.color ? { background: profile.color } : undefined} />
    <span className="dc-profile-card-who"><Avatar name={title} src={avatar} size="xl" status={status} /></span>
    <span className="dc-profile-card-names"><strong>{profile?.name ?? title}</strong>{profile?.username && <small>{profile.username}{profile.pronouns && <> · {profile.pronouns}</>}</small>}</span>
    {(profile?.activity ?? detail) && <p className="dc-profile-card-activity"><Icon name="gamepad" />{profile?.activity ?? detail}</p>}
    {profile === null ? <div className="dc-chat-state"><AsterLoader variant="block" delay={200} /></div> : <>
      {profile.about && <section className="dc-profile-card-section"><h3 className="dc-group-label">{t("About me")}</h3><p>{profile.about}</p></section>}
      {profile.since && <section className="dc-profile-card-section"><h3 className="dc-group-label">{t("Member since")}</h3><p>{since(profile.since)}</p></section>}
      {!!profile.servers?.length && <section className="dc-profile-card-section"><h3 className="dc-group-label">{t("{count} servers in common", { count: profile.servers.length })}</h3>
        <p>{profile.servers.join(" · ")}</p></section>}
      {!!profile.friends?.length && <section className="dc-profile-card-section"><h3 className="dc-group-label">{t("{count} friends in common", { count: profile.friends.length })}</h3>
        <p>{profile.friends.join(" · ")}</p></section>}
    </>}
  </article>;
}

const SYSTEM_TEXT: Record<string, string> = { joined: "{name} joined the server.", added: "{name} was added to the group.", removed: "{name} left the group.",
  call: "{name} started a call.", renamed: "{name} changed the channel name.", icon: "{name} changed the channel icon.", pinned: "{name} pinned a message to this channel.",
  boost: "{name} boosted the server!", follow: "{name} followed a channel here.", thread: "{name} started a thread.", automod: "AutoMod blocked a message.",
  poll: "A poll has closed." };
/** A system message's sentence: Discord's own words when it sent them, else Aster's for what happened. */
export function systemText(message: DiscordMessage) {
  if (message.text && (message.system === true || !SYSTEM_TEXT[String(message.system)])) return message.text;
  const sentence = SYSTEM_TEXT[String(message.system)];
  return sentence ? t(sentence, { name: message.highlight || message.author || t("Someone") }) : message.text;
}
function size(bytes?: number) {
  if (!bytes) return "";
  const units = ["B", "KB", "MB", "GB"];
  let value = bytes, unit = 0;
  while (value >= 1024 && unit < units.length - 1) { value /= 1024; unit++; }
  return value.toLocaleString(locale(), { maximumFractionDigits: unit ? 1 : 0 }) + " " + units[unit];
}

/** Reuse the same image URLs as the chat, including the picture in a link preview. */
export function messagePictures(message?: DiscordMessage): string[] {
  if (!message) return [];
  const pictures = new Set(message.images);
  for (const embed of message.embeds ?? []) {
    const url = embed.image || embed.thumbnail;
    if (url) pictures.add(url);
  }
  return [...pictures];
}

export function MessagePicture({ host, src, index, count, close }: {
  host: HTMLElement; src: string; index: number; count: number; close: () => void;
}) {
  const dialog = useRef<HTMLDivElement>(null);
  const reduced = useReducedMotion();
  const present = useIsPresent();
  useLayoutEffect(() => { if (present) dialog.current?.focus({ preventScroll: true }); }, [present]);
  return createPortal(<motion.div ref={dialog} className="dc-picture-viewer" role="dialog" aria-modal="true"
    aria-label={t("Image")} tabIndex={-1} inert={!present} onClick={close}
    initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: reduced ? 0 : .18, ease }}>
    <AnimatePresence>
      <motion.div key={src} className="dc-picture-frame"
        initial={{ opacity: 0, scale: reduced ? 1 : .96 }} animate={{ opacity: 1, scale: 1 }}
        exit={{ opacity: 0, scale: reduced ? 1 : .98 }} transition={{ duration: reduced ? 0 : screenEntryDuration, ease }}>
        <AwaitedPicture candidates={[src]} fallback={<span className="dc-shot-missing">{t("Image unavailable")}</span>} />
      </motion.div>
    </AnimatePresence>
    {count > 1 && <span className="dc-picture-count" aria-live="polite">{index + 1} / {count}</span>}
  </motion.div>, host);
}

/** Everything a message shows under its author: text with its markup, pictures, files, link previews with
    their fields, link buttons and stickers. Shared by the conversation and the lists of pins and results. */
export function MessageBody({ message, compact, onImage }: { message: DiscordMessage; compact?: boolean; onImage?: ChatProps["onImage"] }) {
  const images = message.images ?? [];
  const picture = (src: string, className: string, icon: DiscordIconName) => {
    const image = <AwaitedPicture candidates={[src]} fallback={<span className="dc-shot-missing"><Icon name={icon} /></span>} />;
    return onImage
      ? <button type="button" className={className} key={src} tabIndex={-1} aria-label={t("Enlarge image")}
          onClick={() => onImage(message.id, src)}>{image}</button>
      : <span className={className} key={src}>{image}</span>;
  };
  return <>
    {message.forwarded && <span className="dc-msg-forwarded"><Icon name="forward" />{t("Forwarded")}</span>}
    {message.text && <span className="dc-msg-text"><DiscordMarkup text={message.text} refs={message.refs} />
      {message.edited && <small className="dc-msg-edited"> {t("(edited)")}</small>}</span>}
    {!!images.length && <span className={"dc-msg-images" + (images.length > 1 ? " is-grid" : "")}>{images.slice(0, compact ? 2 : 6).map((src) =>
      picture(src, "dc-shot", "image"))}</span>}
    {message.stickers?.map((sticker) => <span key={sticker.name} className="dc-sticker" title={sticker.name}>
      {sticker.image ? <AwaitedPicture candidates={[sticker.image]} fallback={<span className="dc-shot-missing">{sticker.name}</span>} /> : sticker.name}</span>)}
    {!compact && message.embeds?.map((embed, at) => <span key={at} className={"dc-embed" + (embed.image ? " has-image" : "")} style={embed.color ? { "--dc-embed": embed.color } as React.CSSProperties : undefined}>
      <span className="dc-embed-copy">
        {(embed.provider || (!embed.author && embed.url)) && <small>{embed.provider || host(embed.url)}</small>}
        {embed.author && <span className="dc-embed-author">{embed.author}</span>}
        {embed.title && <strong className={embed.url ? "dc-link" : undefined}>{discordPlainText(embed.title)}</strong>}
        {embed.description && <span className="dc-embed-text"><DiscordMarkup text={embed.description} refs={message.refs} /></span>}
        {!!embed.fields?.length && <span className="dc-embed-fields">{embed.fields.map((field, index) =>
          <span key={index} className={"dc-embed-field" + (field.inline ? " is-inline" : "")}><strong>{discordPlainText(field.name)}</strong>
            <span><DiscordMarkup text={field.value} refs={message.refs} /></span></span>)}</span>}
        {embed.image && picture(embed.image, "dc-embed-image", embed.video ? "video" : "image")}
        {embed.footer && <small className="dc-embed-footer">{embed.footer}</small>}
      </span>
      {embed.thumbnail && !embed.image && picture(embed.thumbnail, "dc-embed-thumb", "link")}
    </span>)}
    {!compact && message.files?.map((file) => <span key={file.url} className="dc-file"><span className="dc-file-icon"><Icon name={file.video ? "video" : "file"} /></span>
      <span className="dc-file-copy"><span>{file.name}</span>{!!file.size && <small>{size(file.size)}</small>}</span></span>)}
    {!compact && !!message.links?.length && <span className="dc-msg-links" role="list">{message.links.map((link) =>
      <span key={link.url + link.label} role="listitem" className="dc-msg-link" title={link.url}><Icon name="link" />{link.label}</span>)}</span>}
  </>;
}
function replyLine(reply: NonNullable<DiscordMessage["reply"]>) {
  if (reply.deleted) return <span className="dc-msg-reply is-deleted"><span className="dc-reply-spine" aria-hidden="true" /><Icon name="reply" /><span>{t("Original message was deleted")}</span></span>;
  return <span className="dc-msg-reply"><span className="dc-reply-spine" aria-hidden="true" />
    <Icon name="reply" /><strong>@{reply.author}</strong><span>{reply.text ? discordPlainText(reply.text) : reply.attachment ? t("Click to see attachment") : ""}</span></span>;
}

export function Chat(props: ChatProps) {
  const { title, avatar, channel, status, detail, server, conversation, error, busy, pending, pinned, canPin, inCall, side, sheet, menuFor, viewport } = props;
  const messages: (DiscordMessage & { pending?: boolean })[] = [...(conversation?.messages ?? []),
    ...pending.map((entry) => ({ id: "pending:" + entry.at, author: "", text: entry.text, mine: true, time: new Date(entry.at).toISOString(), pending: true }))];
  const self = conversation?.messages.find((message) => message.mine);
  const canSend = !!conversation?.canSend && !busy;
  return <>
    <header className="dc-chat-head">
      {channel ? <span className="dc-hash is-title" aria-hidden="true">#</span> : <Avatar name={title} src={avatar} size="lg" status={status} />}
      <span className="dc-chat-title"><strong>{title}</strong>{(channel ? server : detail) && <small>{channel ? server : detail}</small>}</span>
      <span className="dc-chat-tools">
        {channel ? <>
          <Tool id="threads" icon="threads" label={side?.kind === "threads" ? "Close threads" : "Threads"} on={side?.kind === "threads"} onClick={props.onThreads} />
          <Tool id="notify" icon="bell" label="Notification settings" onClick={props.onNotify} />
          <Tool id="pins" icon="pins" label={side?.kind === "pins" ? "Close pinned messages" : "Pinned messages"} on={side?.kind === "pins"} onClick={props.onPins} />
          <Tool id="search" icon="search" label={side?.kind === "search" ? "Close search" : "Search"} on={side?.kind === "search"} onClick={props.onSearch} />
        </> : <>
          <Tool id="call" icon="phone" label="Start voice call" disabled={busy || inCall || !conversation?.canCall} onClick={props.onCall} />
          <Tool id="pins" icon="pins" label={side?.kind === "pins" ? "Close pinned messages" : "Pinned messages"} on={side?.kind === "pins"} onClick={props.onPins} />
          <Tool id="add-friends" icon="user-add" label="Add friends to DM" onClick={props.onAddFriends} />
          <Tool id="profile" icon="profile" label={side?.kind === "profile" ? "Hide user profile" : "Show user profile"} on={side?.kind === "profile"} onClick={props.onProfile} />
          <Tool id="search" icon="search" label={side?.kind === "search" ? "Close search" : "Search"} on={side?.kind === "search"} onClick={props.onSearch} />
          {canPin && <Tool id="pin" icon="pin" label={pinned ? "Unpin conversation" : "Pin conversation"} on={pinned} onClick={props.onPin} />}
        </>}
      </span>
    </header>
    {side?.kind === "profile" ? <SetupScroll label={t("User profile")} frameClassName="is-panel-list dc-messages-frame" className="dc-messages dc-pins dc-profile-side">
      <ProfileCard title={title} avatar={avatar} status={status} detail={detail} profile={side.profile} />
    </SetupScroll> : side ? <SetupScroll label={t(SIDE_TITLES[side.kind])} frameClassName="is-panel-list dc-messages-frame" className="dc-messages dc-pins">
      <h2 className="dc-pins-title"><span className="dc-pins-icon"><Icon name={side.kind === "pins" ? "pins" : side.kind === "search" ? "search" : "threads"} /></span>
        {side.kind === "search" && side.query ? t("Results for «{query}»", { query: side.query }) : t(SIDE_TITLES[side.kind])}
        {side.kind === "search" && side.messages && side.total !== undefined && <small className="dc-pins-count">{t("{count} results", { count: side.total })}</small>}</h2>
      {side.error && (side.kind === "threads" ? !side.threads : !side.messages) ? <div className="dc-chat-state">
        <AsterState kind="error" compact title={t(side.error)} actions={props.onSideRetry && <SetupAction compact data-dc-item data-dc-key="side-retry" data-dc-entry=""
          data-dc-hint="Try again" onClick={props.onSideRetry}>{t("Try again")}</SetupAction>} /></div>
        : (side.kind === "threads" ? side.threads : side.messages) === null ? <div className="dc-chat-state" tabIndex={-1} data-dc-item data-dc-key="side-wait"><AsterLoader variant="block" delay={200} /></div>
        : side.kind === "threads" ? (!side.threads!.length ? <div className="dc-chat-state"><AsterState kind="empty" compact title={t("No threads")} body={t("Threads of this channel show here.")} /></div>
          : side.threads!.map((thread) => <button key={thread.id} type="button" className={"dc-pin is-thread" + (thread.archived ? " is-archived" : "")} data-dc-item data-dc-key={"thread:" + thread.id}
            data-dc-hint="Open thread" onClick={() => props.onOpenThread(thread.id, thread.name)}><span className="dc-thread-icon"><Icon name="threads" /></span>
            <span className="dc-pin-copy"><strong>{thread.name}</strong>{(thread.count !== undefined || thread.archived) && <small>{[thread.count !== undefined ? t("{count} messages", { count: thread.count }) : "",
              thread.archived ? t("Archived") : ""].filter(Boolean).join(" · ")}</small>}</span></button>))
        : !side.messages!.length ? <div className="dc-chat-state"><AsterState kind="empty" compact title={t(side.kind === "pins" ? "No pinned messages" : "No results")}
          body={t(side.kind === "search" ? "Try other words." : channel ? "Pinned messages of this channel show here." : "Pinned messages of this conversation show here.")} /></div>
        : side.messages!.map((item) => <button key={item.id} type="button" className="dc-pin is-result" data-dc-item data-dc-key={(side.kind === "search" ? "found:" : "pin:") + item.id}
            data-dc-hint="Go to message" onClick={() => props.onJump(item.id)}>
            <Avatar name={item.author || "?"} src={item.avatar} size="md" />
            <span className="dc-pin-copy">
              <span className="dc-msg-meta"><strong>{item.author}</strong><time dateTime={item.time}>{stamp(item.time)}</time></span>
              <MessageBody message={item} compact />
              {!item.text && !item.images?.length && !!(item.files?.length || item.embeds?.length) && <span className="dc-msg-text">{item.files?.[0]?.name ?? item.embeds?.[0]?.title ?? ""}</span>}
            </span>
          </button>)}
    </SetupScroll> : <SetupScroll label={title} frameClassName="is-panel-list dc-messages-frame" className="dc-messages" viewportRef={viewport}>
      {error && !conversation ? <div className="dc-chat-state">
        <AsterState kind="error" compact title={t(error)} actions={<SetupAction compact data-dc-item data-dc-key="retry" data-dc-entry=""
          data-dc-hint="Try again" onClick={props.onRetry}>{t("Try again")}</SetupAction>} />
      </div> : !conversation ? <ChatSkeleton /> : !messages.length ? <div className="dc-chat-state">
        <div className="dc-chat-welcome">{channel ? <span className="dc-hash is-welcome" aria-hidden="true">#</span> : <Avatar name={title} src={avatar} size="xl" />}
          <h2>{channel ? t("Welcome to #{name}!", { name: title }) : title}</h2>
          <p>{channel ? t("This is the start of the #{name} channel.", { name: title }) : t("This is the beginning of your direct message history with {name}.", { name: title })}</p></div>
      </div> : <div className="dc-log">{messages.map((message, index) => {
        const previous = messages[index - 1];
        const newDay = !previous || (dayKey(message.time) && dayKey(previous.time) && dayKey(message.time) !== dayKey(previous.time));
        const author = message.pending ? self?.author || t("You") : message.author;
        const previousAuthor = previous && (previous.pending ? self?.author || t("You") : previous.author);
        // A reply or a system message always starts anew, as in Discord.
        const head = newDay || !previous || !!message.reply || !!previous.system || previousAuthor !== author
          || (!!message.time && !!previous.time && Date.parse(message.time) - Date.parse(previous.time) > GROUP_GAP);
        const face = message.pending ? self?.avatar : message.avatar;
        const separator = newDay && index > 0 && dayLabel(message.time) && <div className="dc-day" role="separator"><span>{dayLabel(message.time)}</span></div>;
        if (message.system) {
          const name = message.highlight;
          const line = systemText(message);
          const at = name ? line.indexOf(name) : -1;
          return <div key={message.id} className="dc-log-entry">
            {separator}
            <article className={"dc-msg is-system is-head" + (menuFor === message.id ? " is-menu" : "")} tabIndex={-1} data-dc-item data-dc-key={"msg:" + message.id}
              data-dc-hint="Message options" data-dc-message={message.id} aria-label={line}>
              <span className="dc-msg-gutter"><span className="dc-system-arrow"><Icon name="arrow" /></span></span>
              <span className="dc-msg-body">
                <span className="dc-system-line">{at >= 0 ? <>{line.slice(0, at)}<strong>{name}</strong>{line.slice(at + name!.length)}</> : line}
                  {" "}<time dateTime={message.time}>{stamp(message.time)}</time></span>
              </span>
            </article>
            {message.wave && <div className="dc-reactions is-wave"><SetupAction compact className="dc-wave" data-dc-item data-dc-key={"wave:" + message.id}
              data-dc-hint="Wave" onClick={() => props.onWave(message)}><span className="dc-wave-sticker" aria-hidden="true">👋</span>{t("Wave to say hi!")}</SetupAction></div>}
          </div>;
        }
        return <div key={message.id} className="dc-log-entry">
          {separator}
          <article className={"dc-msg" + (head ? " is-head" : "") + (message.pending ? " is-pending" : "") + (menuFor === message.id ? " is-menu" : "")}
            tabIndex={-1} data-dc-item={message.pending ? undefined : ""} data-dc-key={"msg:" + message.id} data-dc-hint="Message options" data-dc-message={message.id}
            aria-label={author + ", " + stamp(message.time) + ": " + (message.text ? discordPlainText(message.text, message.refs) : t("Image"))}>
            {message.reply && replyLine(message.reply)}
            <span className="dc-msg-gutter">{head ? <Avatar name={author || "?"} src={face} size="md" /> : <time>{clock(message.time)}</time>}</span>
            <span className="dc-msg-body">
              {head && <span className="dc-msg-meta"><strong>{author}</strong>{message.bot && <span className="dc-bot-tag">{t("APP")}</span>}<time dateTime={message.time}>{stamp(message.time)}</time></span>}
              <MessageBody message={message} onImage={props.onImage} />
            </span>
          </article>
          {(!!message.reactions?.length || menuFor === message.id) && !message.pending && <div className="dc-reactions" role="group" aria-label={t("Reactions")}>
            {message.reactions?.map((reaction) => <button key={reaction.emoji} type="button" className={"dc-reaction" + (reaction.me ? " is-mine" : "")}
              aria-pressed={!!reaction.me} data-dc-item data-dc-key={"react:" + message.id + ":" + reaction.emoji}
              data-dc-hint={reaction.me ? "Remove reaction" : "Add reaction"}
              aria-label={t("{emoji}: {count}", { emoji: reaction.emoji, count: reaction.count })}
              onClick={() => props.onReact(message.id, reaction.key ?? reaction.emoji)}>
              {reaction.image ? <span className="dc-reaction-image"><AwaitedPicture candidates={[reaction.image]} fallback={<span>{reaction.emoji}</span>} /></span>
                : <span className="dc-reaction-emoji">{reaction.emoji}</span>}
              <span className="dc-reaction-count">{reaction.count}</span>
            </button>)}
            {!!message.reactions?.length && <button type="button" className="dc-reaction is-add" data-dc-item data-dc-key={"react-add:" + message.id} data-dc-hint="Add reaction"
              aria-label={t("Add reaction")} onClick={() => props.onAddReaction(message.id)}><span className="dc-reaction-plus"><Icon name="smile" /></span></button>}
          </div>}
        </div>;
      })}</div>}
    </SetupScroll>}
    {props.context && !side && !sheet && <div className="dc-context-bar"><span><Icon name="arrow" />{t("You’re viewing older messages")}</span>
      <SetupAction compact data-dc-item data-dc-key="present" data-dc-hint="Jump to present" onClick={props.onPresent}>{t("Jump to present")}</SetupAction></div>}
    {sheet ? <ActionSheet sheet={sheet} /> : !side && <footer className="dc-compose-bar">
      {conversation?.replying && <div className="dc-replying">
        <Icon name="reply" /><span>{conversation.replying}</span>
        <button type="button" className="dc-tool is-small" data-dc-item data-dc-key="reply-cancel" data-dc-hint="Cancel reply" aria-label={t("Cancel reply")}
          onClick={props.onCancelReply}><Icon name="close" /></button>
      </div>}
      <div className="dc-compose-row">
        <button type="button" className="dc-compose" data-dc-item data-dc-key="compose" data-dc-entry data-dc-hint="Write a message"
          aria-disabled={!canSend} onClick={() => { if (canSend) props.onWrite(); }}>
          <span className="dc-compose-icon"><Icon name="message" /></span>
          <span className="dc-compose-text">{t(channel ? "Message #{name}" : "Message @{name}", { name: title })}</span>
          {busy && <AsterLoader variant="inline" decorative />}
        </button>
        <Tool id="gif" icon="gif" label="GIF" disabled={!canSend} onClick={() => { if (canSend) props.onGifs(); }} />
        <Tool id="emoji" icon="smile" label="Emoji" disabled={!canSend} onClick={() => { if (canSend) props.onEmoji(); }} />
      </div>
      <div className="dc-chips" role="group" aria-label={t("Quick replies")}>
        {QUICK_REPLIES.map((text, index) => <button key={text} type="button" className="dc-chip" data-dc-item data-dc-key={"chip:" + index} data-dc-hint="Send"
          aria-disabled={!canSend} onClick={() => { if (canSend) props.onReply(t(text)); }}>{t(text)}</button>)}
      </div>
      <p className="dc-typing" aria-live="polite">{conversation?.typing && <><span className="dc-typing-dots" aria-hidden="true"><i /><i /><i /></span>{conversation.typing}</>}</p>
    </footer>}
  </>;
}
