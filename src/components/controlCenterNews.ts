import { useEffect, useMemo, useState, useSyncExternalStore, type Dispatch, type SetStateAction } from "react";
import { invoke } from "@tauri-apps/api/core";
import { isTauri } from "../api";
import { artEdge, isScalableArt, thumbSrc } from "../artLoader";
import { publicText } from "../asterApi";
import { cachedNews, saveNewsSnapshot } from "./newsCache";
import { newsSourceCatalog } from "./newsSourceCatalog";
import { googleNewsFeedSite, newsSourceName, removedNewsSource } from "./newsSourceName";
import { newsPlainText } from "./newsArticleBlocks";

export { removedNewsSource } from "./newsSourceName";

export const NEWS_CATEGORIES = [
  ["politics", "Politics"], ["sports", "Sports"], ["games", "Gaming"], ["music", "Music"],
  ["cinema", "Movies & series"], ["tech", "Technology"], ["art", "Art"],
] as const;
export type NewsCategory = typeof NEWS_CATEGORIES[number][0];
export const NEWS_TOPICS = NEWS_CATEGORIES.map(([id]) => id);
export type NewsFeed = { url: string; name: string; tags?: NewsCategory[] };

const categoryNames: Record<NewsCategory, RegExp> = {
  politics: /politi[ckq]|government|parlament|élection|eleccion|полит/i,
  sports: /sport|calcio|futbol|football|basket|tennis|спорт/i,
  games: /games?|gaming|videogioch|videojuegos|spiele|jeux|игр|гејминг/i,
  music: /music|musik|musique|concert|musica|музык|музик/i,
  cinema: /cinema|film|movies?|series|television|kino|кино|филм/i,
  tech: /tech|tecnolog|technolo|informat|smartphone|технолог/i,
  art: /^(art|arte|arts)$|culture|cultura|museum|museo|культур|искусств|култур|уметност/i,
};

function categoriesFor(labels: readonly string[]) {
  return NEWS_CATEGORIES.map(([id]) => id).filter((id) => labels.some((label) => categoryNames[id].test(label.trim())));
}

const languageRegions: Record<string, string> = {
  it: "IT", fr: "FR", de: "DE", es: "ES", en: "US", pt: "PT", zh: "CN", ja: "JP", pl: "PL", tr: "TR",
  uk: "UA", ko: "KR", nl: "NL", sv: "SE", cs: "CZ", "es-419": "MX", ro: "RO", el: "GR", id: "ID",
  th: "TH", da: "DK", bg: "BG", hu: "HU", fi: "FI", no: "NO", nb: "NO", vi: "VN", ru: "RU",
};
const feedCache = new Map<string, NewsFeed[]>();
const defaultItalianSourceNames = [
  "Il Post", "Il Sole 24 Ore", "Tom's Hardware Italia", "BadTaste",
  "Rolling Stone Italia", "Fanpage", "Multiplayer.it", "IGN Italia",
];
const publisherFeeds: Record<string, string> = {
  "rainews.it": "https://www.rainews.it/rss/tutti",
  "tg24.sky.it": "https://tg24.sky.it/rss/tg24.xml",
  "corriere.it": "https://www.corriere.it/rss/homepage.xml",
  "repubblica.it": "https://www.repubblica.it/rss/homepage/rss2.0.xml",
  "ilsole24ore.com": "https://www.ilsole24ore.com/rss/italia.xml",
  "dday.it": "https://www.dday.it/rss",
  "everyeye.it": "https://www.everyeye.it/feed/feed_news_rss.asp",
  // Verified with Aster's user agent: these publishers' own feeds link straight to the article, which the reader
  // can open, while Google News links only lead to a redirect page.
  "gamberorosso.it": "https://www.gamberorosso.it/feed/",
  "npr.org": "https://feeds.npr.org/1001/rss.xml",
  "franceinfo.fr": "https://www.franceinfo.fr/titres.rss",
  "4gamer.net": "https://www.4gamer.net/rss/index.xml",
};

// Saved profiles keep the catalog address as the feed identity; these are only the addresses actually requested.
// Il Post's CDN blocks /feed/ with HTTP 403 and serves its RSS at /feed, the address in the feed's own atom:link.
const feedAddresses: [RegExp, string][] = [
  [/^https:\/\/(?:www\.)?ilpost\.it\/feed\/?$/i, "https://www.ilpost.it/feed"],
  // 3DJuegos moved its RSS: /feed now answers 404.
  [/^https:\/\/(?:www\.)?3djuegos\.com\/feed\/?$/i, "https://www.3djuegos.com/index.xml"],
];

export function feedFetchAddress(url: string) {
  return feedAddresses.find(([pattern]) => pattern.test(url))?.[1] ?? url;
}

function googleNews(url: URL) { return url.hostname === "news.google.com"; }

function publisherFeed(url: string) {
  try {
    const source = googleNewsFeedSite(new URL(url));
    return source ? publisherFeeds[source.replace(/^www\./, "")] : undefined;
  } catch {
    return undefined;
  }
}
// Aster falls back to English for Macedonian and Albanian. Preserve the
// system region for news without changing the interface language.
function macedonianLocale(tag: string) {
  if (!tag.toLowerCase().includes("mk")) return false;
  try {
    const locale = new Intl.Locale(tag.replaceAll("_", "-"));
    return locale.language === "mk" || locale.region === "MK";
  } catch { return false; }
}

export function newsCountryFor(language: string, saved?: string, system = globalThis.navigator?.language) {
  if (saved && Object.hasOwn(newsSourceCatalog, saved)) return saved;
  const tag = language.toLowerCase().replaceAll("_", "-");
  if (macedonianLocale(tag) || (tag === "en" && system && macedonianLocale(system))) return "MK";
  const [base, region] = tag.split("-");
  if ((base === "pt" || base === "es") && region && Object.hasOwn(newsSourceCatalog, region.toUpperCase())) return region.toUpperCase();
  return languageRegions[tag] ?? languageRegions[base] ?? "US";
}
export const NEWS_COUNTRIES = Object.keys(newsSourceCatalog);

export function newsFeedsForCountry(country: string) {
  return (newsSourceCatalog[country] ?? []).map(({ name, url, tags }) => ({ name, url, tags: categoriesFor(tags) }));
}

/** Request 158, Andrea: «Togli Eurosport e la Gazzetta dello Sport. OVUNQUE». Neither is offered any more, and
 *  saved profiles lose them too: their own feeds and the Google News searches of their sites. */
export function migrateNewsFeeds(feeds: readonly NewsFeed[]): readonly NewsFeed[] {
  return feeds.some(({ url }) => removedNewsSource(url)) ? feeds.filter(({ url }) => !removedNewsSource(url)) : feeds;
}

export function availableNewsFeeds(language: string) {
  return newsFeedsForCountry(newsCountryFor(language));
}

export function defaultNewsFeeds(language: string, saved?: string) {
  return defaultNewsFeedsForCountry(newsCountryFor(language, saved));
}

export function defaultNewsFeedsForCountry(region: string) {
  const existing = feedCache.get(region);
  if (existing) return existing;
  const mapped = newsFeedsForCountry(region);
  if (region === "IT") {
    const byName = new Map(mapped.map((feed) => [feed.name, feed]));
    const feeds = defaultItalianSourceNames.flatMap((name) => {
      const feed = byName.get(name);
      return feed ? [feed] : [];
    });
    feedCache.set(region, feeds);
    return feeds;
  }
  const prioritized = NEWS_CATEGORIES.flatMap(([id]) => {
    const match = mapped.find((feed) => feed.tags.includes(id));
    return match ? [match] : [];
  });
  const feeds = [...new Map([...prioritized, ...mapped].map((feed) => [feed.url, feed])).values()].slice(0, 8);
  feedCache.set(region, feeds);
  return feeds;
}


export interface Headline {
  key: string;
  title: string;
  url: string;
  summary: string;
  feedContent?: string;
  author?: string;
  source: string;
  date: number;
  categories: NewsCategory[];
  image?: string;
}

export function showsNewsTopic(headline: Headline, topics?: readonly NewsCategory[]) {
  return topics === undefined || headline.categories.some((category) => topics.includes(category));
}

export function feedUrl(source: string, base?: string) {
  try {
    const url = new URL(source, base);
    return url.protocol === "https:" && !url.username && !url.password ? url.href : null;
  } catch {
    return null;
  }
}

function linkedImage(source: string | null | undefined, base: string) {
  // Ekstra Bladet's thumbnails are unfilled templates («…/{representation}/…»): no picture, so the page's is used.
  if (source && /\{[^}]*\}/.test(source)) return undefined;
  return source?.trim() ? feedUrl(source, base) ?? undefined : undefined;
}

function markupImage(markup: string, base: string) {
  if (!markup.includes("<")) return undefined;
  const template = document.createElement("template");
  template.innerHTML = markup.slice(0, 100_000);
  for (const node of template.content.querySelectorAll("img")) {
    const url = linkedImage(node.getAttribute("src"), base);
    if (url) return url;
  }
}

function feedImage(entry: Element, base: string, articleUrl: string) {
  const content = Array.from(entry.getElementsByTagNameNS("http://search.yahoo.com/mrss/", "content"));
  const enclosures = Array.from(entry.children).filter((node) =>
    node.localName === "enclosure" || (node.localName === "link" && node.getAttribute("rel") === "enclosure"));
  const imageMedia = [...content, ...enclosures].filter((node) =>
    node.getAttribute("medium") === "image" || node.getAttribute("type")?.toLowerCase().startsWith("image/"));
  const thumbs = entry.getElementsByTagNameNS("http://search.yahoo.com/mrss/", "thumbnail");
  for (const node of [...imageMedia, ...Array.from(thumbs)]) {
    const url = linkedImage(node.getAttribute("url") ?? node.getAttribute("href"), base);
    if (url) return url;
  }
  for (const node of Array.from(entry.children)) {
    if (["encoded", "content", "description", "summary"].includes(node.localName)) {
      const url = markupImage(node.textContent ?? "", articleUrl);
      if (url) return url;
    }
  }
}

function hostOf(address: string) {
  try { return new URL(address).hostname; } catch { return ""; }
}

/** One outlet per feed (its own RSS, or a Google News search limited to its site): its items carry its name. */
function singleSourceFeed(url: string) {
  try {
    const feed = new URL(url);
    return !googleNews(feed) || /^site:/i.test(feed.searchParams.get("q")?.trim() ?? "");
  } catch { return true; }
}

/** The name to show for a feed: the saved/curated one, cleaned of tab-title clutter for feeds added by hand. */
export function newsFeedName(feed: Pick<NewsFeed, "name" | "url">) {
  return newsSourceName(feed.name, feed.url) || feed.name;
}

function decodeFeedText(text: string) {
  return newsPlainText(text);
}

const titleLetters = (text: string) => text.normalize("NFKD").toLowerCase().replace(/[^\p{L}\p{N}]/gu, "");

/** Google News appends the outlet to the headline, not always as its <source> spells it:
 *  «… - Eurosport.it», «… - Eurosport», «… | Eurosport IT» for the source «Eurosport.it». */
export function withoutPublisher(title: string, publisher: string) {
  const match = /^(.{8,}?)\s+[-–—|]\s+([^-–—|]{2,60})$/.exec(title);
  if (!match) return title;
  const tail = titleLetters(match[2]);
  const own = titleLetters(publisher);
  return tail && own && (tail === own || own.startsWith(tail) || tail.startsWith(own)) ? match[1].trim() : title;
}

/** Google News «descriptions» are the headline again plus the outlet's name: no summary at all. */
export function summaryBeyondTitle(summary: string, headline: string, publisher = "") {
  const rest = titleLetters(summary);
  const title = titleLetters(headline);
  if (!rest || !title || !rest.startsWith(title)) return summary;
  const tail = rest.slice(title.length);
  return !tail || tail === titleLetters(publisher) || titleLetters(publisher).startsWith(tail) || tail.length <= 3 ? "" : summary;
}

export function readFeed(xml: string, base: string, fallback: string, tags: readonly NewsCategory[] = []) {
  const root = new DOMParser().parseFromString(xml, "application/xml").documentElement;
  const value = (element: Element, ...labels: string[]) =>
    Array.from(element.children).find((child) => labels.includes(child.localName))?.textContent?.trim() ?? "";
  const rss = Array.from(root.children).find((child) => child.localName === "channel");
  if (!rss && root.localName !== "feed") throw Error("The address did not return an RSS or Atom feed");
  // A curated name (the catalog's, or one already saved) wins over the feed's own title, which is
  // written for a browser tab; a bare host given as fallback is only a last resort.
  const curated = fallback && !/^https?:/i.test(fallback) && fallback !== hostOf(base) ? fallback : "";
  const source = curated || newsSourceName(value(rss ?? root, "title"), base) || fallback;
  // RSS 1.0 (RDF, e.g. 4Gamer) keeps its items next to <channel>, not inside it.
  const entries = rss && !Array.from(rss.children).some((child) => child.localName === "item") && root.localName === "RDF" ? root.children : (rss ?? root).children;
  const items: Headline[] = [];
  for (const element of Array.from(entries).filter((child) => child.localName === "item" || child.localName === "entry").slice(0, 35)) {
    // Atom: the alternate link's href (an enclosure <link> may carry an image address as text, as DDay.it does).
    const alternate = Array.from(element.children)
      .find((child) => child.localName === "link" && (!child.getAttribute("rel") || child.getAttribute("rel") === "alternate"));
    const href = alternate?.getAttribute("href") || alternate?.textContent?.trim() || value(element, "link") || "";
    const title = decodeFeedText(value(element, "title"));
    const url = href && feedUrl(href, base);
    if (!title || !url) continue;
    const supplied = value(element, "description", "summary");
    const summary = supplied && supplied.length <= 2000
      ? decodeFeedText(supplied)
        // WordPress feed footer («The post … first appeared on …», «L'articolo … proviene da …»).
        .replace(/\s*(?:The post .{1,300} (?:first )?appeared first on|The post .{1,300} first appeared on|L['’]articolo .{1,300} proviene da) .{1,120}$/i, "").trim() : "";
    const publisher = value(element, "source");
    const publisherAddress = Array.from(element.children).find((child) => child.localName === "source")?.getAttribute("url");
    if (removedNewsSource(url, publisher || source) || (publisherAddress && removedNewsSource(publisherAddress))) continue;
    const author = decodeFeedText(value(element, "creator")).slice(0, 120);
    const content = Array.from(element.children).find(child => child.localName === "encoded" || child.localName === "content" && !child.hasAttribute("url"));
    const feedContent = content?.children.length ? content.innerHTML : content?.textContent?.trim();
    const label = publisher ? newsSourceName(publisher, url) || publisher : source;
    const headline = publisher ? withoutPublisher(title, publisher) : title;
    items.push({
      key: url, title: headline, url, summary: summaryBeyondTitle(summary, headline, publisher), source: label,
      ...(feedContent && feedContent !== supplied && feedContent.length < 180_000 ? { feedContent } : {}),
      ...(author && !/https?:\/\/|@/.test(author) ? { author } : {}),
      date: Date.parse(value(element, "pubDate", "published", "updated")) || 0,
      categories: [...new Set([...tags, ...categoriesFor(Array.from(element.children)
        .filter((node) => node.localName === "category")
        .map((node) => node.getAttribute("term") ?? node.textContent ?? ""))])],
      image: feedImage(element, base, url),
    });
  }
  return { source, items };
}

const FEED_FRESH_MS = 15 * 60_000;
const FEED_RETRY_MS = 60_000;
type FeedEntry = { items: Headline[]; loading: boolean; nextCheck: number };
const headlinesByFeed = new Map<string, FeedEntry>();

// The last headlines of each feed, also kept in localStorage: unlike IndexedDB it reads synchronously,
// so the News tab paints the previous session's wall (titles, sources, image addresses) on its first
// frame and refreshes it in the background (stale-while-revalidate).
const QUICK_KEY = "aster.news.headlines.v1";
const QUICK_ITEMS = 30;
type QuickSnapshot = Record<string, { savedAt: number; items: Headline[] }>;

function cleanHeadline(item: Headline): Headline {
  return { ...item, title: newsPlainText(item.title), summary: newsPlainText(item.summary || ""),
    source: newsPlainText(item.source || ""), author: item.author ? newsPlainText(item.author) : undefined };
}

function cleanHeadlines(items: readonly Headline[]) {
  return items.filter(item => item && typeof item.url === "string" && Array.isArray(item.categories))
    .map(cleanHeadline).filter(item => item.title);
}

function readQuick(): QuickSnapshot {
  try {
    const saved = JSON.parse(localStorage.getItem(QUICK_KEY) ?? "{}");
    return saved && typeof saved === "object" && !Array.isArray(saved) ? saved : {};
  } catch { return {}; }
}

function saveQuick(url: string, items: readonly Headline[]) {
  try {
    const all = readQuick();
    all[url] = { savedAt: Date.now(), items: items.slice(0, QUICK_ITEMS).map(({ feedContent: _content, ...item }) =>
      ({ ...item, summary: item.summary.slice(0, 280) })) };
    // Keep the most recently refreshed feeds when the profile follows many.
    const kept = Object.entries(all).sort((a, b) => b[1].savedAt - a[1].savedAt).slice(0, 16);
    localStorage.setItem(QUICK_KEY, JSON.stringify(Object.fromEntries(kept)));
  } catch { /* Storage full or unavailable: IndexedDB still has the feed. */ }
}

for (const [url, snapshot] of Object.entries(readQuick())) {
  if (!Array.isArray(snapshot?.items) || !Number.isFinite(snapshot.savedAt) || Date.now() - snapshot.savedAt > 3 * 86_400_000) continue;
  const items = cleanHeadlines(snapshot.items);
  if (items.length) headlinesByFeed.set(url, { items, loading: false, nextCheck: snapshot.savedAt + FEED_FRESH_MS });
}
const onHeadlinesChanged = new Set<() => void>();
let headlinesVersion = 0;

function subscribeHeadlines(listener: () => void) {
  onHeadlinesChanged.add(listener);
  return () => { onHeadlinesChanged.delete(listener); };
}

function publishHeadlines() {
  headlinesVersion += 1;
  onHeadlinesChanged.forEach((listener) => listener());
}

function requestHeadlines(feeds: readonly NewsFeed[], refresh = false) {
  let started = false;
  for (const { url, name } of feeds) {
    const existing = headlinesByFeed.get(url);
    if (existing && (existing.loading || (!refresh && existing.nextCheck > Date.now()))) continue;
    const entry = { items: existing?.items ?? [], loading: true, nextCheck: Date.now() + FEED_RETRY_MS };
    headlinesByFeed.set(url, entry);
    started = true;
    const read = (address: string) => publicText(address).then((xml) =>
      readFeed(xml, address, name).items);
    const official = publisherFeed(url);
    const postIndex = /^https:\/\/(?:www\.)?ilpost\.it\/feed\/?$/i.test(url)
      ? "https://news.google.com/rss/search?q=site%3Ailpost.it&hl=it&gl=IT&ceid=IT%3Ait" : undefined;
    void (async () => {
      try {
        if (!existing) {
          const snapshot = await cachedNews("feeds", url);
          if (snapshot) {
            entry.items = cleanHeadlines(snapshot.value);
            if (!refresh && entry.items.length && snapshot.savedAt + FEED_FRESH_MS > Date.now()) {
              entry.nextCheck = snapshot.savedAt + FEED_FRESH_MS;
              return;
            }
            if (entry.items.length) publishHeadlines();
          }
        }
        const primary = read(official ?? feedFetchAddress(url));
        const fallback = official ? feedFetchAddress(url) : postIndex;
        const items = await (fallback ? primary.then(rows => rows.length ? rows : read(fallback), () => read(fallback)) : primary);
        const clean = cleanHeadlines(items);
        if (!clean.length && (postIndex || entry.items.length)) return;
        entry.items = clean;
        entry.nextCheck = Date.now() + FEED_FRESH_MS;
        void saveNewsSnapshot("feeds", url, entry.items);
        saveQuick(url, entry.items);
      } catch { /* Keep the last successful feed while its source is unavailable. */ }
      finally { entry.loading = false; publishHeadlines(); }
    })();
  }
  if (started) publishHeadlines();
}

/**
 * Fetches the feeds ahead of time (at start-up), so the News tab opens on fresh headlines, and warms
 * the images of the first tiles. Feeds still fresh are left alone.
 */
export function preloadHeadlines(configured: readonly NewsFeed[]) {
  const feeds = migrateNewsFeeds(configured);
  requestHeadlines(feeds);
  const warm = () => {
    const images = feeds.flatMap(({ url }) => headlinesByFeed.get(url)?.items ?? [])
      .filter((item) => !removedNewsSource(item.url, item.source))
      .sort((a, b) => b.date - a.date).slice(0, 12).flatMap((item) => item.image ? [item.image] : []);
    // The scaled copy the widget and the board's lead tiles ask for, not the publisher's full-size original.
    for (const src of images) { const image = new Image(); image.decoding = "async"; image.src = isScalableArt(src) ? thumbSrc(src, artEdge.large()) : src; }
  };
  if (!feeds.some(({ url }) => headlinesByFeed.get(url)?.loading)) { warm(); return; }
  const done = subscribeHeadlines(() => {
    if (feeds.some(({ url }) => headlinesByFeed.get(url)?.loading)) return;
    done(); warm();
  });
}

export function useNewsHeadlines(configured: readonly NewsFeed[]) {
  const feeds = useMemo(() => migrateNewsFeeds(configured), [configured]);
  const version = useSyncExternalStore(subscribeHeadlines, () => headlinesVersion);
  useEffect(() => { requestHeadlines(feeds); }, [feeds]);
  const headlines = useMemo(() => {
    const items = feeds.flatMap((feed) => {
      const { url, tags } = feed;
      const name = singleSourceFeed(url) ? newsFeedName(feed) : undefined;
      return (headlinesByFeed.get(url)?.items ?? []).filter((item) => !removedNewsSource(item.url, item.source)).map((item) => ({
        ...item,
        source: name ?? (newsSourceName(item.source, item.url) || item.source),
        ...(tags?.length && !item.categories.length ? { categories: tags } : {}),
      }));
    });
    items.sort((a, b) => b.date - a.date || a.title.localeCompare(b.title));
    const unique = new Map<string, Headline>();
    for (const item of items) {
      const first = unique.get(item.url);
      unique.set(item.url, first ? {
        ...first, image: first.image ?? item.image, author: first.author ?? item.author,
        categories: [...new Set([...first.categories, ...item.categories])],
      } : item);
    }
    return [...unique.values()];
  }, [feeds, version]);
  return {
    headlines,
    loading: feeds.some(({ url }) => headlinesByFeed.get(url)?.loading !== false),
    refresh: () => requestHeadlines(feeds, true),
  };
}

type Preview = { until: number; image: Promise<string | undefined>; fromStorage?: string };
const previews = new Map<string, Preview>();

// ——— Card pictures for feeds that carry none (Google News, Eurosport…) ———————————————————————————————
// The article page is read in the background, two at a time, when the browser is idle; the answer (a miss too)
// is kept per article address so a card asks once. In Aster the page is read by the Rust side on the user's
// network (news_article_page with `picture`), which also resolves Google News links to the publisher.
const PICTURES_KEY = "aster.news.pictures.v1";
const PICTURE_HIT_MS = 7 * 86_400_000;
const PICTURE_MISS_MS = 6 * 3_600_000;
const MAX_PICTURES = 400;
type PictureMemo = Record<string, { image?: string; at: number; noPicture?: boolean }>;
let pictureMemo: PictureMemo | undefined;

function pictures(): PictureMemo {
  if (pictureMemo) return pictureMemo;
  try { pictureMemo = JSON.parse(localStorage.getItem(PICTURES_KEY) ?? "{}") as PictureMemo; } catch { pictureMemo = {}; }
  return pictureMemo ??= {};
}

function rememberedPicture(url: string) {
  const entry = pictures()[url];
  // Older entries could also mean that a request timed out. Keep the hits and recheck those misses once.
  if (!entry || (!entry.image && !entry.noPicture) || Date.now() - entry.at > (entry.image ? PICTURE_HIT_MS : PICTURE_MISS_MS)) return null;
  return entry;
}

function rememberPicture(url: string, image: string | undefined) {
  const memo = pictures();
  memo[url] = { image, at: Date.now(), noPicture: !image };
  const entries = Object.entries(memo);
  if (entries.length > MAX_PICTURES) {
    entries.sort((a, b) => a[1].at - b[1].at).slice(0, entries.length - MAX_PICTURES).forEach(([key]) => delete memo[key]);
  }
  try { localStorage.setItem(PICTURES_KEY, JSON.stringify(memo)); } catch { /* Storage full: the memory copy still helps. */ }
}

const pictureQueue: (() => void)[] = [];
let picturesRunning = 0;
const MAX_PICTURE_LOOKUPS = 2;

function whenIdle(run: () => void) {
  if (typeof requestIdleCallback === "function") requestIdleCallback(run, { timeout: 1500 });
  else setTimeout(run, 120);
}

function nextPicture() {
  while (picturesRunning < MAX_PICTURE_LOOKUPS && pictureQueue.length) {
    picturesRunning++;
    const task = pictureQueue.shift()!;
    whenIdle(task);
  }
}

/** Runs `lookup` in the low-priority queue: never more than two article pages at once. */
function queuedPicture(lookup: () => Promise<string | undefined>) {
  return new Promise<string | undefined>((resolve, reject) => {
    pictureQueue.push(() => {
      lookup().then(resolve, reject).finally(() => {
        picturesRunning--;
        nextPicture();
      });
    });
    nextPicture();
  });
}

/** og:image / twitter:image of a page read by the web view itself (outside Aster, during development). */
async function headPicture(url: string) {
  const html = await publicText(url);
  const end = html.toLowerCase().indexOf("</head>");
  const template = document.createElement("template");
  template.innerHTML = html.slice(0, end < 0 ? 120_000 : Math.min(end, 120_000));
  const meta = Array.from(template.content.querySelectorAll("meta[property], meta[name]"));
  const metadata = (name: string) => meta.find((item) =>
    (item.getAttribute("property") ?? item.getAttribute("name"))?.toLowerCase() === name)?.getAttribute("content");
  const canonical = feedUrl(metadata("og:url") ?? template.content.querySelector('link[rel="canonical"]')?.getAttribute("href") ?? url, url) ?? url;
  if (googleNews(new URL(canonical)) && metadata("og:type") !== "article") return undefined;
  for (const name of ["og:image:secure_url", "og:image", "twitter:image", "twitter:image:src"]) {
    const candidate = linkedImage(metadata(name), canonical);
    if (candidate) return candidate;
  }
  return undefined;
}

async function pagePicture(url: string) {
  if (!isTauri) return headPicture(url);
  const page = await invoke<{ url: string; image?: string }>("news_article_page", { url, picture: true });
  return linkedImage(page.image, feedUrl(page.url) ?? url);
}

/** Only re-read an article when its saved image actually failed, never on a valid cache hit. */
export function articleImage(url: string, broken?: string): Promise<string | undefined> {
  const cached = previews.get(url);
  if (cached && cached.until > Date.now() && (!broken || cached.fromStorage !== broken)) return cached.image;
  const image = cachedNews("articles", url).then(async (snapshot) => {
    if (!broken) {
      const remembered = rememberedPicture(url);
      // A renewed image URL can be newer than the article saved for offline reading.
      const saved = remembered?.image && remembered.at > (snapshot?.savedAt ?? 0)
        ? remembered.image : snapshot?.value.hero ?? remembered?.image;
      if (saved || remembered) {
        entry.fromStorage = saved;
        return saved;
      }
    }
    const found = await queuedPicture(() => pagePicture(url));
    if (previews.get(url) === entry) rememberPicture(url, found);
    return found;
  }).catch(() => {
    if (previews.get(url) === entry) previews.delete(url);
    return undefined;
  });
  const entry: Preview = { until: Date.now() + 20 * 60_000, image };
  if (previews.size >= 120) {
    const oldest = previews.keys().next().value;
    if (oldest) previews.delete(oldest);
  }
  previews.set(url, entry);
  return entry.image;
}

/** Only a failed cached link can trigger a second lookup. Never retry a failed image in this card. */
export async function cardPicture({ url, image }: Pick<Headline, "url" | "image">, broken: readonly string[]): Promise<string | undefined> {
  if (image && !broken.includes(image)) return image;
  const page = await articleImage(url);
  if (!page || !broken.includes(page)) return page;
  const fresh = await articleImage(url, page);
  return fresh && !broken.includes(fresh) ? fresh : undefined;
}

export function useArticleImage(headline: Headline | null | undefined): string | undefined {
  return useArticlePicture(headline).image;
}

/** Img renders this only after both the resized copy and its original have failed. */
export function FailedArticlePicture({ src, record }: { src: string; record: Dispatch<SetStateAction<readonly string[]>> }) {
  useEffect(() => {
    record(list => list.includes(src) ? list : [...list, src]);
  }, [src, record]);
  return null;
}

const noFailures: readonly string[] = [];

/** The picture, and whether the search for one is over: a card known to have none can give its room to the headline. */
export function useArticlePicture(headline: Headline | null | undefined, broken: readonly string[] = noFailures): { image: string | undefined; settled: boolean } {
  const url = headline?.url;
  const supplied = headline?.image;
  const direct = supplied && !broken.includes(supplied) ? supplied : undefined;
  const [resolved, setResolved] = useState<{ url: string; broken: readonly string[]; image: string | undefined }>();
  useEffect(() => {
    if (direct || !url) return;
    let active = true;
    void cardPicture({ url }, broken).then((image) => { if (active) setResolved({ url, broken, image }); });
    return () => { active = false; };
  }, [direct, url, broken]);
  const found = resolved?.broken === broken && resolved.url === url;
  return { image: direct ?? (found ? resolved.image : undefined), settled: Boolean(direct) || found };
}
