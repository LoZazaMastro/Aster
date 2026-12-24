import { useId } from "react";
import { siDiscord } from "simple-icons";
import { AwaitedPicture } from "./SpotifyArtwork";
import type { DiscordStatus } from "../discord";
import { locale, t } from "../i18n";
import { discordElapsed, discordSpotlight } from "../discordContacts";
import "./discord-parts.css";

/** «25 min», «1 h 40 min»: how long a friend's game has been running. */
export function discordElapsedText(since: number) {
  const { hours, minutes } = discordElapsed(since);
  return hours ? t("{h} h {m} min", { h: hours, m: minutes }) : t("{n} min", { n: minutes });
}
/** «3 hr. ago», «yesterday»: when Discord last saw a friend play. */
export function discordAgoText(at: number) {
  const ago = Math.max(0, Math.floor((Date.now() - at) / 60000));
  return new Intl.RelativeTimeFormat(locale(), { numeric: "auto", style: "short" })
    .format(ago < 60 ? -ago : ago < 1440 ? -Math.floor(ago / 60) : -Math.floor(ago / 1440), ago < 60 ? "minute" : ago < 1440 ? "hour" : "day");
}
/** The game line of a friend in a list: «Playing X · 25 min», else «Played recently: Y · 2 hr. ago». */
export function discordGameLine(entry: Parameters<typeof discordSpotlight>[0]) {
  const { playing, recent, since, platform, icon } = discordSpotlight(entry);
  const console_ = platform === "xbox" ? "Xbox" : platform === "playstation" ? "PlayStation" : "";
  if (playing) return { text: [t("Playing {name}", { name: playing }), console_, since && discordElapsedText(since)].filter(Boolean).join(" · "), icon, live: true };
  if (recent) return { text: t("Played recently: {name}", { name: recent.name }) + " · " + discordAgoText(recent.at), icon, live: false };
}

/* Pieces shared by the Discord tab and the Control Center's Discord widget: filled icons drawn
   for Aster (Discord's own are not copied), avatars that wait with the loading waves, presence. */

const ACTIVITY = /^(playing|listening|watching|streaming|competing|sta giocando|gioca a|sta ascoltando|ascolta|sta guardando|guarda|in diretta|joue|écoute|regarde|en direct|participe|spielt|hört|schaut|streamt|jugando|escuchando|viendo|transmitiendo|compitiendo|играет|слушает|смотрит|стримит|соревнуется)\s/i;
/** What Discord writes under a name when someone plays, listens or watches; undefined for a plain status. */
export function activityOf(entry: { detail?: string; gameName?: string; status?: DiscordStatus }) {
  if (entry.status === "offline") return;
  const game = entry.gameName?.trim();
  if (game) return t("Playing {name}", { name: game });
  const text = entry.detail?.replace(/\s+/g, " ").trim();
  if (!text || !ACTIVITY.test(text)) return;
  // Discord may concatenate the collapsed activity with a copy in its hover
  // list. Split only on a proven duplicate, never on a '+' in the title.
  const more = /\s*\+\s*\d{1,2}\s*/.exec(text);
  if (more) {
    const first = text.slice(0, more.index).trim();
    const tail = text.slice(more.index + more[0].length).trim();
    const title = first.replace(/^(?:playing|sta giocando a|gioca a|joue à|spielt|jugando a|играет в)\s+/i, "");
    if (title && (tail.startsWith(first) || tail.startsWith(title))) return first;
  }
  return text;
}

export type DiscordIconName = "mic" | "mic-off" | "headphones" | "headphones-off" | "hangup" | "phone" | "speaker" | "pin" | "message" | "user" | "signal" | "gamepad" | "image"
  | "calendar" | "eye" | "globe" | "keyboard" | "settings" | "at" | "threads" | "video" | "arrow" | "edit" | "trash" | "unread" | "logout" | "pins" | "reply" | "copy" | "smile" | "file" | "link" | "users" | "bell" | "shield" | "palette" | "check" | "close" | "folder"
  | "search" | "user-add" | "profile" | "gif" | "forward" | "star" | "bell-off" | "stage" | "forum" | "megaphone" | "lock";
const PATHS: Record<string, string> = {
  mic: "M12 2a3.5 3.5 0 0 0-3.5 3.5v6a3.5 3.5 0 0 0 7 0v-6A3.5 3.5 0 0 0 12 2ZM5.5 10.5a1 1 0 0 1 1 1 5.5 5.5 0 0 0 11 0 1 1 0 1 1 2 0 7.5 7.5 0 0 1-6.5 7.43V21h2.5a1 1 0 1 1 0 2h-7a1 1 0 1 1 0-2H11v-2.07a7.5 7.5 0 0 1-6.5-7.43 1 1 0 0 1 1-1Z",
  headphones: "M12 3a9 9 0 0 0-9 9v5.5A2.5 2.5 0 0 0 5.5 20H7a1 1 0 0 0 1-1v-5a1 1 0 0 0-1-1H5v-1a7 7 0 0 1 14 0v1h-2a1 1 0 0 0-1 1v5a1 1 0 0 0 1 1h1.5a2.5 2.5 0 0 0 2.5-2.5V12a9 9 0 0 0-9-9Z",
  hangup: "M12 8.5c-3.9 0-7.4 1.2-9.4 3.2a1.5 1.5 0 0 0 0 2.1l1.7 1.7a1.5 1.5 0 0 0 1.9.2l2.2-1.4a1.5 1.5 0 0 0 .7-1.3v-1.5c.9-.3 1.9-.4 2.9-.4s2 .1 2.9.4V13a1.5 1.5 0 0 0 .7 1.3l2.2 1.4a1.5 1.5 0 0 0 1.9-.2l1.7-1.7a1.5 1.5 0 0 0 0-2.1c-2-2-5.5-3.2-9.4-3.2Z",
  phone: "M7.1 2.6a1.5 1.5 0 0 1 1.7.7l1.7 3a1.5 1.5 0 0 1-.3 1.8L8.7 9.5a11.5 11.5 0 0 0 5.8 5.8l1.4-1.5a1.5 1.5 0 0 1 1.8-.3l3 1.7a1.5 1.5 0 0 1 .7 1.7l-.6 2.3A2.5 2.5 0 0 1 18.4 21C10.2 20.6 3.4 13.8 3 5.6a2.5 2.5 0 0 1 1.8-2.4Z",
  speaker: "M11 4.6v14.8a1 1 0 0 1-1.7.7L5.7 16H3.5A1.5 1.5 0 0 1 2 14.5v-5A1.5 1.5 0 0 1 3.5 8h2.2l3.6-4.1a1 1 0 0 1 1.7.7ZM15.2 8.3a1 1 0 0 1 1.4.1 5.5 5.5 0 0 1 0 7.2 1 1 0 1 1-1.5-1.3 3.5 3.5 0 0 0 0-4.6 1 1 0 0 1 .1-1.4ZM18.1 5.4a1 1 0 0 1 1.4 0 9.5 9.5 0 0 1 0 13.2 1 1 0 0 1-1.4-1.4 7.5 7.5 0 0 0 0-10.4 1 1 0 0 1 0-1.4Z",
  pin: "M15.1 2.4a1.5 1.5 0 0 1 2.1 0l4.4 4.4a1.5 1.5 0 0 1 0 2.1l-1.1 1.1a1.5 1.5 0 0 1-1.6.3l-3.2 3.2.4 3.3a1.5 1.5 0 0 1-.4 1.2l-.9.9a1.5 1.5 0 0 1-2.1 0l-3-3-4.4 4.4a1 1 0 0 1-1.4-1.4l4.4-4.4-3-3a1.5 1.5 0 0 1 0-2.1l.9-.9a1.5 1.5 0 0 1 1.2-.4l3.3.4 3.2-3.2a1.5 1.5 0 0 1 .3-1.6Z",
  message: "M12 3c5 0 9 3.6 9 8.1s-4 8.1-9 8.1c-1 0-2-.1-3-.4l-4 1.6a.8.8 0 0 1-1.1-.9l.8-3.3A7.7 7.7 0 0 1 3 11.1C3 6.6 7 3 12 3Z",
  user: "M12 3a4.6 4.6 0 1 1 0 9.2A4.6 4.6 0 0 1 12 3ZM4.1 19.6c.7-3.8 4-6.1 7.9-6.1s7.2 2.3 7.9 6.1a1.2 1.2 0 0 1-1.2 1.4H5.3a1.2 1.2 0 0 1-1.2-1.4Z",
  signal: "M4 15.5A1.5 1.5 0 0 1 5.5 14h1A1.5 1.5 0 0 1 8 15.5v3A1.5 1.5 0 0 1 6.5 20h-1A1.5 1.5 0 0 1 4 18.5ZM10 10.5A1.5 1.5 0 0 1 11.5 9h1a1.5 1.5 0 0 1 1.5 1.5v8a1.5 1.5 0 0 1-1.5 1.5h-1a1.5 1.5 0 0 1-1.5-1.5ZM16 5.5A1.5 1.5 0 0 1 17.5 4h1A1.5 1.5 0 0 1 20 5.5v13a1.5 1.5 0 0 1-1.5 1.5h-1a1.5 1.5 0 0 1-1.5-1.5Z",
  gamepad: "M12 5h3.5a5 5 0 0 1 0 10h-5.5l-4.015 4.227a2.3 2.3 0 0 1 -3.923 -2.035l1.634 -8.173a5 5 0 0 1 4.904 -4.019h3.4 M14 15l4.07 4.284a2.3 2.3 0 0 0 3.925 -2.023l-1.6 -8.232 M8 9v2 M7 10h2 M14 10h2",
  calendar: "M7 2a1 1 0 0 1 1 1v1h8V3a1 1 0 1 1 2 0v1h1a3 3 0 0 1 3 3v12a3 3 0 0 1-3 3H5a3 3 0 0 1-3-3V7a3 3 0 0 1 3-3h1V3a1 1 0 0 1 1-1ZM4 10v9a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1v-9Zm3 2h3v3H7Z",
  eye: "M12 5c5 0 8.9 3.4 10.3 6.3a1.6 1.6 0 0 1 0 1.4C20.9 15.6 17 19 12 19S3.1 15.6 1.7 12.7a1.6 1.6 0 0 1 0-1.4C3.1 8.4 7 5 12 5Zm0 3.5a3.5 3.5 0 1 0 0 7 3.5 3.5 0 0 0 0-7Z",
  globe: "M12 2.5a9.5 9.5 0 1 1 0 19 9.5 9.5 0 0 1 0-19ZM9.6 5a12.6 12.6 0 0 0-1.5 6H5a7.5 7.5 0 0 1 4.6-6Zm4.8 0A7.5 7.5 0 0 1 19 11h-3.1a12.6 12.6 0 0 0-1.5-6ZM12 4.8c.9 1.1 1.8 3.3 1.9 6.2h-3.8c.1-2.9 1-5.1 1.9-6.2ZM5 13h3.1c.1 2.3.6 4.4 1.5 6A7.5 7.5 0 0 1 5 13Zm5.1 0h3.8c-.1 2.9-1 5.1-1.9 6.2-.9-1.1-1.8-3.3-1.9-6.2Zm5.8 0H19a7.5 7.5 0 0 1-4.6 6c.9-1.6 1.4-3.7 1.5-6Z",
  keyboard: "M4 5h16a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2Zm2 4a1 1 0 1 0 0 2 1 1 0 0 0 0-2Zm4 0a1 1 0 1 0 0 2 1 1 0 0 0 0-2Zm4 0a1 1 0 1 0 0 2 1 1 0 0 0 0-2Zm4 0a1 1 0 1 0 0 2 1 1 0 0 0 0-2ZM7 14a1 1 0 1 0 0 2h10a1 1 0 1 0 0-2Z",
  settings: "M10.3 2.5h3.4l.5 2.4a7.6 7.6 0 0 1 1.9 1.1l2.3-.8 1.7 3-1.8 1.6a7.7 7.7 0 0 1 0 2.2l1.8 1.6-1.7 3-2.3-.8a7.6 7.6 0 0 1-1.9 1.1l-.5 2.4h-3.4l-.5-2.4a7.6 7.6 0 0 1-1.9-1.1l-2.3.8-1.7-3 1.8-1.6a7.7 7.7 0 0 1 0-2.2L3.9 8.2l1.7-3 2.3.8a7.6 7.6 0 0 1 1.9-1.1ZM12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6Z",
  at: "M12 2.5a9.5 9.5 0 0 1 9.5 9.5v1.2a3.3 3.3 0 0 1-6 1.9A4.5 4.5 0 1 1 16.5 12v1.2a1.3 1.3 0 0 0 2.6 0V12a7.1 7.1 0 1 0-3.2 6 1 1 0 1 1 1.1 1.7A9.5 9.5 0 1 1 12 2.5Zm0 7a2.5 2.5 0 1 0 0 5 2.5 2.5 0 0 0 0-5Z",
  threads: "M5 3h9a3 3 0 0 1 3 3v5a3 3 0 0 1-3 3H9.4l-3.6 2.9A.8.8 0 0 1 4.5 16.3V14.6A3 3 0 0 1 2 11.6V6a3 3 0 0 1 3-3Zm14 5.2a3 3 0 0 1 3 3v5.3a3 3 0 0 1-2 2.8v1.5a.8.8 0 0 1-1.3.6L15.4 19H12a3 3 0 0 1-2.8-2h5.3a4.5 4.5 0 0 0 4.5-4.5Z",
  video: "M4.5 5h9A2.5 2.5 0 0 1 16 7.5v1.7l3.8-2.5A1.3 1.3 0 0 1 22 7.8v8.4a1.3 1.3 0 0 1-2.2 1.1L16 14.8v1.7a2.5 2.5 0 0 1-2.5 2.5h-9A2.5 2.5 0 0 1 2 16.5v-9A2.5 2.5 0 0 1 4.5 5Z",
  arrow: "M13.3 5.3a1 1 0 0 1 1.4 0l6 6a1 1 0 0 1 0 1.4l-6 6a1 1 0 1 1-1.4-1.4l4.3-4.3H4a1 1 0 1 1 0-2h13.6l-4.3-4.3a1 1 0 0 1 0-1.4Z",
  edit: "M15.6 3.6a2.2 2.2 0 0 1 3.1 0l1.7 1.7a2.2 2.2 0 0 1 0 3.1L9.3 19.5a2 2 0 0 1-.9.5l-4.2 1.1a.9.9 0 0 1-1.1-1.1l1.1-4.2a2 2 0 0 1 .5-.9Z",
  trash: "M9 2h6a1 1 0 0 1 1 1v1h4a1 1 0 1 1 0 2h-1l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6H4a1 1 0 0 1 0-2h4V3a1 1 0 0 1 1-1Zm1 7a1 1 0 0 0-1 1v7a1 1 0 1 0 2 0v-7a1 1 0 0 0-1-1Zm4 0a1 1 0 0 0-1 1v7a1 1 0 1 0 2 0v-7a1 1 0 0 0-1-1Z",
  unread: "M4 5h16a2 2 0 0 1 2 2v1.2l-9.4 5.3a1.2 1.2 0 0 1-1.2 0L2 8.2V7a2 2 0 0 1 2-2Zm-2 5.5 8.4 4.7a3.2 3.2 0 0 0 3.2 0L22 10.5V17a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2Z",
  logout: "M5 3h7a2 2 0 0 1 2 2v3a1 1 0 1 1-2 0V5H5v14h7v-3a1 1 0 1 1 2 0v3a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2Zm11.3 5.3a1 1 0 0 1 1.4 0l3 3a1 1 0 0 1 0 1.4l-3 3a1 1 0 1 1-1.4-1.4l1.3-1.3H10a1 1 0 1 1 0-2h7.6l-1.3-1.3a1 1 0 0 1 0-1.4Z",
  pins: "M7 3h10a2 2 0 0 1 2 2v15.2a.8.8 0 0 1-1.3.6L12 16.6l-5.7 4.2A.8.8 0 0 1 5 20.2V5a2 2 0 0 1 2-2Z",
  reply: "M9.3 5.3a1 1 0 0 1 0 1.4L6.4 9.6H13a7 7 0 0 1 7 7V19a1 1 0 1 1-2 0v-2.4a5 5 0 0 0-5-5H6.4l2.9 2.9a1 1 0 1 1-1.4 1.4L3.3 11.3a1 1 0 0 1 0-1.4l4.6-4.6a1 1 0 0 1 1.4 0Z",
  copy: "M9 3h9a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2h-1V9a3 3 0 0 0-3-3H7V5a2 2 0 0 1 2-2ZM6 8h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-9a2 2 0 0 1 2-2Z",
  smile: "M12 2.5a9.5 9.5 0 1 1 0 19 9.5 9.5 0 0 1 0-19ZM8.6 8.2a1.4 1.4 0 1 0 0 2.8 1.4 1.4 0 0 0 0-2.8Zm6.8 0a1.4 1.4 0 1 0 0 2.8 1.4 1.4 0 0 0 0-2.8ZM7.3 13.4a1 1 0 0 0-.8 1.5 6.3 6.3 0 0 0 11 0 1 1 0 0 0-.8-1.5Z",
  file: "M6 2h7.2a2 2 0 0 1 1.4.6l4.8 4.8a2 2 0 0 1 .6 1.4V20a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2Zm7 1.8V8a1 1 0 0 0 1 1h4.2Z",
  link: "M10.6 6.3 12 4.9a5 5 0 0 1 7.1 7.1l-2.8 2.8a5 5 0 0 1-7.1 0 1 1 0 0 1 1.4-1.4 3 3 0 0 0 4.3 0l2.8-2.8a3 3 0 0 0-4.3-4.3L12 7.7a1 1 0 0 1-1.4-1.4Zm2.8 11.4L12 19.1A5 5 0 0 1 4.9 12l2.8-2.8a5 5 0 0 1 7.1 0 1 1 0 1 1-1.4 1.4 3 3 0 0 0-4.3 0L6.3 13.4a3 3 0 0 0 4.3 4.3l1.4-1.4a1 1 0 0 1 1.4 1.4Z",
  users: "M9 4a4 4 0 1 1 0 8 4 4 0 0 1 0-8Zm7.5 1a3.2 3.2 0 1 1 0 6.4 3.2 3.2 0 0 1 0-6.4ZM2 19.3C2.6 15.8 5.4 14 9 14s6.4 1.8 7 5.3a1.2 1.2 0 0 1-1.2 1.7H3.2A1.2 1.2 0 0 1 2 19.3Zm15.9 1.7a3 3 0 0 0 .1-1c-.2-2.2-1.1-4-2.6-5.2l1.1-.1c3 0 5.2 1.5 5.7 4.6a1.2 1.2 0 0 1-1.2 1.7Z",
  bell: "M12 2a6.5 6.5 0 0 1 6.5 6.5v3.9l1.6 2.9A1.2 1.2 0 0 1 19 17H5a1.2 1.2 0 0 1-1-1.7l1.5-2.9V8.5A6.5 6.5 0 0 1 12 2Zm-2.8 16.5h5.6a2.8 2.8 0 0 1-5.6 0Z",
  shield: "M11.4 2.2a1.5 1.5 0 0 1 1.2 0l7 3a1.5 1.5 0 0 1 .9 1.4v4.6c0 5-3.2 8.6-7.9 10.6a1.5 1.5 0 0 1-1.2 0C6.7 19.8 3.5 16.2 3.5 11.2V6.6a1.5 1.5 0 0 1 .9-1.4Z",
  palette: "M12 2.5c5.2 0 9.5 3.8 9.5 8.6 0 3.1-2.5 5.1-5.3 5.1h-1.6a1.4 1.4 0 0 0-1 2.4c.9 1 .3 2.9-1.6 2.9a9.5 9.5 0 0 1 0-19ZM7.5 9.5a1.5 1.5 0 1 0 0 3 1.5 1.5 0 0 0 0-3Zm3-4a1.5 1.5 0 1 0 0 3 1.5 1.5 0 0 0 0-3Zm5 1a1.5 1.5 0 1 0 0 3 1.5 1.5 0 0 0 0-3Z",
  check: "M20.2 6.3a1.2 1.2 0 0 1 0 1.7l-10 10a1.2 1.2 0 0 1-1.7 0l-4.7-4.7a1.2 1.2 0 1 1 1.7-1.7l3.8 3.9 9.2-9.2a1.2 1.2 0 0 1 1.7 0Z",
  close: "M6.2 4.5 12 10.3l5.8-5.8a1.2 1.2 0 1 1 1.7 1.7L13.7 12l5.8 5.8a1.2 1.2 0 1 1-1.7 1.7L12 13.7l-5.8 5.8a1.2 1.2 0 1 1-1.7-1.7l5.8-5.8-5.8-5.8a1.2 1.2 0 1 1 1.7-1.7Z",
  folder: "M4 4h5.2a2 2 0 0 1 1.5.7L12.3 6.5H20a2 2 0 0 1 2 2V18a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2Z",
  search: "M10.5 3a7.5 7.5 0 0 1 6 12l4.2 4.3a1 1 0 0 1-1.4 1.4L15 16.5A7.5 7.5 0 1 1 10.5 3Zm0 2a5.5 5.5 0 1 0 0 11 5.5 5.5 0 0 0 0-11Z",
  "user-add": "M9.5 3a4.3 4.3 0 1 1 0 8.6 4.3 4.3 0 0 1 0-8.6ZM2.3 19.4C3 15.8 6 13.6 9.5 13.6c1.6 0 3 .4 4.2 1.2a5.5 5.5 0 0 0 .8 6.2H3.4a1.2 1.2 0 0 1-1.1-1.6ZM18.5 13a1 1 0 0 1 1 1v2h2a1 1 0 1 1 0 2h-2v2a1 1 0 1 1-2 0v-2h-2a1 1 0 1 1 0-2h2v-2a1 1 0 0 1 1-1Z",
  profile: "M12 2.5a9.5 9.5 0 1 1 0 19 9.5 9.5 0 0 1 0-19Zm0 3.5a3.5 3.5 0 1 0 0 7 3.5 3.5 0 0 0 0-7Zm0 8.8c-2.5 0-4.6 1.1-5.6 2.9a7.5 7.5 0 0 0 11.2 0c-1-1.8-3.1-2.9-5.6-2.9Z",
  gif: "M5 4h14a3 3 0 0 1 3 3v10a3 3 0 0 1-3 3H5a3 3 0 0 1-3-3V7a3 3 0 0 1 3-3Zm3.2 4.5A3.5 3.5 0 1 0 11 14v-2.3H8.5a.8.8 0 0 0 0 1.6h.8a1.9 1.9 0 1 1-.9-3.3 1.8 1.8 0 0 1 1 .5.8.8 0 1 0 1.2-1.1 3.4 3.4 0 0 0-2.4-.9Zm5.3.1a.8.8 0 0 0-.8.8v5.2a.8.8 0 0 0 1.6 0V9.4a.8.8 0 0 0-.8-.8Zm2.7 0a.8.8 0 0 0-.8.8v5.2a.8.8 0 0 0 1.6 0v-1.8h2a.8.8 0 0 0 0-1.6h-2v-1h2.4a.8.8 0 0 0 0-1.6Z",
  forward: "M14.7 5.3a1 1 0 0 0 0 1.4l2.9 2.9H11a7 7 0 0 0-7 7V19a1 1 0 1 0 2 0v-2.4a5 5 0 0 1 5-5h6.6l-2.9 2.9a1 1 0 1 0 1.4 1.4l4.6-4.6a1 1 0 0 0 0-1.4l-4.6-4.6a1 1 0 0 0-1.4 0Z",
  star: "M12 2.8a1 1 0 0 1 .9.6l2.2 4.6 5 .7a1 1 0 0 1 .6 1.7l-3.7 3.6.9 5a1 1 0 0 1-1.5 1.1L12 17.7l-4.4 2.4a1 1 0 0 1-1.5-1.1l.9-5-3.7-3.6a1 1 0 0 1 .6-1.7l5-.7 2.2-4.6a1 1 0 0 1 .9-.6Z",
  stage: "M12 2.5a5 5 0 0 1 5 5v1a5 5 0 0 1-10 0v-1a5 5 0 0 1 5-5ZM4 13.5a1 1 0 0 1 1 1 7 7 0 0 0 14 0 1 1 0 1 1 2 0 9 9 0 0 1-8 8.94V22a1 1 0 1 1-2 0v-.56a9 9 0 0 1-8-8.94 1 1 0 0 1 1-1Zm4.5.2a1 1 0 0 1 1.3.5 2.6 2.6 0 0 0 4.4 0 1 1 0 1 1 1.8.9 4.6 4.6 0 0 1-8 0 1 1 0 0 1 .5-1.4Z",
  forum: "M4 3h11a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2H9l-4 3.2A.8.8 0 0 1 3.7 16.6V14A2 2 0 0 1 2 12V5a2 2 0 0 1 2-2Zm2 4a1 1 0 0 0 0 2h7a1 1 0 1 0 0-2Zm13 2h1a2 2 0 0 1 2 2v7a2 2 0 0 1-1.7 2v2.6a.8.8 0 0 1-1.3.6L16 20h-5a2 2 0 0 1-2-2v-2h6a4 4 0 0 0 4-4Z",
  megaphone: "M19 3.5a1 1 0 0 1 1.5.87v13.26A1 1 0 0 1 19 18.5L14 15H8.5l1.3 4.6A1 1 0 0 1 8.8 21H7a1 1 0 0 1-1-.73L4.3 14.6A3.5 3.5 0 0 1 5.5 8H14ZM21.5 9.5a1 1 0 0 1 1 1v1a1 1 0 1 1-2 0v-1a1 1 0 0 1 1-1Z",
  lock: "M12 2a5 5 0 0 1 5 5v3h1a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-8a2 2 0 0 1 2-2h1V7a5 5 0 0 1 5-5Zm0 2a3 3 0 0 0-3 3v3h6V7a3 3 0 0 0-3-3Zm0 9.5a1.5 1.5 0 0 0-.75 2.8V18a.75.75 0 0 0 1.5 0v-1.7A1.5 1.5 0 0 0 12 13.5Z",
  image: "M5 4h14a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2Zm3.5 3a2 2 0 1 0 0 4 2 2 0 0 0 0-4ZM5 18h14l-4.5-6-3.5 4.5-2-2.5Z",
};

/** Discord-like filled icons. The «off» ones are the same shape with a slash cut through it. */
export function DiscordIcon({ name }: { name: DiscordIconName }) {
  const cut = "dc-cut-" + useId().replace(/:/g, "");
  const off = name.endsWith("-off");
  const shape = PATHS[off ? name.slice(0, -4) : name];
  // Tabler «device-gamepad-2», drawn in outline as Tabler draws it.
  if (name === "gamepad") return <svg className="dc-icon" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor"
    strokeWidth="2" strokeLinecap="round" strokeLinejoin="round"><path d={shape} /></svg>;
  return <svg className="dc-icon" viewBox="0 0 24 24" aria-hidden="true" fill="currentColor">
    {off && <defs><mask id={cut}><rect width="24" height="24" fill="#fff" /><path d="M3 3 21 21" stroke="#000" strokeWidth="5" strokeLinecap="round" /></mask></defs>}
    <path d={shape} mask={off ? `url(#${cut})` : undefined} />
    {off && <path d="M3.5 3.5 20.5 20.5" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" />}
  </svg>;
}

export function DiscordMark() {
  return <svg className="dc-icon" viewBox="0 0 24 24" aria-hidden="true" fill="currentColor"><path d={siDiscord.path} /></svg>;
}

export const initials = (name: string, letters = 2) => name.replace(/[^\p{L}\p{N}\s]/gu, " ").trim().split(/\s+/).filter(Boolean)
  .slice(0, letters).map((word) => [...word][0]).join("").toLocaleUpperCase() || [...name.trim()][0]?.toLocaleUpperCase() || "?";

/** Discord's own default avatars: its mark on one of six colours, chosen from the name. */
const DEFAULT_AVATARS = ["#5865f2", "#757e8a", "#3ba55c", "#faa61a", "#ed4245", "#eb459f"];
function defaultAvatar(name: string) {
  let hash = 0;
  for (const char of name) hash = (hash * 31 + char.codePointAt(0)!) >>> 0;
  return DEFAULT_AVATARS[hash % DEFAULT_AVATARS.length];
}

export function DiscordAvatar({ name, src, size = "md", status, badge, square }: {
  name: string; src?: string | null; size?: "xs" | "sm" | "md" | "lg" | "xl"; status?: DiscordStatus; badge?: number; square?: boolean;
}) {
  // A server without an icon shows its initials, as in Discord; a person without one Discord's default avatar.
  const fallback = square ? <span className="dc-avatar-initials">{initials(name, 3)}</span>
    : <span className="dc-avatar-default" style={{ background: defaultAvatar(name) }}><DiscordMark /></span>;
  return <span className={"dc-avatar is-" + size + (square ? " is-square" : "")} aria-hidden="true">
    <span className="dc-avatar-face">{src ? <AwaitedPicture candidates={[src]} fallback={fallback} /> : fallback}</span>
    {status && <span className={"dc-presence is-" + status} />}
    {!!badge && <span className="dc-badge">{badge > 99 ? "99+" : badge}</span>}
  </span>;
}

export function presenceOf(entry: { status?: DiscordStatus; detail?: string; gameName?: string }): DiscordStatus | undefined {
  if (entry.status) return entry.status;
  if (entry.gameName) return "online";
  const detail = entry.detail?.trim().toLowerCase();
  if (!detail) return undefined;
  if (/^(idle|inattivo|assente|inactif|abwesend|ausente|неактивен)$/.test(detail)) return "idle";
  if (/^(do not disturb|non disturbare|ne pas déranger|bitte nicht stören|no molestar|не беспокоить)$/.test(detail)) return "dnd";
  if (/^(online|in linea|en ligne|en línea|в сети)$/.test(detail) || ACTIVITY.test(detail)) return "online";
  return undefined;
}

