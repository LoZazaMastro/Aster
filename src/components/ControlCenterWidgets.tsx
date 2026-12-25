import { visibleWidgets } from "../aster";
import { isLocalArt, thumbSrc } from "../artLoader";
import { discordPlainText } from "./DiscordMarkup";
import { discordApi } from "../discordData";
import { discordInvoke, discordMessagePreview, openDiscordSection, readDiscordExcerpts } from "../discord";
import { discordContacts, discordSpotlight, discordWidgetPeople, mergeDiscordFaces, type DiscordFaceLike, type FriendActivityReply } from "../discordContacts";
import { formatCalendarDate } from "../clock";
import { AsterLoader } from "./AsterLoader";
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { AnimatePresence, motion, useIsPresent, useReducedMotion } from "motion/react";
import {
  siDiscord, siFirefox, siNetflix, siNvidia, siPlex, siSpotify, siSteam, siTwitch,
  siVlcmediaplayer, siWhatsapp, siYoutube, siYoutubemusic,
} from "simple-icons";
import { api } from "../api";
import { useVisibleArtworkAccent } from "../artworkAccent";
import { observeDiscordState, visibleDiscordPins, discordSnapshot, discordVoice, openDiscordLogin, openDiscordWeb, queueDiscordConversation, queueDiscordPerson, openDiscordTab, useDiscordWidget } from "../discord";
import type { DiscordFriend, DiscordStatus, DiscordWidgetState } from "../discord";
import { useDiscordVoiceRead } from "../discordData";
import { activityOf, discordAgoText, discordElapsedText, DiscordAvatar, DiscordIcon, presenceOf } from "./DiscordParts";
import { currentCall, CallLevel, CallTime, type Call } from "./DiscordCall";
import { SteamFriendsWidget, SteamFriendsPreview } from "./SteamFriendsWidget";
import { DiscordWidget } from "./DiscordWidget";
import { language, locale, t } from "../i18n";
import { useGridColumns, useScrollFocus } from "../hooks";
import { Layer, useInput } from "../input";
import { noticeCategoryText, noticeText, useNotifications, type Notice } from "../notifications";
import { gameById, isGame, launch, toast, useStore } from "../store";
import type { Game, WidgetId } from "../types";
import { fetchWeatherForecast, useCachedForecast, weatherCacheKey, weatherConditionName as weatherLabel, weatherCoordinates } from "../weatherLocations";
import { AsterIcon } from "./AsterIcon";
import { AddApp } from "./AddGame";
import { GameSessionPage, GameSessionPreview } from "./ControlCenterSession";
import { ControlCenterMusic } from "./ControlCenterMusic";
import { useHints } from "./Hints";
import { Img } from "./Img";
import { SetupScroll } from "./SetupScroll";
import { WeatherMark } from "./WeatherMark";
import { WeatherWidget } from "./WeatherWidget";
import { defaultNewsFeeds, NEWS_CATEGORIES, preloadHeadlines, showsNewsTopic, useArticleImage, useNewsHeadlines, type Headline, type NewsFeed } from "./controlCenterNews";
import { NewsBoard } from "./NewsBoard";
import { NoticeIcon, NotificationHistory } from "./NotificationHistory";
import { NewsReader } from "./NewsReader";
import { QuickSettingsPreview, QuickSettingsWidget, type QuickDevice, type QuickPage } from "./QuickSettingsControls";
import { LosslessScalingPreview, LosslessScalingWidget } from "./LosslessScalingWidget";
import { carouselMotion, useCarousel } from "./ControlCenterCarousel";
import { headlineKey, prepareHeadline, readyHeadline, watchHeadline } from "./newsPreviewPictures";
import "./control-center-previews.css";
import "./discord-call-preview.css";

export const WIDGET_TITLES: Record<WidgetId, string> = {
  activity: "Your game", weather: "Weather", news: "News", music: "Music", audio: "Quick settings", apps: "Apps", notifications: "Notifications", discord: "Discord", steamFriends: "Steam Friends", lossless: "Lossless Scaling",
};

export const CENTER_PRIORITY = Layer.update + 10;

type Row = { id: string; label: string; detail?: string; icon?: ReactNode; action: () => void };
const NO_NEWS_FEEDS: readonly NewsFeed[] = [];

function configuredNewsFeeds(state: ReturnType<typeof useStore.getState>) {
  const prefs = state.settings?.aster;
  return prefs?.newsFeeds ?? defaultNewsFeeds(language(), prefs?.newsCountry);
}

// News is read at start-up, in the background: by the time the tab or the widget opens the
// headlines (and their first pictures) are there. Waits for the profile, skips setup, and leaves
// the first seconds to the launcher itself.
let newsPreloaded = false;
function preloadNewsOnce(state: ReturnType<typeof useStore.getState>) {
  if (newsPreloaded || !state.settings || state.setupStep !== null) return;
  newsPreloaded = true;
  stopNewsPreload();
  // Read the profile when it runs: by then the interface language (and so the default feeds) is set.
  const start = () => {
    const current = useStore.getState();
    if (current.settings?.aster?.newsTopics?.length === 0) return;
    preloadHeadlines(configuredNewsFeeds(current));
  };
  window.setTimeout(() => "requestIdleCallback" in window ? window.requestIdleCallback(start, { timeout: 4000 }) : start(), 2500);
}
const stopNewsPreload: () => void = useStore.subscribe(preloadNewsOnce);
preloadNewsOnce(useStore.getState());

function useWidgetRows(rows: Row[], back: () => void, active: boolean) {
  const [selected, setSelected] = useState("");
  const focus = Math.max(0, rows.findIndex(({ id }) => id === selected));
  const list = useRef<HTMLDivElement>(null);
  const current = rows[focus];
  useEffect(() => {
    list.current?.querySelector(".is-focused")?.scrollIntoView({ block: "nearest" });
  }, [current?.id]);
  useInput((a) => {
    if (a === "home") return false;
    if (a === "b") return back();
    if (a === "a") return current ? current.action() : "edge";
    if (a === "up" || a === "down") {
      const row = rows[focus + (a === "up" ? -1 : 1)];
      return row ? setSelected(row.id) : "edge";
    }
    return "silent";
  }, CENTER_PRIORITY + 1, active);
  useHints(rows.length ? [["a", "Select"], ["b", "Back"], ["home", "Close"]] : [["b", "Back"], ["home", "Close"]], CENTER_PRIORITY + 1, active);
  return (
    <div className="cc-widget-rows" ref={list}>
      {rows.map((row, index) => (
        <button type="button" className={`cc-widget-row ${focus === index && active ? "is-focused" : ""}`} key={row.id}
          onFocus={() => setSelected(row.id)} onClick={() => { setSelected(row.id); row.action(); }}>
          <span className="cc-widget-row-main">{row.icon}<strong>{row.label}</strong></span>
          {row.detail && <span className="cc-widget-row-detail">{row.detail}</span>}
        </button>
      ))}
    </div>
  );
}

export function WidgetPage({ id, rows, back, active = true, children, title }: {
  id: WidgetId;
  rows: Row[];
  back: () => void;
  active?: boolean;
  children?: ReactNode;
  title?: string;
}) {
  const present = useIsPresent();
  const list = useWidgetRows(rows, back, active && present);
  return (
    <section className="cc-widget-page" aria-label={title ?? t(WIDGET_TITLES[id])}>
      <div className="cc-widget-heading">
        <h2>{title ?? t(WIDGET_TITLES[id])}</h2>
      </div>
      {children}
      {list}
    </section>
  );
}

export function WidgetPageContent({ id, back, leave, device, quickPage, article, recentId }: {
  id: WidgetId;
  back: () => void;
  leave: (action: () => void, restore?: boolean) => void;
  device: QuickDevice;
  quickPage?: QuickPage | null;
  article?: Headline | null;
  recentId?: string | null;
}) {
  switch (id) {
    case "activity": return <GameSessionPage selected={recentId} back={back} leave={leave} priority={CENTER_PRIORITY + 1} />;
    case "notifications": return <NotificationHistory back={back} priority={CENTER_PRIORITY + 1} />;
    case "steamFriends": return <SteamFriendsWidget back={back} leave={leave} priority={CENTER_PRIORITY + 1} />;
    case "discord": return <DiscordWidget back={back} leave={leave} priority={CENTER_PRIORITY + 1} />;
    case "weather": return <WeatherWidget back={back} priority={CENTER_PRIORITY + 1} />;
    case "news": return <NewsWidget back={back} initialArticle={article} />;
    case "music": return <ControlCenterMusic back={back} leave={leave} active priority={CENTER_PRIORITY + 1} />;
    case "audio": return <QuickSettingsWidget back={back} leave={leave} device={device} initialPage={quickPage} priority={CENTER_PRIORITY + 1} />;
    case "apps": return <AppsWidget back={back} leave={leave} />;
    case "lossless": return <LosslessScalingWidget back={back} leave={leave} priority={CENTER_PRIORITY + 1} />;
  }
}

type LeaveCenter = (action: () => void, restore?: boolean, showMain?: boolean) => void;

export function WidgetPreview({ id, active, inside, onPaged, leave, expand, openArticle, shownHeadline, device, openQuickPage, recentId, selectRecent, openRecent }: {
  id: WidgetId;
  active: boolean;
  /** News and Your games: entered with A, their dots take the pad and the pages stop turning. */
  inside: boolean;
  /** Tells the Control Center whether the widget has pages to browse. */
  onPaged: (paged: boolean) => void;
  /** The headline the News widget shows, kept while the dashboard is away (an article is open). */
  shownHeadline: { current: string | null };
  leave: LeaveCenter;
  expand: () => void;
  openArticle: (article: Headline) => void;
  recentId: string | null;
  selectRecent: (id: string) => void;
  openRecent: (id: string) => void;
  device: QuickDevice;
  openQuickPage: (page: QuickPage | null) => void;
}) {
  switch (id) {
    case "weather": return <WeatherPreview />;
    case "news": return <NewsPreview onOpen={openArticle} inside={inside} onPaged={onPaged} shown={shownHeadline} />;
    case "music": return <ControlCenterMusic active={active} priority={CENTER_PRIORITY + 1} preview expand={expand} />;
    case "activity": return <GameSessionPreview selected={recentId} select={selectRecent} open={openRecent} inside={inside} onPaged={onPaged} />;
    case "notifications": return <NotificationPreview />;
    case "steamFriends": return <SteamFriendsPreview active={active} leave={leave} expand={expand} />;
    case "discord": return <DiscordPreview active={active} leave={leave} expand={expand} />;
    case "audio": return <QuickSettingsPreview active={active} leave={leave} device={device} openPage={openQuickPage} priority={CENTER_PRIORITY + 1} />;
    case "apps": return <AppsPreview leave={leave} />;
    case "lossless": return <LosslessScalingPreview active={active} leave={leave} expand={expand} />;
  }
}

function WeatherPreview() {
  const city = useStore((s) => s.settings?.aster?.weatherCity)?.trim() ?? "";
  const place = useStore((s) => s.settings?.aster?.weatherPlace);
  const query = place ? weatherCoordinates(place) : city;
  const imperial = useStore((s) => !!s.settings?.aster?.weatherImperial);
  const [failed, setFailed] = useState(false);
  const code = language();
  const forecast = useCachedForecast(weatherCacheKey(query, code, imperial));
  useEffect(() => {
    let active = true;
    setFailed(false);
    if (!query) return;
    void fetchWeatherForecast(query, code, imperial).catch(() => {
      if (active) setFailed(true);
    });
    return () => { active = false; };
  }, [query, code, imperial]);
  const temp = (n: number) => `${Math.round(n)}°`;
  const now = forecast?.current;
  const low = forecast?.daily?.temperature_2m_min?.[0];
  const high = forecast?.daily?.temperature_2m_max?.[0];
  const hourly = forecast?.hourly;
  const firstHour = hourly && now ? hourly.time?.findIndex((time) => time > now.time) ?? -1 : -1;
  const hours = firstHour < 0 ? [] : hourly?.time.slice(firstHour, firstHour + 4) ?? [];
  const rain = firstHour < 0 ? undefined : hourly?.precipitation_probability[firstHour];
  if (!query) return <div className="cc-widget-state cc-weather-unset">
    <p>{t("Weather")}</p><span>{t("Choose your city to see the forecast.")}</span>
  </div>;
  return <div className="cc-weather-preview">
    <b className="cc-weather-place">{place?.name ?? forecast?.place ?? city}</b>
    {now ? <>
      <div className="cc-weather-current cc-preview-change">
        <div className="cc-weather-now">
          <strong>{Math.round(now.temperature_2m)}{forecast?.unit}</strong>
          {Number.isFinite(now.weather_code) && <WeatherMark code={now.weather_code} isDay={typeof now.is_day === "number" ? now.is_day === 1 : undefined} />}
        </div>
        <div className="cc-weather-description">
          {Number.isFinite(now.weather_code) && <span>{t(weatherLabel(now.weather_code))}</span>}
          {low != null && high != null && Number.isFinite(low) && Number.isFinite(high) &&
            <span className="cc-weather-range">{temp(low)} / {temp(high)}</span>}
        </div>
        {(Number.isFinite(now.apparent_temperature) || (rain != null && rain > 0)) && <div className="cc-weather-metrics">
          {Number.isFinite(now.apparent_temperature) && <span>{t("Feels like {temperature}", { temperature: temp(now.apparent_temperature) })}</span>}
          {rain != null && Number.isFinite(rain) && rain > 0 && <span>{t("Rain chance {percent}%", { percent: rain })}</span>}
        </div>}
      </div>
      {hourly && hours.length > 0 && <div className="cc-weather-strip cc-preview-change" aria-label={t("Hourly forecast")}>
        {hours.map((time, index) => {
          const hour = firstHour + index;
          const condition = hourly.weather_code[hour];
          const temperature = hourly.temperature_2m[hour];
          if (!Number.isFinite(temperature) || !Number.isFinite(condition)) return null;
          return <div key={time} role="group" aria-label={t(weatherLabel(condition))}>
            <time dateTime={time}>{time.slice(11, 16)}</time><WeatherMark code={condition} isDay={hourly.is_day?.[hour] === 0 ? false : undefined} />
            <b>{temp(temperature)}</b>
          </div>;
        })}
      </div>}
    </> : failed ? <p className="cc-card-muted" role="status">{t("Weather is unavailable")}</p>
      : <p className="cc-card-muted"><AsterLoader delay={200} label={t("Loading weather…")} /></p>}
  </div>;
}

function NewsPreviewFrame({ article, reduced, onOpen }: { article: Headline; reduced: boolean; onOpen: () => void }) {
  const present = useIsPresent();
  const [image, setImage] = useState(() => readyHeadline(article));
  const [failed, setFailed] = useState<string[]>([]);
  const { url, image: supplied } = article;
  useEffect(() => {
    if (present) return watchHeadline({ url, image: supplied }, failed, setImage);
  }, [present, url, supplied, failed]);
  return <motion.div className={`cc-news-frame${image ? " has-image" : ""}`}
    aria-hidden={!present || undefined} data-headline-frame={article.key}
    onClick={(event) => { event.stopPropagation(); if (present) onOpen(); }}
    {...carouselMotion(reduced)}>
    {image && <span className="cc-news-photo" aria-hidden="true">
      <img key={image} src={image} alt="" decoding="sync" referrerPolicy="no-referrer" className="cc-news-photo-image"
        onError={() => {
          if (!present) return;
          setImage(undefined);
          setFailed(previous => [...previous, image]);
        }} />
    </span>}
    <div className="cc-news-caption">
      <p className="cc-news-headline">{article.title}</p>
      <p className="cc-news-source">{article.source}</p>
    </div>
  </motion.div>;
}

/** Andrea, 11 Dec: «non è che ogni volta che apro il pannello di controllo devi per forza cambiare tutte le news… una
 *  volta ogni 20 minuti». The preview shows one headline per outlet in a shuffled order; the order and the headline
 *  of each outlet now stay for 20 minutes (kept across openings and restarts), then a new round is drawn. */
const NEWS_ROUND_MS = 20 * 60_000;
const NEWS_ROUND_KEY = "aster.news.preview-round.v1";
type NewsRound = { at: number; order: Record<string, number>; picks: Record<string, string> };
function newsRound(): NewsRound {
  let round: NewsRound | undefined;
  try { round = JSON.parse(localStorage.getItem(NEWS_ROUND_KEY) ?? "null") ?? undefined; } catch { /* a new round */ }
  if (!round || typeof round.at !== "number" || Date.now() - round.at > NEWS_ROUND_MS || Date.now() < round.at) {
    round = { at: Date.now(), order: {}, picks: {} };
  }
  return round;
}
function previewHeadlines(headlines: readonly Headline[]) {
  const round = newsRound();
  const bySource = new Map<string, Headline[]>();
  for (const item of headlines) {
    const source = item.source.trim().toLowerCase();
    bySource.set(source, [...bySource.get(source) ?? [], item]);
  }
  const chosen: [string, Headline][] = [];
  for (const [source, items] of bySource) {
    // The headline shown in this round while its feed still has it; the newest one for an outlet new to the round.
    const pick = items.find((item) => item.key === round.picks[source]) ?? items[0];
    round.picks[source] = pick.key;
    round.order[source] ??= Math.random();
    chosen.push([source, pick]);
  }
  try { localStorage.setItem(NEWS_ROUND_KEY, JSON.stringify(round)); } catch { /* kept for this session only */ }
  return chosen.sort(([a], [b]) => round.order[a] - round.order[b]).map(([, headline]) => headline);
}

function NewsPreview({ onOpen, inside, onPaged, shown }: {
  onOpen: (article: Headline) => void; inside: boolean; onPaged: (paged: boolean) => void; shown: { current: string | null };
}) {
  const feeds = useStore(configuredNewsFeeds);
  const topics = useStore((s) => s.settings?.aster?.newsTopics);
  const activeFeeds = topics?.length === 0 ? NO_NEWS_FEEDS : feeds;
  const { headlines } = useNewsHeadlines(activeFeeds);
  const items = useMemo(() => previewHeadlines(headlines.filter((item) => showsNewsTopic(item, topics))), [headlines, topics]);
  const [hovered, setHovered] = useState(false);
  const reduced = !!useReducedMotion();
  const { shown: article, index: activeIndex, go } = useCarousel({
    items, keyOf: (item) => item.key, prepare: prepareHeadline, paused: inside || hovered, reduced,
    initialKey: shown.current, onShow: (item) => { shown.current = item.key; },
  });
  const paged = items.length > 1;
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(() => onPaged(paged), [paged]);
  if (!article) return <div className="cc-widget-state">
    <p>{t(topics?.length === 0 ? "No news topics selected" : feeds.length ? "No headlines available" : "No feeds added")}</p>
    {!feeds.length && <span>{t("Add a feed to see headlines here")}</span>}
  </div>;
  return <div className="cc-news-preview" aria-live="off" data-cc-pages={paged ? items.length : undefined}
    style={{ "--cc-news-pages": items.length } as CSSProperties}
    onPointerEnter={() => setHovered(true)} onPointerLeave={() => setHovered(false)}>
    <AnimatePresence initial={false}>
      <NewsPreviewFrame key={`${headlineKey(article)}:${activeIndex}`} article={article} reduced={reduced} onOpen={() => onOpen(article)} />
    </AnimatePresence>
    <div className="cc-news-pages">
      {items.map((item, i) => <button key={`${item.key}:${i}`} type="button" tabIndex={inside ? 0 : -1}
        data-cc-widget-control={inside ? `headline:${item.key}:${i}` : undefined}
        data-headline-key={item.key} aria-current={i === activeIndex ? "true" : undefined}
        aria-label={item.title} onFocus={() => go(i)} onClick={() => onOpen(item)} />)}
    </div>
  </div>;
}

function noticePreviewLines(notice: Notice, category: string) {
  const { media, message } = notice;
  const title = noticeText(notice);
  const detail = typeof media?.detail === "string" ? media.detail.trim() : "";
  const name = typeof message?.vars?.name === "string" ? message.vars.name.trim() : "";
  if ((notice.category === "discord" || notice.category === "steamFriends") && media?.kind === "message") {
    // Use only the notification payload, never the chat cache or a later message.
    if (message?.key === "{name}" || (!message && detail && detail !== title)) {
      const body = detail.replace(/\|\|[\s\S]*?(?:\|\||$)/g, "▮▮▮");
      return [body || t("New message"), (name || title).split(" · #")[0] || category];
    }
    if (message?.key === "New message from {name}") return [t("New message"), name || category];
  }
  if (notice.category === "achievements") {
    // Older entries may have a description instead of the game in detail.
    const game = typeof media?.gameTitle === "string" ? media.gameTitle.trim() : "";
    return [name || title, game || (media?.gameId && gameById(media.gameId)?.name) || category];
  }
  if (notice.category === "installs") {
    const download = ["Download complete", "Download error", "Downloading…", "Downloading the Widescreen Patches"]
      .some(key => message?.key === key || (!message && title === t(key)));
    const source = download ? t("Downloads") : t("Installation");
    const game = detail || (media?.gameId && gameById(media.gameId)?.name);
    return [title, game && !title.includes(game) ? [source, game].join(" · ") : source];
  }
  return [title, detail && detail !== title ? [category, detail].join(" · ") : category];
}

function NotificationPreview() {
  const notices = useNotifications((state) => state.history);
  if (!notices.length) return <div className="cc-widget-state"><p>{t("No notifications yet")}</p></div>;
  // Keep the summary and the three rows in place when a notice without artwork arrives.
  const today = new Date().toDateString();
  const count = notices.filter((notice) => new Date(notice.at).toDateString() === today).length;
  const time = new Intl.DateTimeFormat(locale(), { hour: "numeric", minute: "2-digit" });
  const day = new Intl.DateTimeFormat(locale(), { month: "short", day: "numeric" });
  return <div className="cc-notice-digest">
    <span className="cc-notice-bell" aria-label={t("{n} today", { n: count })}>
      <AsterIcon name="bell" /><b aria-hidden="true">{count}</b>
    </span>
    <ul className="cc-notice-latest cc-preview-change" key={notices[0].id}>
      {notices.slice(0, 3).map((notice) => {
        const stamp = new Date(notice.at);
        const category = noticeCategoryText(notice);
        const [title, context] = noticePreviewLines(notice, category);
        return <li key={notice.id} title={category}>
          <NoticeIcon notice={notice} />
          <b>{title}<small>{context}</small></b>
          <time dateTime={stamp.toISOString()}>{formatCalendarDate(stamp.toDateString() === today ? time : day, stamp)}</time>
        </li>;
      })}
    </ul>
  </div>;
}
function DiscordMark() {
  return <span className="cc-discord-mark" aria-hidden="true"><svg viewBox="0 0 24 24" fill="currentColor"><path d={siDiscord.path} /></svg></span>;
}

/* Only the idle card shows favorites. */
const NO_DISCORD_LINKS: import("../discord").DiscordLink[] = [];
function discordRows(state: DiscordWidgetState | null, pins: typeof NO_DISCORD_LINKS, connected: boolean) {
  const known = new Map((state?.friends ?? []).map((friend) => [friend.id, friend]));
  // A pin Discord has not drawn this time still has its friend, from the client's own conversations.
  const pinned: DiscordFriend[] = visibleDiscordPins(pins, state, connected).map((pin) => {
    const entry: DiscordFriend = { ...pin, ...known.get(pin.id) };
    const owner = state?.dmOwners?.[pin.id];
    return !entry.recipientId && owner && owner !== state?.accountId ? { ...entry, recipientId: owner } : entry;
  });
  // Pinned first, then what has unread messages, then the rest in Discord's order.
  const conversations = [...pinned, ...(state?.friends ?? []).filter((friend) => !friend.bot && !pinned.some((pin) => pin.id === friend.id))]
    .map((entry, index) => ({ entry, index })).sort((a, b) => Number(!!b.entry.unread) - Number(!!a.entry.unread) || a.index - b.index).map(({ entry }) => entry);
  return { conversations, pinned };
}

function discordFaces(state: DiscordWidgetState | null, conversations: DiscordFriend[], pinned: DiscordFriend[]) {
  const contacts = discordContacts(conversations, discordWidgetPeople(state), state?.dmOwners);
  const pins = new Set(pinned.map(pin => pin.id));
  const dms = [...new Map(conversations.map(dm => [dm.id, contacts.enrich(dm)])).values()];
  const listed: DiscordFace[] = dms.filter(dm => pins.has(dm.id)).map(entry => ({
    ...entry, key: "dm:" + entry.id, status: presenceOf(entry), pinned: true, dm: entry.id, person: entry.recipientId,
  }));
  for (const person of contacts.people) {
    const conversation = contacts.match(person);
    if (conversation && pins.has(conversation.id)) continue;
    if (presenceOf(person) === "offline" && !discordSpotlight(person).recent) continue;
    listed.push({ ...person, key: "person:" + person.id, avatar: person.avatar ?? conversation?.avatar,
      status: presenceOf(person), unread: conversation?.unread, dm: conversation?.id ?? person.dm, person: person.id });
  }
  // Whatever path an entry came from, one Discord account is one face.
  const faces = mergeDiscordFaces(listed);
  return { faces, dms, pins };
}

function useDiscordCard() {
  const connected = useStore((state) => state.accounts?.discordLinked === true);
  const live = useDiscordWidget(connected);
  const pins = useStore((store) => store.settings?.aster?.discordLinks ?? NO_DISCORD_LINKS);
  // The previous session's lists stand in while the hidden page wakes up.
  const state = live ?? (connected ? discordSnapshot() : null);
  const { data: voice } = useDiscordVoiceRead(connected && !state?.requiresLogin);
  const call = currentCall(state, voice);
  const { conversations, pinned } = discordRows(state, pins, connected);
  return { connected, state, call, conversations, pinned, liveAccount: live?.accountId };
}

function DiscordPreview({ active, leave, expand }: { active: boolean; leave: LeaveCenter; expand: () => void }) {
  const { connected, state, call, conversations, pinned, liveAccount } = useDiscordCard();
  if (!connected || state?.requiresLogin) return <div className="cc-discord-preview is-signin">
    <div className="cc-widget-state">
      <p>{t(connected ? "Discord session expired" : "Discord isn’t connected")}</p>
      <span>{t(connected ? "Sign in again to see your messages, friends and servers." : "Sign in to talk with friends while you play.")}</span>
    </div>
    <button type="button" className="cc-discord-open" data-cc-widget-control="discord-signin"
      onClick={() => leave(connected ? () => void openDiscordWeb() : openDiscordLogin, false)}>
      <DiscordMark /><span>{t("Sign in to Discord")}</span>
    </button>
  </div>;
  if (!state && !call) return <div className="cc-discord-preview"><p className="cc-card-muted"><AsterLoader delay={200} label={t("Loading…")} /></p></div>;
  return <div className={"cc-discord-preview" + (call ? " is-call" : " is-idle")}>
    {call ? <DiscordCallPreview call={call} active={active} expand={expand} leave={leave} accountId={state?.accountId} />
      : <DiscordFaces key={liveAccount} liveAccount={liveAccount} active={active} state={state} pinned={pinned} conversations={conversations} leave={leave} />}
  </div>;
}

function DiscordCallPreview({ call, active, expand, leave, accountId }: {
  call: Call; active: boolean; expand: () => void; leave: LeaveCenter; accountId?: string;
}) {
  const panel = useRef<HTMLDivElement>(null);
  const last = useRef<HTMLElement | null>(null);
  const [member, setMember] = useState<string>();
  useLayoutEffect(() => {
    const card = panel.current?.closest<HTMLElement>("[data-widget=discord]");
    return () => {
      if (card?.contains(card.ownerDocument.activeElement)) card.focus({ preventScroll: true });
    };
  }, []);
  // The participant or volume control in focus can disappear during a live update.
  useLayoutEffect(() => {
    const previous = last.current;
    if (!previous || previous.isConnected) return;
    last.current = null;
    const page = previous.ownerDocument;
    if (page.activeElement === page.body && page.hasFocus()) {
      panel.current?.querySelector<HTMLButtonElement>(".cc-room-face, .cc-discord-voice")?.focus({ preventScroll: true });
    }
  });
  const { people, voice, muted, deafened } = call;
  const self = voice?.self?.id ?? accountId;
  const peers = people.filter(person => person.id !== self);
  const title = voice?.channelName || call.name || peers.map(person => person.name).join(", ") || t("Voice call");
  const visible = people.slice(0, people.length > 5 ? 4 : 5);
  const selected = visible.find(person => person.id === member);
  const speaking = people.some(person => person.speaking);
  const wave = useMemo(() => Array.from({ length: 5 }, (_, group) => (
    <g key={group}>{Array.from({ length: 19 }, (_, j) => {
      const i = j * 5 + group;
      const h = 7 + (82 * Math.sin(i * .107) ** 2 + 37 * Math.cos(i * .32) ** 2) * (.55 + .45 * Math.sin(i * 1.41) ** 2);
      return <rect key={i} x={i * 6.1} y={70 - h / 2} width="3.3" height={h} rx="1.65" opacity={.25 + .58 * Math.sin(i * .11) ** 2} />;
    })}</g>
  )), []);
  const openMember = (id: string) => {
    // The fallback participant list contains synthetic keys. Never open a DM by display name.
    if (!voice || !self || id === self || !/^\d{16,20}$/.test(id)) return expand();
    const snapshot = discordSnapshot();
    if (snapshot?.accountId && snapshot.accountId !== self) return expand();
    const peer = snapshot?.people?.find(person => person.id === id);
    if (peer?.blocked || peer?.bot || peer?.request) return expand();
    const person = peer ?? { id, name: "" };
    const dm = discordContacts(snapshot?.friends ?? [], [person]).match(person);
    leave(() => {
      if (dm) queueDiscordConversation(dm.id); else queueDiscordPerson(id);
      openDiscordTab();
    }, false, true);
  };
  const volumes = (["input", "output"] as const).flatMap(direction => {
    const value = direction === "input" ? voice?.inputVolume : voice?.outputVolume;
    return voice?.channelId && value != null && Number.isFinite(value)
      ? [<CallLevel key={voice.channelId + direction} channel={voice.channelId} direction={direction} value={value}
          active={active} priority={CENTER_PRIORITY + 1} nav={{ "data-cc-widget-control": "discord-" + direction }} />]
      : [];
  });
  return <div ref={panel} className="cc-discord-call-panel cc-room" onFocusCapture={e => { last.current = e.target; }}>
    <div className="cc-room-title" onMouseDown={e => e.preventDefault()} onClick={e => e.stopPropagation()}>
      <span className="cc-room-line">
        <DiscordIcon name="signal" />
        <span>{[selected?.name, voice?.guildName].find(name => name && name !== title) || t("Voice connected")}</span>
        <CallTime since={call.since} />
      </span>
      <strong>{title}</strong>
    </div>
    <div className="cc-room-members">
      <svg className={"cc-room-wave" + (speaking ? " is-active" : "")} viewBox="0 0 576 140" preserveAspectRatio="none" aria-hidden="true">{wave}</svg>
      {visible.map(person => <button key={person.id} type="button" className={"cc-room-face" + (person.speaking ? " is-speaking" : "")}
        data-cc-widget-control={"discord-member:" + person.id} onClick={() => openMember(person.id)}
        aria-label={person.name} title={person.name}
        onFocus={() => setMember(person.id)} onBlur={() => setMember(undefined)}
        onMouseEnter={() => setMember(person.id)} onMouseLeave={event => {
          if (event.currentTarget.ownerDocument.activeElement !== event.currentTarget) setMember(undefined);
        }}>
        <DiscordAvatar name={person.name} src={person.avatar} size="lg" />
      </button>)}
      {people.length > visible.length && <button className="cc-room-face is-more" type="button" onClick={expand}
        data-cc-widget-control="discord-members-more" aria-label={t("In the call")}>+{people.length - visible.length}</button>}
    </div>
    <div className="cc-discord-controls">
      <button type="button" className={"cc-discord-voice" + (muted ? " is-off" : "")} data-cc-widget-control="discord-mic"
        aria-label={t(muted ? "Unmute microphone" : "Mute microphone")} aria-pressed={muted} onClick={() => void discordVoice("mic")}>
        <DiscordIcon name={muted ? "mic-off" : "mic"} />
      </button>
      <button type="button" className={"cc-discord-voice" + (deafened ? " is-off" : "")} data-cc-widget-control="discord-sound"
        aria-label={t(deafened ? "Undeafen" : "Deafen")} aria-pressed={deafened} onClick={() => void discordVoice("sound")}>
        <DiscordIcon name={deafened ? "headphones-off" : "headphones"} />
      </button>
      <button type="button" className="cc-discord-voice is-leave" data-cc-widget-control="discord-leave"
        aria-label={t("Disconnect voice")} onClick={() => void discordVoice("leave")}>
        <DiscordIcon name="hangup" />
      </button>
    </div>
    {volumes.length > 0 && <div className="cc-room-levels">{volumes}</div>}
  </div>;
}

type DiscordFace = DiscordFaceLike;

const statusText = (status?: DiscordStatus, own = false) => status === "idle" ? t("Idle") : status === "dnd" ? t("Do Not Disturb")
  : status === "offline" ? t(own ? "Invisible" : "Offline") : status === "online" ? t("Online") : "";
const gameKey = (name: string) => name.normalize("NFC").toLowerCase().replace(/[™®]/g, "").trim().replace(/\s+/g, " ");

const sceneCache = new Map<string, { until: number; urls: Promise<string[]> }>();
function resolveFriendArt(title: string) {
  const key = gameKey(title);
  const old = sceneCache.get(key);
  if (old && old.until > Date.now()) {
    sceneCache.delete(key); sceneCache.set(key, old);
    return old.urls;
  }
  sceneCache.delete(key);
  if (sceneCache.size >= 6) sceneCache.delete(sceneCache.keys().next().value!);
  const request = discordInvoke<string[]>("discord_game_art", { title }).then(urls =>
    Array.isArray(urls) ? urls.filter(url => url.startsWith("data:image/jpeg;base64,") && url.length <= 350000).slice(0, 1) : []).catch(() => []);
  const item = { until: Date.now() + 1800000, urls: request };
  sceneCache.set(key, item);
  void request.then(urls => { if (!urls.length) item.until = Date.now() + 60000; });
  return request;
}

// A title is sufficient for artwork. A profile lookup needs the signed-in account and a verified peer.
const activityCache = new Map<string, { until: number; data: Promise<FriendActivityReply | undefined> }>();
function activityKey(account: string | undefined, face: DiscordFace) {
  return JSON.stringify([account, face.person, face.status, face.gameName, face.recentGame?.at, face.recentGame?.name]);
}
function activityRequest(key: string, account: string, id: string) {
  let result = activityCache.get(key);
  if (!result || result.until <= Date.now()) {
    if (activityCache.size >= 24) activityCache.delete(activityCache.keys().next().value!);
    const data = discordApi<FriendActivityReply>("friend-activity", { channel: id })
      .then(reply => reply?.accountId === account && reply.personId === id ? reply : undefined)
      .catch(() => undefined);
    result = { until: Date.now() + 30000, data };
    activityCache.set(key, result);
  }
  return result;
}

function localScene(games: ReturnType<typeof useStore.getState>["games"], title?: string) {
  if (!title) return;
  const match = gameKey(title);
  // The same game owned in two shops is still that game: the first copy with a picture on disk.
  for (const game of games) {
    if (game.hidden || !isGame(game) || gameKey(game.name) !== match) continue;
    const path = [...(game.art?.hero ?? []), ...(game.art?.cover ?? [])].find(src => /^[A-Za-z]:[\\/]/.test(src) && isLocalArt(src));
    if (path) return thumbSrc(path, 640);
  }
}

// Only the first card can be seen when opening the panel. Wait for an
// authenticated snapshot, then work off the input and animation paths.
export function DiscordScenePrimer() {
  const linked = useStore(s => s.accounts?.discordLinked === true);
  const pins = useStore(s => s.settings?.aster?.discordLinks ?? NO_DISCORD_LINKS);
  const widgets = useStore(s => s.settings?.aster?.widgets);
  const version = useStore(s => s.settings?.aster?.widgetsVersion);
  useEffect(() => {
    if (!linked || !visibleWidgets(widgets, version).includes("discord")) {
      activityCache.clear();
      return;
    }
    let timer = 0, generation = 0, account: string | undefined, decoded: string | Promise<string[]> | undefined;
    const stop = observeDiscordState(state => {
      clearTimeout(timer);
      const visit = ++generation;
      if (!state?.accountId || state.requiresLogin || state.accountId !== account) activityCache.clear();
      account = state?.accountId;
      if (!state || !account || state.requiresLogin || state.inCall) return;
      const mayRun = () => {
        const s = useStore.getState();
        return visit === generation && s.accounts?.discordLinked && s.setupStep === null && s.overlay !== "menu";
      };
      const warm = async () => {
        if (!mayRun()) return;
        const rows = discordRows(state, pins, true);
        const first = discordFaces(state, rows.conversations, rows.pinned).faces[0];
        if (!first) return;
        let { title } = discordSpotlight(first);
        if (!title && state.accountId && first.person && first.person !== state.accountId && /^\d{16,20}$/.test(first.person)) {
          const key = activityKey(state.accountId, first);
          const info = await activityRequest(key, state.accountId, first.person).data;
          if (info) title = discordSpotlight(first, info).title;
        }
        if (!title || !mayRun()) return;
        const local = localScene(useStore.getState().games, title);
        const src = local || (await resolveFriendArt(title))[0];
        const identity = local ?? sceneCache.get(gameKey(title))?.urls;
        if (!src || !mayRun() || (identity && decoded === identity)) return;
        const image = new Image();
        image.decoding = "async";
        image.src = src;
        await image.decode().then(() => { if (visit === generation) decoded = identity; }, () => undefined);
      };
      timer = window.setTimeout(() => {
        if ("requestIdleCallback" in window) window.requestIdleCallback(() => void warm(), { timeout: 2000 });
        else void warm();
      }, 750);
    });
    return () => { generation++; clearTimeout(timer); stop(); };
  }, [linked, pins, widgets, version]);
  return null;
}

function useFriendActivity(face: DiscordFace, account: string | undefined, active: boolean) {
  const card = useRef<HTMLDivElement>(null);
  const [read, setRead] = useState<{ key: string; data: FriendActivityReply }>();
  const id = face.person;
  const key = activityKey(account, face);
  const { playing } = discordSpotlight(face);
  useEffect(() => {
    if (!account || !/^\d{16,20}$/.test(account) || !id || account === id || !/^\d{16,20}$/.test(id) || playing) return;
    let live = true;
    let request = 0;
    const page = card.current?.ownerDocument;
    let visible = active;
    const update = () => {
      if (!live || page?.hidden) return;
      const current = ++request;
      const result = activityRequest(key, account, id);
      void result.data.then(data => { if (live && request === current) setRead(data ? { key, data } : undefined); });
    };
    const cached = activityCache.get(key);
    const warm = cached && cached.until > Date.now();
    // The preview can be visible without controller focus, in a different
    // document from the primer. Read just that one card, never the whole grid.
    let observer: IntersectionObserver | undefined;
    let timer = 0;
    if (!active) {
      const element = card.current;
      if (!element) return;
      observer = new IntersectionObserver(([entry]) => {
        if (!live) return;
        clearTimeout(timer);
        visible = !!entry?.isIntersecting;
        if (visible) timer = window.setTimeout(() => {
          if (element.isConnected) update();
        }, warm ? 0 : 400);
      });
      observer.observe(element);
    } else timer = window.setTimeout(update, warm ? 0 : 175);
    const refreshIfVisible = () => { if (visible) update(); };
    page?.addEventListener?.("visibilitychange", refreshIfVisible);
    const refresh = active ? window.setInterval(update, 45000) : 0;
    return () => {
      live = false;
      page?.removeEventListener?.("visibilitychange", refreshIfVisible);
      observer?.disconnect();
      clearTimeout(timer);
      clearInterval(refresh);
    };
  }, [active, key, id, account, playing]);
  return { card, detail: read?.key === key ? read.data : undefined };
}

// The friends on the card whose game the presence does not say: what Discord's profile activity
// shows for each, read one at a time through the signed-in client and kept for ten minutes.
// A read that fails is tried again soon, a little later each time: the first one often fails while
// Discord is still starting, and it used to leave the friend's game empty for the ten minutes.
const FRIEND_GAME_KEPT = 600000;
const FRIEND_GAME_RETRY = 20000;
// Friends who are not online: asked more slowly and kept longer, their last game changes rarely.
const FRIEND_GAME_ABSENT = 30;
const FRIEND_GAME_ABSENT_KEPT = 1800000;
const friendGameReads = new Map<string, { until: number; data?: FriendActivityReply; failed?: number }>();
function useFriendGames(faces: DiscordFace[], absent: string[], account: string | undefined, host: { current: HTMLElement | null }) {
  const [, bump] = useState(0);
  const valid = !!account && /^\d{16,20}$/.test(account);
  const shown = valid ? faces
    .filter(f => f.person && /^\d{16,20}$/.test(f.person) && f.person !== account && !discordSpotlight(f).title)
    .slice(0, 12).map(f => f.person!) : [];
  const away = valid ? absent.filter(id => /^\d{16,20}$/.test(id) && id !== account && !shown.includes(id)).slice(0, FRIEND_GAME_ABSENT) : [];
  const wanted = [...shown, ...away].join(",");
  const slow = away.join(",");
  useEffect(() => {
    if (!account || !wanted) return;
    let live = true;
    let timer = 0;
    const ids = wanted.split(",");
    const later = new Set(slow ? slow.split(",") : []);
    const read = (person: string) => friendGameReads.get(account + ":" + person);
    const step = () => {
      if (!live) return;
      // The Control Center can be a window of its own: its document says whether it is seen, not the main one's.
      if ((host.current?.ownerDocument ?? document).hidden) { timer = window.setTimeout(step, 2000); return; }
      const now = Date.now();
      const id = ids.find(person => (read(person)?.until ?? 0) <= now);
      if (!id) {
        // Everyone has been asked. Come back only for the reads that failed, when the first is due.
        const retries = ids.map(read).filter(entry => entry?.failed).map(entry => entry!.until);
        if (retries.length) timer = window.setTimeout(step, Math.max(1200, Math.min(...retries) - now));
        return;
      }
      const key = account + ":" + id;
      const before = friendGameReads.get(key);
      if (!before && friendGameReads.size >= 64) friendGameReads.delete(friendGameReads.keys().next().value!);
      // Held while the request is out, so nobody asks for the same friend twice.
      friendGameReads.set(key, { ...before, until: now + FRIEND_GAME_RETRY });
      void discordApi<FriendActivityReply>("friend-activity", { channel: id })
        .then(reply => reply?.accountId === account && reply.personId === id ? reply : undefined, () => undefined)
        .then(data => {
          const failed = (before?.failed ?? 0) + 1;
          friendGameReads.set(key, data ? { until: Date.now() + (later.has(id) ? FRIEND_GAME_ABSENT_KEPT : FRIEND_GAME_KEPT), data }
            : { until: Date.now() + Math.min(FRIEND_GAME_KEPT, FRIEND_GAME_RETRY * 2 ** (failed - 1)), data: before?.data, failed });
          if (!live) return;
          if (data) bump(n => n + 1);
          timer = window.setTimeout(step, later.has(id) ? 3000 : 1200);
        });
    };
    timer = window.setTimeout(step, 600);
    return () => { live = false; clearTimeout(timer); };
  }, [account, wanted, slow]);
  return (person?: string) => account && person ? friendGameReads.get(account + ":" + person)?.data : undefined;
}
/** A face with what its profile read added; the presence already on the face wins. */
function withFriendGame(face: DiscordFace, read?: FriendActivityReply): DiscordFace {
  if (!read || discordSpotlight(face).title) return face;
  const { playing, recent } = discordSpotlight(face, read);
  if (playing) return { ...face, status: read.status ?? face.status, gameName: read.gameName, gameSince: read.gameSince,
    gamePlatform: read.gamePlatform, gameIcon: read.gameIcon };
  return recent ? { ...face, recentGame: recent } : face;
}

function FriendScene({ title, local, active }: { title: string; local?: string; active: boolean }) {
  const [choices, setChoices] = useState<string[]>();
  const [at, setAt] = useState(0);
  const [loaded, setLoaded] = useState(false);
  const src = local && at === 0 ? local : choices?.[local ? at - 1 : at];
  useEffect(() => {
    if (src || choices) return;
    let live = true;
    // One retry per visit after a transient miss, even if the same friend
    // stays selected. Reopening respects the existing negative cache.
    let retried = false;
    const fetchScene = async () => {
      const urls = await resolveFriendArt(title);
      if (!live) return;
      if (urls.length) { setChoices(urls); return; }
      if (retried || !active) return;
      retried = true;
      const until = sceneCache.get(gameKey(title))?.until ?? Date.now() + 60000;
      timer = window.setTimeout(fetchScene, Math.max(140, until - Date.now() + 1));
    };
    const hit = sceneCache.get(gameKey(title));
    let timer = window.setTimeout(fetchScene, hit && hit.until > Date.now() ? 0 : active ? 140 : 300);
    return () => { live = false; clearTimeout(timer); };
  }, [title, active, choices, src]);
  return src ? <img key={src} src={src} alt="" decoding="async" referrerPolicy="no-referrer" hidden={!loaded}
    onLoad={() => setLoaded(true)} onError={() => { setLoaded(false); setAt(i => i + 1); }} /> : null;
}

function FriendSpotlight({ face, open, active, account }: { face: DiscordFace; open: () => void; active: boolean; account?: string }) {
  const games = useStore(s => s.games);
  const { card, detail } = useFriendActivity(face, account, active);
  const { status, playing, recent, title, since, platform, icon } = discordSpotlight(face, detail);
  const art = useMemo(() => localScene(games, title), [games, title]);
  // The elapsed time moves on by the minute while the card is open.
  const [, tick] = useState(0);
  useEffect(() => {
    if (!since) return;
    const timer = window.setInterval(() => tick(n => n + 1), 30000);
    return () => clearInterval(timer);
  }, [since]);
  const when = since ? discordElapsedText(since) : recent ? discordAgoText(recent.at) : "";
  const presence = statusText(status);
  const caption = playing ? t("Playing") : recent ? t("Played recently") : presence;
  const secondary = title || (status !== "offline" && activityOf(face)) || "";
  const console_ = platform === "xbox" ? "Xbox" : platform === "playstation" ? "PlayStation" : "";
  const label = [face.name, presence, caption !== presence && caption, secondary, console_, when].filter(Boolean).join(" · ");
  return <div key={face.key} ref={card} className="cc-friend-spotlight">
    <button className="cc-spotlight-hit" type="button" aria-label={label} tabIndex={-1} onClick={open} />
    <div className="cc-friend-scene" aria-hidden="true">
      {title && <FriendScene key={title + (art ?? "")} title={title} local={art} active={active} />}
    </div>
    <div className="cc-friend-info" aria-live="polite">
      {caption && <small><i data-presence={status} />{caption}{when && " · " + when}</small>}
      <b>{face.name}</b>
      {secondary && <span>{title && (icon ? <img className="cc-friend-game-icon" src={icon} alt="" decoding="async" referrerPolicy="no-referrer"
        onError={e => { e.currentTarget.hidden = true; }} /> : <DiscordIcon name="gamepad" />)}<span>{secondary}</span>
        {console_ && <em className="cc-friend-platform">{console_}</em>}</span>}
    </div>
  </div>;
}

function revealDiscordControl(button: HTMLButtonElement, horizontal = false) {
  const row = button.parentElement;
  if (!row) return;
  const start = horizontal ? button.offsetLeft : button.offsetTop;
  const size = horizontal ? button.offsetWidth : button.offsetHeight;
  const extent = horizontal ? row.clientWidth : row.clientHeight;
  const axis = horizontal ? "scrollLeft" : "scrollTop";
  const pos = row[axis];
  if (start < pos) row[axis] = start;
  else if (start + size > pos + extent) row[axis] = start + size - extent;
}

function DiscordFaces({ state, pinned, conversations, leave, active, liveAccount }: { state: DiscordWidgetState | null; leave: LeaveCenter; liveAccount?: string;
  pinned: DiscordFriend[]; conversations: DiscordFriend[]; active: boolean }) {
  const panel = useRef<HTMLDivElement>(null);
  const [picked, setPicked] = useState("");
  const [messages, setMessages] = useState(false);
  const entering = useRef(false);
  const last = useRef<HTMLElement | null>(null);
  const { faces: present, dms, pins } = discordFaces(state, conversations, pinned);
  // Friends who are not online are not on the card. Those Discord lets us read are asked for the last
  // game on their profile, the ones written to lately first, and join the card when they have one.
  const there = new Set(present.map(f => f.person));
  const recentChats = new Map(conversations.map((dm, at) => [dm.recipientId ?? state?.dmOwners?.[dm.id], at]));
  const away = (state?.friendsAll ?? state?.friendLists?.all ?? [])
    .filter(person => !there.has(person.id) && !person.bot && !person.blocked && !person.request)
    .map((person, at) => ({ person, at: recentChats.get(person.id) ?? 1000 + at }))
    .sort((a, b) => a.at - b.at).map(({ person }) => person);
  const reads = useFriendGames(present, away.map(person => person.id), liveAccount, panel);
  const joined = away.flatMap(person => {
    const read = reads(person.id);
    if (!read) return [];
    const face = withFriendGame({ ...person, key: "person:" + person.id, status: presenceOf(person) ?? "offline", person: person.id }, read);
    return discordSpotlight(face).title ? [face] : [];
  });
  const listed = joined.length ? mergeDiscordFaces([...present, ...joined]) : present;
  // Favourites keep their place; then who is playing, then who played lately, then Discord's order.
  const rank = (f: DiscordFace) => f.pinned ? 0 : discordSpotlight(f).playing ? 1 : discordSpotlight(f).recent ? 2 : 3;
  const ranked = listed.map((f, index) => ({ f: withFriendGame(f, reads(f.person)), index }))
    .sort((a, b) => rank(a.f) - rank(b.f) || a.index - b.index).map(({ f }) => f);
  // That order is settled when the card opens, with what is known then. The games arrive one friend at
  // a time: each updates its own face where it is, so no face changes place and the friend in evidence
  // never changes by itself. Someone who comes online later joins at the end.
  const order = useRef<string[]>([]);
  const settled = new Map(order.current.map((key, at) => [key, at]));
  const faces = [...ranked].sort((a, b) => (settled.get(a.key) ?? order.current.length) - (settled.get(b.key) ?? order.current.length));
  order.current = faces.map(f => f.key);
  const face = faces.find(f => f.key === picked) ?? faces[0];
  const inbox = messages && dms.length > 0;
  // Counts only, so a card that shows no game can be explained from the log.
  const census = [faces.length, faces.filter(f => discordSpotlight(f).playing).length,
    faces.filter(f => discordSpotlight(f).recent).length, away.length, joined.length].join("/");
  const logged = useRef("");
  useEffect(() => {
    if (!liveAccount || logged.current === census) return;
    logged.current = census;
    api.log("info", "discord friends card: faces/playing/recent/away/joined " + census);
  }, [census, liveAccount]);
  const [, refresh] = useState(0);
  const channels = inbox && active ? dms.slice(0, 40).map(dm => dm.id).join(",") : "";
  const account = state?.accountId;
  useEffect(() => {
    if (!account || !channels) return;
    let live = true;
    void readDiscordExcerpts(account, channels).then(() => { if (live) refresh(n => n + 1); });
    return () => { live = false; };
  }, [account, channels]);
  const change = (value: boolean) => { entering.current = true; setMessages(value); };
  useInput(a => {
    if (a !== "b" || !panel.current?.contains(panel.current.ownerDocument.activeElement)) return false;
    change(false);
  }, CENTER_PRIORITY + 1, active && inbox);
  useHints([["a", "Open"], ["b", "Back"]], CENTER_PRIORITY + 1, active && inbox);
  useLayoutEffect(() => {
    const card = panel.current?.closest<HTMLElement>("[data-widget=discord]");
    return () => {
      if (card?.contains(card.ownerDocument.activeElement)) card.focus({ preventScroll: true });
    };
  }, []);
  useLayoutEffect(() => {
    const node = panel.current;
    if (!node) return;
    if (messages && !dms.length) setMessages(false);
    const lost = last.current && !last.current.isConnected && node.ownerDocument.activeElement === node.ownerDocument.body;
    if (active && (entering.current || lost)) {
      const target = node.querySelector<HTMLElement>(inbox ? ".cc-inbox-row" : entering.current ? ".cc-inbox-open" : ".cc-discord-face")
        ?? node.querySelector<HTMLElement>("button") ?? node.closest<HTMLElement>("[data-widget=discord]");
      target?.focus({ preventScroll: true });
    }
    entering.current = false;
  });
  const open = (dm?: string, person?: string) => leave(() => {
    if (dm) queueDiscordConversation(dm); else if (person) queueDiscordPerson(person);
    openDiscordTab();
  }, false, true);
  const select = (f: DiscordFace, button: HTMLButtonElement) => {
    setPicked(f.key);
    revealDiscordControl(button, true);
  };
  const me = state?.accountName;
  const myStatus = [me, statusText(state?.accountStatus, true), state?.accountNote].filter(Boolean).join(" · ");
  return <div ref={panel} className="cc-discord-faces-panel" onFocus={e => { last.current = e.target; }}>
    <div className="cc-social-header">
      <strong><DiscordMark />{t(inbox ? "Messages" : "Discord")}</strong>
      {me && <span aria-label={myStatus} role="img"><i data-presence={state?.accountStatus ?? "unknown"} /><b>{me}</b></span>}
    </div>
    {inbox ? <div className="cc-inbox" role="group" aria-label={t("Messages")}>
      {dms.map(dm => {
        const message = discordMessagePreview(state?.accountId, dm.id);
        const text = message?.text ? discordPlainText(message.text.replace(/\|\|[\s\S]*?(?:\|\||$)/g, "•••"), message.refs)
          : message?.images?.length ? t("Image") : "";
        const when = message?.time ? new Date(message.time) : undefined;
        return <button key={dm.id} type="button" className="cc-inbox-row" data-cc-widget-control={"discord-inbox:" + dm.id}
          onClick={() => open(dm.id)} onFocus={e => revealDiscordControl(e.currentTarget)} aria-label={dm.name + (dm.unread ? ", " + t("{count} unread", { count: dm.unread }) : "") + (text ? ", " + text : "")}>
          <DiscordAvatar name={dm.name} src={dm.avatar} status={presenceOf(dm)} />
          <span><b>{dm.name}{pins.has(dm.id) && <DiscordIcon name="star" />}</b>
            <small>{text || activityOf(dm) || statusText(presenceOf(dm)) || t("Direct messages")}</small></span>
          <span>{when && Number.isFinite(+when) && <time>{when.toLocaleDateString() === new Date().toLocaleDateString()
            ? when.toLocaleTimeString(locale(), { hour: "2-digit", minute: "2-digit" })
            : when.toLocaleDateString(locale(), { day: "numeric", month: "short" })}</time>}
            {!!dm.unread && <em>{dm.unread}</em>}</span>
        </button>;
      })}
    </div> : <div className="cc-social-home">
      {face ? <>
        <FriendSpotlight face={face} active={active} account={liveAccount} open={() => open(face.dm, face.person)} />
        <div className="cc-discord-faces-grid" role="group" aria-label={t("Friends")}>
          {faces.map(f => <button key={f.key} type="button" className="cc-discord-face"
            data-cc-widget-control={"discord-" + f.key} aria-current={f === face}
            aria-label={f.name + (f.unread ? ", " + t("{count} unread", { count: f.unread }) : "")
              + (discordSpotlight(f).playing ? ", " + t("Playing {name}", { name: discordSpotlight(f).playing! }) : "")}
            onFocus={e => select(f, e.currentTarget)} onMouseEnter={() => setPicked(f.key)}
            onClick={() => open(f.dm, f.person)}>
            <span><DiscordAvatar name={f.name} src={f.avatar} size="lg" status={f.status} />
              {f.pinned && <span className="cc-discord-favourite" aria-hidden="true"><DiscordIcon name="star" /></span>}
              {discordSpotlight(f).playing && <span className="cc-discord-playing" aria-hidden="true"><DiscordIcon name="gamepad" /></span>}</span>
            <b>{f.name}</b>
          </button>)}
        </div></> : <div className="cc-widget-state"><p>{t("Nobody online")}</p><span>{t("Friends who come online show here.")}</span></div>}
      <button type="button" className="cc-inbox-open" data-cc-widget-control="discord-messages"
        onClick={() => dms.length ? change(true) : leave(() => openDiscordSection("dms"), false, true)}>
        <DiscordIcon name="message" />{t("Messages")}
      </button>
    </div>}
  </div>;
}

type AppBrand = { mark: ReactNode; color: string; surface: string };

const appBrands: Record<string, AppBrand> = {
  spotify: { mark: <path d={siSpotify.path} />, color: "#1ed760", surface: "#121212" },
  youtube: { mark: <path d={siYoutube.path} />, color: "#ff0033", surface: "#fff" },
  "youtube music": { mark: <path d={siYoutubemusic.path} />, color: "#ff0033", surface: "#111" },
  discord: { mark: <path d={siDiscord.path} />, color: "#fff", surface: "#5865f2" },
  netflix: { mark: <path d={siNetflix.path} />, color: "#e50914", surface: "#141414" },
  twitch: { mark: <path d={siTwitch.path} />, color: "#9146ff", surface: "#f4ebff" },
  steam: { mark: <path d={siSteam.path} />, color: "#fff", surface: "#171a21" },
  firefox: { mark: <path d={siFirefox.path} />, color: "#ff7139", surface: "#20123a" },
  "google chrome": {
    mark: <>
      <path fill="#ea4335" d="M12 2a10 10 0 0 0-8.66 5l4.33 7.5A5 5 0 0 1 12 7h8.66A10 10 0 0 0 12 2Z" />
      <path fill="#fbbc04" d="M20.66 7H12a5 5 0 0 1 4.33 7.5L12 22A10 10 0 0 0 20.66 7Z" />
      <path fill="#34a853" d="m12 22 4.33-7.5a5 5 0 0 1-8.66 0L3.34 7A10 10 0 0 0 12 22Z" />
      <circle cx="12" cy="12" r="4.25" fill="#4285f4" />
    </>, color: "#4285f4", surface: "#fff",
  },
  "geforce now": { mark: <path d={siNvidia.path} />, color: "#76b900", surface: "#1a1a1a" },
  plex: { mark: <path d={siPlex.path} />, color: "#e5a00d", surface: "#1f1f1f" },
  "vlc media player": { mark: <path d={siVlcmediaplayer.path} />, color: "#ff8800", surface: "#fff" },
  whatsapp: { mark: <path d={siWhatsapp.path} />, color: "#fff", surface: "#008069" },
};

function WidgetAppIcon({ app, running = false }: { app: Game; running?: boolean }) {
  const name = app.name.trim().toLowerCase().replace(/\s+/g, " ");
  const brand = appBrands[name];
  const style = brand ? { "--cc-app-brand-ink": brand.color, "--cc-app-brand-bg": brand.surface } as CSSProperties : undefined;
  return <span className="cc-app-icon" style={style} aria-hidden="true">
    {brand ? <svg viewBox="0 0 24 24" fill="currentColor">{brand.mark}</svg>
      : <AsterIcon name={name === "disney+" ? "video" : name.split(" ")[0]} />}
    <Img srcs={app.art.icon} trim />
    {running && <span className="live-dot" />}
  </span>;
}

function openWidgetApp(app: Game, running: boolean, leave: LeaveCenter) {
  leave(() => {
    if (running) void api.switchToGame(app.id).then((ok) => { if (!ok) toast(t("Could not switch to the app"), "warn"); })
      .catch(() => toast(t("Could not switch to the app"), "warn"));
    else void launch(app);
  }, false);
}

function AppsWidget({ back, leave }: { back: () => void; leave: LeaveCenter }) {
  const games = useStore((s) => s.games);
  const running = useStore((s) => s.running);
  const apps = games.filter((game) => game.kind === "app" && !game.hidden);
  const activeApps = new Set(running.filter((item) => item.detected).map((item) => item.id));
  const [selected, setSelected] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const present = useIsPresent();
  const grid = useRef<HTMLDivElement>(null);
  const view = useRef<HTMLDivElement>(null);
  const add = useRef<HTMLButtonElement>(null);
  const ids = [...apps.map((app) => app.id), "add"];
  const columns = useGridColumns(grid, ids.length);
  const index = Math.max(0, ids.indexOf(selected ?? ""));
  const current = apps[index];
  useScrollFocus(view, ids[index]);
  const open = (app: Game) => openWidgetApp(app, activeApps.has(app.id), leave);
  const openAdd = () => { setSelected("add"); setAdding(true); };
  const closeAdd = () => { setAdding(false); requestAnimationFrame(() => add.current?.focus({ preventScroll: true })); };
  useInput((action) => {
    if (action === "home") return false;
    if (action === "b") return back();
    if (action === "a") return current ? open(current) : openAdd();
    if (action === "x") return openAdd();
    const column = index % columns;
    const row = Math.floor(index / columns);
    let next = index;
    if (action === "left" && column > 0) next -= 1;
    else if (action === "right" && column < columns - 1 && ids[index + 1]) next += 1;
    else if (action === "up" && row > 0) next -= columns;
    else if (action === "down" && ids[(row + 1) * columns]) next = Math.min(index + columns, ids.length - 1);
    return next === index ? "edge" : setSelected(ids[next]);
  }, CENTER_PRIORITY + 1, present && !adding);
  useHints(current ? [["a", "Open"], ["x", "Add app"], ["b", "Back"]] : [["a", "Add app"], ["b", "Back"]], CENTER_PRIORITY + 1, present && !adding);
  const title = t(WIDGET_TITLES.apps);
  return <section className="cc-app-gallery" aria-label={title}>
    <div className="cc-widget-heading"><h2>{title}</h2></div>
    <SetupScroll label={title} viewportRef={view} className="cc-app-gallery-scroll" frameClassName="is-panel-list">
      <div className="cc-app-gallery-grid" ref={grid} inert={adding}>
        {apps.map((app, i) => <button type="button" className={`cc-app-gallery-item${i === index ? " is-focused" : ""}`}
          key={app.id} onFocus={() => setSelected(app.id)} onClick={() => open(app)}>
          <WidgetAppIcon app={app} running={activeApps.has(app.id)} />
          <span className="cc-app-gallery-name">{app.name}</span>
        </button>)}
        <button type="button" ref={add} className={"cc-app-gallery-item cc-app-gallery-add" + (!current ? " is-focused" : "")}
          onFocus={() => setSelected("add")} onClick={openAdd}>
          <span className="cc-app-icon" aria-hidden="true">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round"><path d="M12 5v14M5 12h14" /></svg>
          </span>
          <span className="cc-app-gallery-name">{t("Add app")}</span>
        </button>
      </div>
    </SetupScroll>
    {adding && present && <AddApp onClose={closeAdd} inputPriority={CENTER_PRIORITY + 2} />}
  </section>;
}

function AppsPreview({ leave }: { leave: LeaveCenter }) {
  const games = useStore((s) => s.games);
  const running = useStore((s) => s.running);
  const { activeApps, top } = useMemo(() => {
    const activeApps = new Set(running.filter((r) => r.detected).map((r) => r.id));
    const top = games.filter((game) => game.kind === "app" && !game.hidden)
      .sort((a, b) => Number(activeApps.has(b.id)) - Number(activeApps.has(a.id))).slice(0, 4);
    return { activeApps, top };
  }, [games, running]);
  if (!top.length) return <p className="cc-card-muted">{t("No apps available")}</p>;
  return <div className="cc-app-strip">
    {top.map((app) => <button key={app.id} type="button" data-cc-widget-control={app.id} aria-label={app.name}
      onClick={() => openWidgetApp(app, activeApps.has(app.id), leave)}>
      <WidgetAppIcon app={app} running={activeApps.has(app.id)} />
    </button>)}
  </div>;
}


export function NewsWidget({ back = () => {}, primary = false, initialArticle }: { back?: () => void; primary?: boolean; initialArticle?: Headline | null }) {
  const feeds = useStore(configuredNewsFeeds);
  const topics = useStore((s) => s.settings?.aster?.newsTopics);
  const { headlines, loading, refresh } = useNewsHeadlines(topics?.length === 0 ? NO_NEWS_FEEDS : feeds);
  const [article, setArticle] = useState<Headline | null>(initialArticle ?? null);
  const [category, setCategory] = useState("all");
  const [selected, setSelected] = useState<string | null>(null);
  const priority = primary ? Layer.view : CENTER_PRIORITY + 1;
  const included = NEWS_CATEGORIES.filter(([id]) => topics === undefined || topics.includes(id));
  const categories = [{ id: "all", label: t("All news") }, ...included.map(([id, label]) => ({ id, label: t(label) }))];
  const activeCategory = categories.some(({ id }) => id === category) ? category : "all";
  const articles = headlines.filter((item) => showsNewsTopic(item, topics) &&
    (activeCategory === "all" || item.categories.some((id) => id === activeCategory))).slice(0, 56);
  const accentImage = useArticleImage(primary ? article ?? articles.find((item) => item.key === selected) ?? articles[0] : null);
  useVisibleArtworkAccent("news", accentImage, primary);
  const reader = <AnimatePresence>{article && <NewsReader key={article.key} article={article} priority={primary ? Layer.page + 1 : priority}
    onBack={initialArticle ? back : () => setArticle(null)} />}</AnimatePresence>;
  return <>{reader}{!article && <NewsBoard headlines={articles} categories={categories} category={activeCategory} onCategory={setCategory}
    selected={selected} onSelect={setSelected} onOpen={setArticle}
    onRefresh={refresh} onBack={back} loading={loading}
    status={t(topics?.length === 0 ? "No news topics selected" : loading ? "Loading headlines…" : feeds.length ? "No headlines available" : "Add a feed to see headlines here")}
    priority={priority} primary={primary} />}</>;
}



