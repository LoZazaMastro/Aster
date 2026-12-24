import { invoke } from "@tauri-apps/api/core";
import { isTauri } from "../api";
import { publicDocument, publicText } from "../asterApi";
import { youtubeVideoId } from "../gameMedia";
import { cachedNews, saveNewsSnapshot } from "./newsCache";
import { newsSiteRule } from "./newsSiteRules";

/** «video» is a publisher's own player (IGN, Sky, Rai, Corriere, JW Player, Brightcove, Dailymotion…) or a plain <video> file. */
export type NewsEmbedProvider = "youtube" | "x" | "instagram" | "tiktok" | "threads" | "vimeo" | "facebook" | "bluesky" | "video";
export type NewsEmbed = {
  provider: NewsEmbedProvider;
  url: string;
  embedUrl?: string;
  youtubeId?: string;
  excerpt?: string;
  oEmbedUrl?: string;
  /** Still shown in the box until the user starts a «video» player. */
  poster?: string;
  title?: string;
  /** A direct MP4/WebM file, played by a <video> in the reader instead of a third-party page. */
  videoUrl?: string;
};
export type NewsArticleBlock =
  | { kind: "paragraph"; text: string }
  | { kind: "heading"; text: string }
  | { kind: "quote"; text: string }
  | { kind: "list"; items: string[]; ordered?: boolean }
  | { kind: "image"; url: string; alt?: string; caption?: string }
  | ({ kind: "embed" } & NewsEmbed);

const articleLimit = 2 * 1024 * 1024;
const maxBlocks = 384;
const maxEmbeds = 24;
const maxImages = 16;
const maxParagraph = 18_000;
const maxExcerpt = 850;
const articleCache = new Map<string, { until: number; request: Promise<NewsArticle> }>();
const articleCacheTtl = 30 * 60_000;
// 9: subscriber teasers are marked as such (saved copies of them were plain, «complete» articles).
const articleReaderRevision = 9;

function isGazzettaArticle(articleUrl: string) {
  const host = sourceUrl(articleUrl)?.hostname;
  return host === "gazzetta.it" || host === "www.gazzetta.it";
}

export type NewsArticle = {
  blocks: NewsArticleBlock[]; author?: string; hero?: string; partial?: boolean; saved?: boolean; readerRevision?: number;
  /** From the page's own data (see StructuredArticle): its title, standfirst and publication time (epoch ms). */
  title?: string; lead?: string; published?: number;
  /** The site answered with a bot check, an error page or a consent wall instead of the article. */
  blocked?: boolean;
  /** The publisher reserves this article for its own site. */
  publisherOnly?: boolean;
};

/** The story as the page's own data describes it: news_article/structured.rs (StructuredArticle) reads it
 *  from the HTML the hidden WebView returns. */
type StructuredBlock =
  | { kind: "paragraph" | "heading"; text: string }
  | { kind: "quote"; text: string; cite?: string }
  | { kind: "list"; items: string[]; ordered: boolean }
  | { kind: "image"; url: string; alt?: string; caption?: string }
  | { kind: "embed"; urls: string[] };
type StructuredArticle = {
  title?: string; lead?: string; hero?: string; author?: string; published?: string; publishedMs?: number;
  blocks: StructuredBlock[]; bodyHtml?: string;
};

/** Google News article links and publishers that turn away plain HTTP clients (Cloudflare, Akamai, DataDome)
 *  only show the article to a browser: Aster's own WebView2 opens them out of sight and hands back the page. */
async function browserPage(articleUrl: string) {
  if (!isTauri) throw Error("No browser page outside Aster");
  const page = await invoke<{ url: string; html: string; article?: StructuredArticle }>("news_article_page", { url: articleUrl });
  return { url: sourceUrl(page.url)?.href ?? articleUrl, html: page.html, article: page.article };
}

const readableLength = (blocks: readonly NewsArticleBlock[]) => blocks.reduce((length, block) =>
  length + (block.kind === "paragraph" || block.kind === "quote" || block.kind === "heading" ? block.text.length
    : block.kind === "list" ? block.items.join(" ").length : 0), 0);

/** Reader blocks from the page data, held to the same rules as the markup: validated embeds, no site furniture. */
function structuredBlocks(data: StructuredArticle, articleUrl: string): NewsArticleBlock[] {
  if (data.bodyHtml) return readNewsArticle("<article>" + data.bodyHtml.slice(0, articleLimit) + "</article>", articleUrl).blocks;
  const blocks: NewsArticleBlock[] = [];
  const seenText = new Set<string>();
  const seenMedia = new Set<string>();
  const text = (value: unknown) => typeof value === "string" ? compact(value, maxParagraph) : "";
  for (const block of Array.isArray(data.blocks) ? data.blocks.slice(0, maxBlocks) : []) {
    if (block.kind === "paragraph" || block.kind === "heading" || block.kind === "quote") {
      let value = text(block.text);
      if (!value || seenText.has(value) || (block.kind !== "quote" && isBoilerplate(value))) continue;
      seenText.add(value);
      const cite = block.kind === "quote" ? text(block.cite).slice(0, 160) : "";
      if (cite && !value.includes(cite)) value += " — " + cite;
      blocks.push({ kind: block.kind, text: value });
    } else if (block.kind === "list" && Array.isArray(block.items)) {
      const items = block.items.map((item) => text(item)).filter((item) => item && !isBoilerplate(item)).slice(0, 120);
      if (items.length) blocks.push({ kind: "list", items, ordered: block.ordered || undefined });
    } else if (block.kind === "image") {
      const url = pictureUrl(typeof block.url === "string" ? decodeEntities(block.url) : "", articleUrl);
      if (!url || /\.svg$/i.test(url.pathname) || decorativeImage(url) || decorativeHost.test(url.hostname)) continue;
      const key = imageKey(url);
      if (seenMedia.has(key) || seenMedia.size >= maxImages + maxEmbeds) continue;
      seenMedia.add(key);
      blocks.push({ kind: "image", url: url.href, alt: text(block.alt).slice(0, 300) || undefined, caption: text(block.caption).slice(0, 400) || undefined });
    } else if (block.kind === "embed" && Array.isArray(block.urls)) {
      const embed = block.urls.slice(0, 16).map((raw) => typeof raw === "string" ? newsEmbed(raw, articleUrl) ?? videoPlayerEmbed(raw, articleUrl) : null)
        .find((entry): entry is NewsEmbed => !!entry);
      const key = embed && (embed.embedUrl ?? embed.url);
      if (!embed || !key || seenMedia.has(key)) continue;
      seenMedia.add(key);
      blocks.push({ kind: "embed", ...embed });
    }
  }
  return blocks;
}

/** The markup's reading of the page completed with its data: the data's body where the site's rule says it is
 *  the article (Eurosport) or where the markup gave next to nothing, and its title, lead, picture, author, date. */
function withPageData(fromMarkup: NewsArticle, data: StructuredArticle | undefined, articleUrl: string): NewsArticle {
  if (!data || fromMarkup.blocked || fromMarkup.publisherOnly) return fromMarkup;
  const rule = newsSiteRule(sourceUrl(articleUrl)?.hostname);
  const blocks = structuredBlocks(data, articleUrl);
  const length = readableLength(blocks);
  const markupLength = readableLength(fromMarkup.blocks);
  const preferred = blocks.some((block) => block.kind === "paragraph") &&
    (rule?.structured ? length >= 200 : length >= 300 && (markupLength < 200 || (!!fromMarkup.partial && length > markupLength * 1.6)));
  const published = Date.parse(data.published ?? "") || (typeof data.publishedMs === "number" && data.publishedMs > 0 ? data.publishedMs : undefined);
  const hero = pictureUrl(data.hero, articleUrl)?.href;
  const meta = {
    title: compact(data.title, 400) || undefined, lead: compact(data.lead, 1200) || undefined, published,
  };
  if (!preferred) return { ...fromMarkup, ...meta, hero: fromMarkup.hero ?? hero, author: fromMarkup.author ?? (compact(data.author, 120) || undefined) };
  return { ...meta, blocks, hero: hero ?? fromMarkup.hero, author: compact(data.author, 120) || fromMarkup.author };
}

async function fetchArticle(articleUrl: string): Promise<NewsArticle> {
  if (isGazzettaArticle(articleUrl)) {
    const page = await publicDocument(articleUrl);
    if (!isGazzettaArticle(page.url)) return { blocks: [], blocked: true };
    return readNewsArticle(page.text, articleUrl, page.url);
  }
  const relay = sourceUrl(articleUrl)?.hostname === "news.google.com";
  let article: NewsArticle | null = null;
  let failure: unknown;
  if (!relay) {
    try { article = readNewsArticle(await publicText(articleUrl), articleUrl); } catch (error) { failure = error; }
    if (article && !article.blocked) return article;
    // Offline: a browser would not get further.
    if (!article && /could not reach/i.test(String(failure))) throw failure;
  }
  try {
    const page = await browserPage(articleUrl);
    const markup = readNewsArticle(page.html, page.url, page.url);
    const fromBrowser = isGazzettaArticle(page.url) ? markup : withPageData(markup, page.article, page.url);
    if (!fromBrowser.blocked) return fromBrowser;
    article ??= fromBrowser;
  } catch (error) { failure ??= error; }
  if (article) return article;
  throw failure ?? Error("Article unavailable");
}

// Older snapshots can contain markup in text fields and empty image addresses.
// Keep valid offline copies, including the original expiry and media references.
function savedArticle(value: NewsArticle, articleUrl: string): NewsArticle {
  const clean = (text?: string) => text && /[<&]/.test(text) ? newsPlainText(text) : text;
  const blocks: NewsArticleBlock[] = [];
  for (const block of value.blocks) {
    if (block.kind === "image") {
      const picture = pictureUrl(block.url, articleUrl);
      if (picture) blocks.push({ ...block, url: picture.href, alt: clean(block.alt), caption: clean(block.caption) });
    } else if (block.kind === "list") {
      const items = block.items.map(newsPlainText).filter(Boolean);
      if (items.length) blocks.push({ ...block, items });
    } else if (block.kind === "embed") {
      blocks.push({ ...block, title: clean(block.title), excerpt: clean(block.excerpt) });
    } else {
      const text = clean(block.text);
      if (text) blocks.push(text === block.text ? block : { ...block, text });
    }
  }
  return { ...value, blocks, title: clean(value.title), lead: clean(value.lead), author: clean(value.author),
    hero: pictureUrl(value.hero, articleUrl)?.href };
}

async function readArticleSnapshot(articleUrl: string): Promise<NewsArticle> {
  const previous = await cachedNews("articles", articleUrl);
  const gazzetta = isGazzettaArticle(articleUrl);
  const revision = gazzetta ? articleReaderRevision + 3 : articleReaderRevision;
  const cached = previous?.value?.readerRevision === revision && Array.isArray(previous.value.blocks)
    ? savedArticle(previous.value, articleUrl) : null;
  const snapshot = cached && (cached.blocks.length || cached.publisherOnly) ? cached : null;
  if (snapshot && previous && Date.now() - previous.savedAt < articleCacheTtl) return snapshot;
  try {
    const article = await fetchArticle(articleUrl);
    if (article.blocked) throw Error("The site did not serve the article");
    if (article.blocks.length || article.publisherOnly) {
      if (snapshot && article.partial && !snapshot.partial) return { ...snapshot, saved: true };
      void saveNewsSnapshot("articles", articleUrl, { ...article, readerRevision: revision });
      return article;
    }
    return snapshot ? { ...snapshot, saved: true } : article;
  } catch (error) {
    if (snapshot) return { ...snapshot, saved: true };
    if (gazzetta) return { blocks: [] };
    throw error;
  }
}

export function loadNewsArticle(articleUrl: string): Promise<NewsArticle> {
  const cached = articleCache.get(articleUrl);
  if (cached && cached.until > Date.now()) return cached.request;
  const request = readArticleSnapshot(articleUrl).then((article) => {
    const entry = articleCache.get(articleUrl);
    if (entry?.request === request) {
      entry.until = Date.now() + (article.saved || (!article.blocks.length && !article.publisherOnly) ? 30_000 : articleCacheTtl);
    }
    return article;
  }, (error: unknown) => {
    if (articleCache.get(articleUrl)?.request === request) articleCache.delete(articleUrl);
    throw error;
  });
  if (articleCache.size >= 40) articleCache.delete(articleCache.keys().next().value ?? "");
  articleCache.set(articleUrl, { until: Infinity, request });
  return request;
}
const omitted = "script,style,link,noscript,template,header,footer,nav,aside,form,svg,button,dialog,[hidden],[aria-hidden='true'],[role='navigation'],[role='complementary'],[role='dialog']";
const keywordContainers = [
  '[itemprop~="keywords"]',
  '[data-testid="article-tags"]',
  '[data-component="article-tags"]',
  '.tag__list', '.article-tags', '.article__tags', '.post-tags', '.entry-tags',
].join(",");
const keywordHeading = /^(?:tags?|parole chiave|keywords|mots.clés|schlagwörter|etiquetas|palabras clave|ключевые слова)\s*:?$/iu;
const actor = /^[\w.-]{1,80}$/;
const shortcode = /^[\w-]{1,40}$/;
const postId = /^\d{1,24}$/;
const did = /^did:(?:plc:[a-z2-7]{24}|web:[A-Za-z0-9._:-]{1,160})$/;
const rkey = /^[A-Za-z0-9._~-]{1,64}$/;

function sourceUrl(raw: string, base?: string) {
  if (!raw || raw.length > 2048 || /[\u0000-\u001f\u007f]/.test(raw.trim())) return null;
  try {
    const url = new URL(raw, base);
    if (!["http:", "https:"].includes(url.protocol) || url.username || url.password || url.port) return null;
    url.protocol = "https:";
    return url;
  } catch { return null; }
}

function pictureUrl(raw: string | undefined, articleUrl: string) {
  if (typeof raw !== "string") return null;
  const address = raw.trim();
  if (!address || address.startsWith("#")) return null;
  const url = sourceUrl(address, articleUrl);
  if (!url || url.href.split("#", 1)[0] === articleUrl.split("#", 1)[0]) return null;
  return url;
}

const oEmbed = (endpoint: string, url: string, extra = "") => endpoint + "?url=" + encodeURIComponent(url) + extra;

function blueskyFrame(identifier: string, key: string) {
  return did.test(identifier) && rkey.test(key) ? "https://embed.bsky.app/embed/" + identifier + "/app.bsky.feed.post/" + key : undefined;
}

function facebook(url: URL): NewsEmbed | null {
  const path = url.pathname;
  const video = /^\/(?:reel|[\w.-]+\/videos)\/([\w.-]{1,120})\/?$/.test(path) ||
    (path === "/watch/" && postId.test(url.searchParams.get("v") ?? ""));
  const post = /^\/[\w.-]+\/posts\/[\w.-]{1,120}\/?$/.test(path) ||
    (["/permalink.php", "/story.php"].includes(path) && postId.test(url.searchParams.get("story_fbid") ?? "") &&
      postId.test(url.searchParams.get("id") ?? ""));
  if (!video && !post) return null;
  const ref = "https://www.facebook.com" + path;
  const href = path === "/watch/" ? ref + "?v=" + url.searchParams.get("v")
    : path.endsWith(".php") ? ref + "?story_fbid=" + url.searchParams.get("story_fbid") + "&id=" + url.searchParams.get("id") : ref;
  return { provider: "facebook", url: href, embedUrl: "https://www.facebook.com/plugins/" + (video ? "video.php" : "post.php") +
    "?href=" + encodeURIComponent(href) + "&show_text=true",
  oEmbedUrl: oEmbed("https://graph.facebook.com/v25.0/oembed_" + (video ? "video" : "post"), href, "&omitscript=true") };
}

export function newsEmbed(raw: string, baseUrl?: string): NewsEmbed | null {
  const url = sourceUrl(raw, baseUrl);
  if (!url) return null;
  const host = url.hostname.replace(/^www\./, "");
  const [first = "", second = "", third = "", fourth = ""] = url.pathname.split("/").filter(Boolean);
  const youtubeId = youtubeVideoId(url.href);
  if (youtubeId) return { provider: "youtube", youtubeId, url: "https://www.youtube.com/watch?v=" + youtubeId,
    embedUrl: "https://www.youtube-nocookie.com/embed/" + youtubeId + "?playsinline=1" };

  switch (host) {
    case "x.com": case "twitter.com": case "mobile.twitter.com": case "mobile.x.com": case "platform.twitter.com": {
      const id = host === "platform.twitter.com" && url.pathname === "/embed/Tweet.html" ? url.searchParams.get("id")
        : first === "i" && second === "web" && third === "status" ? fourth : actor.test(first) && second === "status" ? third : null;
      if (!id || !postId.test(id)) return null;
      const href = "https://x.com/i/web/status/" + id;
      return { provider: "x", url: href, embedUrl: "https://platform.twitter.com/embed/Tweet.html?id=" + id + "&dnt=true",
        oEmbedUrl: oEmbed("https://publish.twitter.com/oembed", href, "&omit_script=1&dnt=1") };
    }
    case "instagram.com": {
      if (!["p", "reel", "tv"].includes(first) || !shortcode.test(second)) return null;
      const href = "https://www.instagram.com/" + first + "/" + second + "/";
      return { provider: "instagram", url: href, embedUrl: href + "embed/captioned/" };
    }
    case "tiktok.com": {
      const isPost = first.startsWith("@") && actor.test(first.slice(1)) && ["video", "photo"].includes(second);
      const id = isPost || (first === "player" && second === "v1") || (first === "embed" && second === "v2") ? third : "";
      if (!postId.test(id)) return null;
      const embedUrl = "https://www.tiktok.com/player/v1/" + id;
      return { provider: "tiktok", url: isPost ? "https://www.tiktok.com/" + first + "/" + second + "/" + id : embedUrl, embedUrl };
    }
    case "threads.com": case "threads.net": {
      const isPost = first.startsWith("@") && actor.test(first.slice(1)) && second === "post" && shortcode.test(third);
      if (isPost) {
        const href = "https://www.threads.com/" + first + "/post/" + third + "/";
        return { provider: "threads", url: href, embedUrl: href + "embed/",
          oEmbedUrl: oEmbed("https://graph.threads.com/oembed", href, "&omitscript=true") };
      }
      if (first !== "t" || !shortcode.test(second)) return null;
      const href = "https://www.threads.com/t/" + second + "/";
      return { provider: "threads", url: href, oEmbedUrl: oEmbed("https://graph.threads.com/oembed", href, "&omitscript=true") };
    }
    case "vimeo.com": case "player.vimeo.com": {
      const id = host === "player.vimeo.com" && first === "video" ? second : first;
      if (!postId.test(id)) return null;
      const candidate = (host === "player.vimeo.com" ? url.searchParams.get("h") : second) ?? "";
      const hash = /^[a-f0-9]{6,24}$/i.test(candidate) ? candidate : "";
      return { provider: "vimeo", url: "https://vimeo.com/" + id + (hash ? "/" + hash : ""),
        embedUrl: "https://player.vimeo.com/video/" + id + (hash ? "?h=" + hash + "&dnt=1" : "?dnt=1") };
    }
    case "facebook.com": case "m.facebook.com": {
      if (url.pathname === "/plugins/post.php" || url.pathname === "/plugins/video.php") {
        const target = sourceUrl(url.searchParams.get("href") ?? "");
        return target && ["facebook.com", "www.facebook.com", "m.facebook.com"].includes(target.hostname) ? facebook(target) : null;
      }
      return facebook(url);
    }
    case "bsky.app": case "embed.bsky.app": {
      const isFrame = host === "embed.bsky.app" && first === "embed" && third === "app.bsky.feed.post";
      const identity = second;
      const key = fourth;
      if (!(isFrame || (host === "bsky.app" && first === "profile" && third === "post")) ||
          (!actor.test(identity) && !did.test(identity)) || !rkey.test(key)) return null;
      // A profile handle must be resolved to a DID before it has an iframe URL.
      const href = "https://bsky.app/profile/" + identity + "/post/" + key;
      return { provider: "bluesky", url: href, embedUrl: blueskyFrame(identity, key),
        oEmbedUrl: oEmbed("https://embed.bsky.app/oembed", href, "&format=json") };
    }
    default: return null;
  }
}

/** Turns HTML entities left in text into characters. Some feeds escape their content twice
 *  («&amp;nbsp;»), so after parsing a literal «&nbsp;» or «&amp;» would show: decode until none is left. */
export function decodeEntities(text: string) {
  for (let pass = 0; pass < 3 && /&(?:#\d+|#x[\da-f]+|[a-z][\da-z]+);/i.test(text); pass++) {
    // Attribute parsing rejects partial names like "&copycat;". Escape every
    // other ampersand, including literal text and URL query separators.
    const escaped = text.replace(/&(?!(?:#\d+|#x[\da-f]+|[a-z][\da-z]+);)/gi, "&amp;")
      .replace(/"/g, "&quot;").replace(/</g, "&lt;");
    const decoded = templateFor('<span title="' + escaped + '"></span>').firstElementChild?.getAttribute("title");
    if (decoded == null || decoded === text) break;
    text = decoded;
  }
  return text;
}

// Keep comparisons and technical names such as vector<int> literal. An HTML
// attribute needs a value here so "A<B e C>D" is not mistaken for bold text.
const articleTag = /^<\/?(?:h[1-6]|a|p|br|hr|div|span|b|em|i|u|s|strong|small|mark|sub|sup|img|section|article|font|figure|figcaption|blockquote|li|ul|ol|table|tr|th|td|pre|code|time|label|button|video|picture|source|link|meta|aside|header|footer|del|ins|cite|q|abbr|bdi|bdo|wbr)(?:\s*\/?>|\s+[\w:-]+\s*=[^<>]*>)/i;
const ignoredTag = /^<\/?(?:script|style|iframe|svg|noscript|object|template)(?=[\s/>])/i;

/** Feed metadata may be CDATA, escaped markup or ordinary text. Keep parsing
 * inert and limited to display strings, never article markup or media URLs. */
export function newsPlainText(value: string) {
  if (typeof value !== "string" || !value) return "";
  const decoded = decodeEntities(value).replace(/<!\[CDATA\[([\s\S]*?)\]\]>/gi, "$1")
    .replace(/<\/(?:h[1-6]|p|strong|span|em)\s*$/i, "");
  let text = decoded;
  if (decoded.includes("<")) {
    // Pass only editorial tags to the inert template, even when a title
    // mixes markup and a literal comparison. Entities were already decoded.
    let markup = false;
    // A bare tag name mentioned in a sentence has no closing element.
    const mentionsScript = !/<\/script\b/i.test(decoded);
    const html = decoded.replace(/[<&]/g, (character, index) => {
      if (character === "&") return "&amp;";
      const rest = decoded.slice(index);
      if (mentionsScript && index > 0 && /^<script>/i.test(rest)) return "&lt;";
      if (!rest.startsWith("<!--") && !articleTag.test(rest) && !ignoredTag.test(rest)) return "&lt;";
      markup = true;
      return "<";
    });
    if (!markup) return decoded.replace(/\s+/g, " ").trim();
    const fragment = templateFor(html);
    fragment.querySelectorAll("script,style,noscript,iframe,svg,template,object").forEach(node => node.remove());
    fragment.querySelectorAll("br,hr,p,h1,h2,h3,h4,h5,h6,div,section,article,li,td,blockquote").forEach(node => {
      node.before(" ");
      node.after(" ");
    });
    text = fragment.textContent ?? "";
  }
  return text.replace(/\s+/g, " ").trim();
}

const compact = (value: string | null | undefined, limit: number) => newsPlainText(value ?? "").slice(0, limit);

function templateFor(value: string) {
  const template = document.createElement("template");
  template.innerHTML = value;
  return template.content;
}

const articleMedia = "img, a[href], iframe, embed, amp-youtube, lite-youtube, amp-twitter, amp-instagram, amp-tiktok, .twitter-tweet, .instagram-media, .tiktok-embed, .wp-block-embed__wrapper";

/** Every address an <img> may load, largest first: lazy loaders keep the real one in data-* attributes and
 *  put a blank or a tiny blurred copy in src. */
function imageCandidates(image: Element) {
  const picture = image.closest("picture");
  const nodes = [image, ...Array.from(picture?.querySelectorAll("source") ?? [])];
  const responsive = nodes.flatMap((node) =>
    ["data-srcset", "data-lazy-srcset", "data-src-set", "srcset"].flatMap((name) =>
      // A comma inside an address (CDN transforms such as «w_800,h_450») is not a separator: split before «, https».
      (node.getAttribute(name) ?? "").split(/\s*,\s*(?=(?:https?:)?\/\/|\/|[\w-]+\.[a-z]{3,4}\b)/i).map((entry) => {
        const [url, size] = entry.trim().split(/\s+/);
        return { url, width: size?.endsWith("x") ? parseFloat(size) * 720 : parseFloat(size ?? "") || 0 };
      })));
  const direct = ["data-src", "data-lazy-src", "data-original", "data-lazy", "data-full-url", "data-hi-res-src", "src"]
    .map((name) => image.getAttribute(name) ?? "");
  return [...responsive.sort((a, b) => b.width - a.width).map(({ url }) => url), ...direct]
    .filter((url) => url && !/^data:/i.test(url));
}

function structuredArticle(root: DocumentFragment, restricted = false): Record<string, unknown> | undefined {
  for (const script of [...root.querySelectorAll('script[type="application/ld+json"]')].slice(0, 30)) {
    try {
      const parsed: unknown = JSON.parse(script.textContent ?? "");
      const nodes = Array.isArray(parsed) ? parsed : [parsed];
      for (const node of nodes) {
        if (!node || typeof node !== "object") continue;
        const graph = Array.isArray(node["@graph"]) ? node["@graph"] : [];
        const article = [node, ...graph].find((entry) => entry && typeof entry === "object" &&
          [entry["@type"]].flat().some((type) => typeof type === "string" && /(?:Article|BlogPosting|Report)$/i.test(type)) &&
          (restricted ? entry.isAccessibleForFree === false || entry.isAccessibleForFree === "false"
            : typeof entry.articleBody === "string"));
        if (article) return article;
      }
    } catch { /* Invalid publisher metadata has no effect on the HTML body. */ }
  }
  return undefined;
}

function expectedProvider(node: Element): NewsEmbedProvider | undefined {
  if (node.matches(".twitter-tweet, amp-twitter")) return "x";
  if (node.matches(".instagram-media, amp-instagram, [data-instgrm-permalink]")) return "instagram";
  if (node.matches(".tiktok-embed, amp-tiktok")) return "tiktok";
  if (node.matches(".text-post-media, [data-text-post-permalink]")) return "threads";
  if (node.matches(".bluesky-embed, .bluesky-post")) return "bluesky";
  if (node.matches(".fb-post, .fb-video, amp-facebook")) return "facebook";
  if (node.matches("amp-youtube,lite-youtube")) return "youtube";
  return undefined;
}

function findEmbed(node: Element, base: string) {
  const provider = expectedProvider(node);
  const candidates = ["data-instgrm-permalink", "data-text-post-permalink", "data-href", "data-embed-url", "data-url", "cite"];
  if (node.matches("iframe,embed")) candidates.push("src", "data-src", "data-lazy-src");
  if (node.localName === "a") candidates.push("href");
  const links = candidates.map((attribute) => node.getAttribute(attribute)).filter((url): url is string => !!url);
  if (node.matches("amp-youtube,lite-youtube")) {
    const videoId = node.getAttribute("data-videoid") ?? node.getAttribute("videoid");
    if (videoId) links.push("https://www.youtube.com/watch?v=" + videoId);
  }
  if (node.matches('[itemprop="embedUrl"]')) {
    const embedUrl = node.getAttribute("content") ?? node.getAttribute("href");
    if (embedUrl) links.push(embedUrl);
  }
  // Multiplayer.it: <div class="_yt_embed" data-yt="VIDEO_ID">.
  const youtubeId = node.getAttribute("data-yt") ?? node.getAttribute("data-youtube-id");
  if (youtubeId && /^[\w-]{11}$/.test(youtubeId)) links.push("https://www.youtube.com/watch?v=" + youtubeId);
  if (node.matches("amp-twitter")) links.push("https://x.com/i/web/status/" + node.getAttribute("data-tweetid"));
  if (node.matches("amp-instagram")) {
    const id = node.getAttribute("data-shortcode");
    if (id && shortcode.test(id)) links.push("https://www.instagram.com/p/" + id + "/");
  }
  const bluesky = provider === "bluesky" && node.getAttribute("data-bluesky-uri")?.match(/^at:\/\/([^/]+)\/app\.bsky\.feed\.post\/([^/]+)$/);
  if (bluesky) {
    const frame = blueskyFrame(bluesky[1], bluesky[2]);
    if (frame) links.push(frame);
  }
  if (node.matches("p,.wp-block-embed__wrapper")) {
    const target = (node.textContent ?? "").trim();
    if (/^https?:\/\/\S+$/.test(target)) links.push(target);
  }
  if (node.matches("amp-tiktok,.tiktok-embed") && postId.test(node.getAttribute("data-video-id") ?? "")) {
    links.push("https://www.tiktok.com/player/v1/" + node.getAttribute("data-video-id"));
  }
  if (provider) {
    // The official fallback blockquotes put the original post link after the quoted text.
    links.push(...Array.from(node.querySelectorAll("a[href]")).slice(-12).reverse().map((link) => link.getAttribute("href")!));
  }
  const found = links.map((raw) => newsEmbed(raw, base)).find((entry) => entry && (!provider || entry.provider === provider));
  if (!found) return null;
  const quote = node.matches("blockquote") ? node.querySelector("p") : undefined;
  return { ...found, excerpt: compact(quote?.textContent, maxExcerpt) || undefined };
}

function removeArticleKeywords(root: ParentNode, articleUrl: string) {
  const source = sourceUrl(articleUrl);
  const removeGroup = (group: Element) => {
    const label = group.previousElementSibling;
    if (label?.matches("h2,h3,h4,h5,p,strong") && keywordHeading.test(compact(label.textContent, 80))) label.remove();
    group.remove();
  };

  root.querySelectorAll(keywordContainers).forEach(removeGroup);
  if (!source) return;
  for (const list of root.querySelectorAll("ul,ol")) {
    const items = Array.from(list.children);
    if (items.length < 2 || !items.every((item) => {
      if (!item.matches("li") || item.querySelectorAll("a[href]").length !== 1) return false;
      const link = item.querySelector("a[href]")!;
      const text = compact(item.textContent, 121);
      if (!text || text.length > 120 || text !== compact(link.textContent, 121)) return false;
      if (link.matches('[rel~="tag"]')) return true;
      const target = sourceUrl(link.getAttribute("href") ?? "", articleUrl);
      return target?.origin === source.origin && /^\/(?:tags?|topics?)\/[^/]+\/?$/i.test(target.pathname);
    })) continue;
    removeGroup(list);
  }
}

// ——— Video players ————————————————————————————————————————————————————————————————————————————————

/** Ad and recommendation video networks: never the article's own video. */
const adVideoHosts = /(?:^|\.)(?:vlyby\.com|qadima\.com|connatix\.com|primis\.tech|primis-amp\.tech|teads\.tv|aniview\.com|vidazoo\.com|ex\.co|exmarketplace\.com|glomex\.com|springserve\.com|outbrain\.com|taboola\.com|doubleclick\.net|googlesyndication\.com|googletagmanager\.com|seedtag\.com|showheroes\.com|viralize\.tv|vidoomy\.com|minute\.ly|dailymotion\.com\/player\/x[0-9a-z]+\.js)$/i;

/** A publisher's own player page that can sit in the embed box: the reader starts it with a click at its centre. */
export function videoPlayerEmbed(raw: string, base?: string): NewsEmbed | null {
  const url = sourceUrl(raw, base);
  if (!url || adVideoHosts.test(url.hostname)) return null;
  const host = url.hostname.replace(/^www\./, "");
  const path = url.pathname;
  const page = (embedUrl: string) => ({ provider: "video" as const, url: embedUrl, embedUrl });
  // IGN (it.ign.com/<slug>/<id>/embed, www.ign.com/videos/…/embed).
  if (/(?:^|\.)ign\.com$/.test(host) && /\/embed\/?$/.test(path)) return page(url.href);
  if ((host === "cdn.jwplayer.com" || host === "content.jwplatform.com") && /^\/players\/[\w-]+\.html$/.test(path)) return page(url.href);
  if (host === "players.brightcove.net" && /\/index\.html$/.test(path) && url.searchParams.get("videoId")) return page(url.href);
  if (host === "dailymotion.com" && /^\/embed\/video\/[\w]+$/.test(path)) return page(url.href);
  if (host === "geo.dailymotion.com" && /^\/player(?:\/[\w]+)?\.html$/.test(path) && url.searchParams.get("video")) return page(url.href);
  if (host === "player.sky.it" && path === "/player/external.html" && /^\d{1,12}$/.test(url.searchParams.get("id") ?? "")) return page(url.href);
  if (host === "rainews.it" && path.startsWith("/iframe/video/")) return page(url.href);
  if (host === "raiplay.it" && path.startsWith("/video/") && path.endsWith(".html") && url.searchParams.has("iframe")) return page(url.href);
  if (/^video\.(?:corriere|gazzetta|repubblica|lastampa|ilsole24ore)\.(?:it|com)$/.test(host) && /\/(?:video-)?embed\//.test(path)) return page(url.href);
  if (host === "mediasetinfinity.mediaset.it" && path.includes("/embed")) return page(url.href);
  // Any other same-site «…/embed» page under a video path (Everyeye, Eurosport and similar in-house players).
  const site = (name?: string) => name?.split(".").slice(-2).join(".");
  if (base && site(url.hostname) === site(sourceUrl(base)?.hostname) && /video|player/i.test(host + path) && /\/embed(?:[/.?]|$)/.test(path + url.search)) return page(url.href);
  return null;
}

function videoFile(node: Element, base: string): NewsEmbed | null {
  if (node.closest("[data_source_url], [data-source-url*='exmarketplace']")) return null;
  const sources = [node.getAttribute("src"), ...Array.from(node.querySelectorAll("source[src]")).map((source) => source.getAttribute("src"))];
  const file = sources.map((raw) => sourceUrl(raw ?? "", base)).find((url) => url && /\.(?:mp4|m4v|webm)$/i.test(url.pathname) && !adVideoHosts.test(url.hostname));
  if (!file) return null;
  const poster = sourceUrl(node.getAttribute("poster") ?? "", base);
  // Looping muted clips (autoplay GIF replacements) are pictures, not videos.
  if (node.hasAttribute("loop") && node.hasAttribute("muted")) return null;
  return { provider: "video", url: file.href, videoUrl: file.href, poster: poster?.href };
}

function playerEmbed(node: Element, base: string): NewsEmbed | null {
  if (node.matches("video")) return videoFile(node, base);
  if (node.matches("iframe, embed")) {
    for (const name of ["src", "data-src", "data-lazy-src", "data-litespeed-src"]) {
      const player = videoPlayerEmbed(node.getAttribute(name) ?? "", base);
      if (player) return { ...player, title: compact(node.getAttribute("title"), 160) || undefined };
    }
    return null;
  }
  // Sky TG24: <div class="j-player" data-videoid="1144355">.
  const sky = node.matches(".j-player[data-videoid]") ? node.getAttribute("data-videoid") : null;
  if (sky && /^\d{1,12}$/.test(sky)) return videoPlayerEmbed("https://player.sky.it/player/external.html?id=" + sky);
  // Brightcove in-page player: <video-js data-account data-player data-video-id>.
  if (node.matches("video-js[data-account][data-video-id], [data-account][data-player][data-video-id]")) {
    const [account, player, video] = ["data-account", "data-player", "data-video-id"].map((name) => node.getAttribute(name) ?? "");
    if (/^\d{1,20}$/.test(account) && /^[\w-]{1,40}$/.test(player) && /^\d{1,20}$/.test(video)) {
      return videoPlayerEmbed("https://players.brightcove.net/" + account + "/" + player + "_default/index.html?videoId=" + video);
    }
  }
  return null;
}

/** The page's own video from JSON-LD (video pages of Sky TG24, RaiNews, Corriere…), used when the HTML only has a script placeholder. */
function structuredVideos(root: DocumentFragment, base: string) {
  const found: NewsEmbed[] = [];
  const visit = (node: unknown, depth: number) => {
    if (!node || typeof node !== "object" || depth > 6 || found.length >= 4) return;
    if (Array.isArray(node)) { node.forEach((entry) => visit(entry, depth + 1)); return; }
    const entry = node as Record<string, unknown>;
    if ([entry["@type"]].flat().includes("VideoObject") && typeof entry.embedUrl === "string") {
      const player = videoPlayerEmbed(entry.embedUrl, base) ?? (typeof entry.embedUrl === "string" ? newsEmbed(entry.embedUrl, base) : null);
      const thumbnail = [entry.thumbnailUrl].flat().find((value): value is string => typeof value === "string");
      if (player) found.push({ ...player, poster: sourceUrl(thumbnail ?? "", base)?.href,
        title: typeof entry.name === "string" ? compact(entry.name, 160) : undefined });
    }
    for (const key of ["@graph", "video", "mainEntity", "associatedMedia"]) visit(entry[key], depth + 1);
  };
  for (const script of [...root.querySelectorAll('script[type="application/ld+json"]')].slice(0, 30)) {
    try { visit(JSON.parse(script.textContent ?? ""), 0); } catch { /* Invalid publisher metadata. */ }
  }
  return found;
}

// ——— Pages that are not the article ———————————————————————————————————————————————————————————————————

/** Geo-blocked publishers (Eurosport outside its markets: «Eurosport is not available in your region»). */
const regionBlocked = /\b(?:(?:not|isn['’]t) available in your (?:region|country|territory)|unavailable in your (?:region|country)|non (?:è )?disponibile nel(?:la)? tu[ao] (?:paese|regione|area))\b/i;
const blockedTitle = /^(?:just a moment|attention required|client challenge|access denied|error|errore|forbidden|403|404|sorry|please (?:wait|enable)|are you a robot|robot check|pardon our interruption|request blocked|captcha|verifying|security check|one more step|ddos-guard|un instant|bitte warten)\b/i;
const blockedMarkers = /cf-browser-verification|cf_chl_|challenge-platform|captcha-delivery\.com|_fs-ch-|errors\.edgesuite\.net|perimeterx|px-captcha|Please enable JS and disable any ad blocker|enable JavaScript and cookies to continue/i;

/** Bot checks (Cloudflare, Akamai, DataDome, PerimeterX), error and consent pages answered with HTTP 200. */
export function isBlockedPage(html: string, doc: ParentNode = templateFor(html.slice(0, 200_000))) {
  const title = compact(doc.querySelector("title")?.textContent, 200);
  const body = compact(doc.querySelector("body")?.textContent ?? (doc as DocumentFragment).textContent, 6000);
  if ((blockedTitle.test(title) || regionBlocked.test(title)) && body.length < 5000) return true;
  return html.length < 60_000 && blockedMarkers.test(html.slice(0, 60_000)) && !doc.querySelector("article p, [itemprop='articleBody'] p");
}

// ——— Junk inside the page ——————————————————————————————————————————————————————————————————————————————

const junkWords = new Set([
  "share", "sharing", "sharebar", "shares", "social", "socials", "socialbar", "condividi", "condivisione", "partage", "teilen", "compartir",
  "related", "correlati", "correlate", "correlato", "recirc", "recirculation", "recommended", "recommendations", "trending", "popular", "mostread",
  "newsletter", "newsletters", "subscribe", "subscription", "iscriviti", "abbonati", "abbonamento", "paywall", "donation", "donazione", "donazioni",
  "ad", "ads", "adv", "advert", "adverts", "advertisement", "advertising", "adunit", "adslot", "adsense", "dfp", "gpt", "banner", "banners",
  "sponsor", "sponsored", "promo", "promoted", "outbrain", "taboola", "comments", "comment", "commenti", "disqus", "breadcrumb", "breadcrumbs",
  "sidebar", "toolbar", "author", "authors", "autore", "avatar", "byline", "bio", "rating", "pagination", "pager", "skin", "sticky",
  // Ad and video-ad networks that scripts inject into the body once the page runs (seen in the WebView path).
  "vlyby", "qadima", "teads", "seedtag", "primis", "connatix", "aniview", "vidazoo", "showheroes", "prebid", "criteo", "googletag",
  "adngin", "outstream", "inread", "intext", "nativery", "mgid", "zergnet", "adsbygoogle",
  // Cookie and consent banners (CMPs) that a running page adds: iubenda, Didomi, OneTrust, Quantcast, Sourcepoint…
  "consent", "cookie", "cookies", "cookiebar", "cookiebanner", "gdpr", "cmp", "cmpbox", "iubenda", "didomi", "onetrust",
  "usercentrics", "cookiebot", "cybotcookiebot", "qc", "quantcast", "sourcepoint", "truste", "trustarc", "privacymanager",
  // Comment voting and text-to-speech players (Corriere).
  "tts", "speechify", "readspeaker", "voting",
]);
const junkPairs = [["leggi", "anche"], ["read", "more"], ["read", "also"], ["also", "read"], ["see", "also"], ["more", "from"],
  ["most", "read"], ["most", "popular"], ["you", "might"], ["you", "may"], ["potrebbe", "interessarti"], ["lire", "aussi"], ["mehr", "zum"]];
const junkSelector = [
  "ins.adsbygoogle", "[id^='google_ads']", "[id^='div-gpt']", "[data-ad]", "[data-ads]", "[data-ad-slot]", "[data-adunit]",
  "[aria-label*='share' i]", "[aria-label*='condividi' i]", "[data-component*='related' i]", "[data-module*='related' i]",
  ".sharedaddy", ".addtoany_share_save_container", ".a2a_kit", ".jp-relatedposts", ".yarpp-related", ".wp-block-buttons",
  "[class*='leggi-anche' i]", "[class*='leggianche' i]", "[class*='read-more' i]",
].join(",");

function words(value: string) {
  return value.replace(/([a-z])([A-Z])/g, "$1 $2").toLowerCase().split(/[^a-z0-9à-ÿ]+/).filter(Boolean);
}

/** Consent banners and injected ad units go whatever their size: their legal text can outweigh a short article. */
const hardJunk = new Set(["consent", "cookie", "cookies", "cookiebar", "cookiebanner", "gdpr", "cmp", "cmpbox", "iubenda", "didomi",
  "onetrust", "usercentrics", "cookiebot", "cybotcookiebot", "quantcast", "sourcepoint", "truste", "trustarc", "privacymanager",
  "vlyby", "qadima", "teads", "seedtag", "primis", "connatix", "aniview", "vidazoo", "showheroes", "outbrain", "taboola", "mgid", "zergnet",
  "comments", "comment", "commenti", "disqus"]);
function isHardJunk(element: Element) {
  return words((element.getAttribute("class") ?? "") + " " + element.id).some((token) => hardJunk.has(token));
}

function isJunk(element: Element) {
  const tokens = words((element.getAttribute("class") ?? "") + " " + element.id);
  if (tokens.some((token) => junkWords.has(token))) return true;
  return junkPairs.some(([first, second]) => tokens.some((token, index) => token === first && tokens[index + 1] === second));
}

const textBlocks = "p, h2, h3, h4, li, blockquote, pre";
const paragraphText = (element: Element) => Array.from(element.querySelectorAll("p")).reduce((sum, p) => {
  const length = compact(p.textContent, 4000).length;
  return length >= 40 ? sum + length : sum;
}, 0);

/** Link boxes (inline «read also» teasers, related lists): almost all of their text is in links to the same site.
 *  Links to shops or other sites (a deals list, sources) are part of the article. */
function isLinkBox(element: Element, base: string) {
  if (!element.matches("div, section, ul, ol, table, aside, p")) return false;
  const list = element.matches("ul, ol");
  const text = compact(element.textContent, 5000);
  if (!text || text.length > (list ? 4000 : 900)) return false;
  const site = sourceUrl(base)?.hostname.split(".").slice(-2).join(".");
  const internal = Array.from(element.querySelectorAll("a[href]")).filter((link) =>
    sourceUrl(link.getAttribute("href") ?? "", base)?.hostname.split(".").slice(-2).join(".") === site);
  const linked = internal.reduce((sum, link) => sum + compact(link.textContent, 5000).length, 0);
  if (element.matches("p")) return linked / text.length > .9 && /^\W*(?:leggi anche|leggi pure|approfondisci|read more|read also|see also|lire aussi|à lire aussi|lee también|mehr zum thema|lies auch)\b/i.test(text);
  return linked / text.length > .8 && (internal.length >= (list ? 3 : 2) || !list && !!element.querySelector("img, picture"));
}

/** A box that carries a recognised embed (Il Post «ilPostSocial» wraps YouTube) is content, whatever its class says. */
function holdsEmbed(element: Element, base: string) {
  const candidates = [element, ...Array.from(element.querySelectorAll("iframe, video, video-js, blockquote, [data-yt], [data-url], [data-videoid], .j-player"))].slice(0, 8);
  return candidates.some((candidate) => !!(findEmbed(candidate, base) ?? playerEmbed(candidate, base)));
}

function removeJunk(root: ParentNode, protectedText: number, base: string, rule?: { remove?: string }) {
  if (rule?.remove) root.querySelectorAll(rule.remove).forEach((node) => node.remove());
  for (const element of Array.from(root.querySelectorAll("div, section, aside, ul, ol, span, p, figure, a, table, article, ins, [data-ad], [data-ads]"))) {
    // Template content is never «connected»: an element removed with an ancestor is no longer inside the root.
    if (!root.contains(element) || element.matches("[itemprop='articleBody'], [data-testid='article-body']")) continue;
    if (!element.matches(junkSelector) && !isJunk(element)) continue;
    // A class like «article social-enabled» must not take the article with it.
    if (isHardJunk(element) && !holdsEmbed(element, base)) { element.remove(); continue; }
    if (paragraphText(element) > Math.max(600, protectedText * .3) || holdsEmbed(element, base)) continue;
    // Broken markup can leave article paragraphs inside a «recirc» or «related» wrapper (IGN): keep those, drop the rest.
    const kept = Array.from(element.children).filter((child) => child.matches("p") && compact(child.textContent, 400).length >= 150);
    if (kept.length) {
      Array.from(element.children).forEach((child) => { if (!kept.includes(child)) child.remove(); });
      continue;
    }
    element.remove();
  }
}

// ——— Choosing the article container ——————————————————————————————————————————————————————————————————————

const bodySelectors = [
  '[itemprop="articleBody"]', '[data-testid="article-body"]', '[data-component="article-body"]', ".article-body", ".article__body",
  ".article-content", ".article__content", ".article-text", ".article__text", ".entry-content", ".post-content", ".post-body",
  ".story-body", ".story__content", ".content-body", ".news-txt", ".c-content", "#article-body", ".articleBody", ".body-text",
].join(",");

function pickRoot(document: DocumentFragment, rule?: { body?: string }) {
  if (rule?.body) {
    // The first selector of the rule that matches text wins; several sections of it are read together.
    for (const selector of rule.body.split(/,(?![^(]*\))/)) {
      const matches = Array.from(document.querySelectorAll(selector)).filter((element) => paragraphText(element) + directText(element).length >= 80);
      if (!matches.length) continue;
      let common: Element | null = matches[0];
      while (common && !matches.every((match) => common!.contains(match))) common = common.parentElement;
      const total = matches.reduce((sum, match) => sum + paragraphText(match) + directText(match).length, 0);
      if (total >= 150) return common && common !== matches[0] && !common.matches("body, html") ? common : matches[0];
    }
  }
  // Readability-style score: a paragraph counts for its parent and half for the grandparent.
  const scores = new Map<Element, number>();
  for (const block of Array.from(document.querySelectorAll("p, pre, div, span"))) {
    const own = block.matches("p, pre") ? compact(block.textContent, 4000).length : directText(block).length;
    if (own < 40 || block.closest("a")) continue;
    const parent = block.parentElement;
    if (!parent) continue;
    scores.set(parent, (scores.get(parent) ?? 0) + own);
    const grand = parent.parentElement;
    if (grand) scores.set(grand, (scores.get(grand) ?? 0) + own / 2);
  }
  let best: Element | undefined;
  let bestScore = 0;
  for (const [element, score] of scores) if (score > bestScore) { best = element; bestScore = score; }
  const known = Array.from(document.querySelectorAll(bodySelectors))
    .map((element) => ({ element, text: paragraphText(element) + directText(element).length }))
    .sort((a, b) => b.text - a.text)[0];
  if (known && known.text >= 150 && (!best || known.element.contains(best) || best.contains(known.element) && paragraphText(best) < known.text * 1.4 || known.text >= bestScore * .6)) {
    best = known.element;
  }
  if (!best) return null;
  // Bodies split in sections (Multiplayer.it «article__body», Ars Technica «post-content», BBC «RichTextContainer»,
  // Corriere «chapter»): every section with the same tag and class belongs to the article.
  const signature = (element: Element) => element.localName + "." + (element.getAttribute("class") ?? "").trim();
  const name = signature(best);
  if (best.getAttribute("class")?.trim()) {
    const twins = Array.from(document.querySelectorAll(best.localName)).filter((element) =>
      signature(element) === name && paragraphText(element) + directText(element).length >= 80);
    if (twins.length >= 2) {
      let common: Element | null = best;
      while (common && !twins.every((twin) => common!.contains(twin))) common = common.parentElement;
      const sum = twins.reduce((total, twin) => total + paragraphText(twin) + directText(twin).length, 0);
      if (common && !common.matches("body, html") && paragraphText(common) <= sum * 1.5 + 600) best = common;
    }
  }
  return best;
}

/** Text written straight into a container (<div>text<br><br>text</div>), outside child blocks. */
function directText(element: Element) {
  let text = "";
  for (const node of Array.from(element.childNodes)) {
    if (node.nodeType === Node.TEXT_NODE) text += node.textContent;
    else if (node instanceof Element && inlineTags.has(node.localName)) text += node.textContent;
  }
  return compact(text, 20_000);
}
const inlineTags = new Set(["a", "b", "strong", "i", "em", "u", "span", "small", "sup", "sub", "mark", "abbr", "cite", "q", "time", "code", "font", "br", "s", "del", "ins", "bdi"]);

// ——— Images ———————————————————————————————————————————————————————————————————————————————————————————————

const decorativeFolder = /^(?:themes|logos?|avatars?|icons?|emoji|emojis|smilies|badges?|sprites?|social|share|sharing|ads?|adv|advert|banners?|newsletter|gravatar|authors?|autori|headshots?|placeholders?|tracking|pixel)$/i;
const decorativeFile = /^(?:logo|icon|avatar|badge|sprite|emoji|smiley|pixel|spacer|blank|placeholder|loader|loading|share|social|banner|newsletter|donazione|donation|ads?|adv|tracking|feedflare|headshot|favicon|default-image|no-image)(?:[\W_]|$)|[\W_](?:pixel|spacer|1x1|blank|placeholder|headshot|favicon|avatar|logo|partner|partenaire|sponsor)(?:[\W_]|$)|^qr[-_]?code/i;

/** Site furniture by address: logo and icon folders, avatars, tracking pixels, share and ad artwork. */
function decorativeImage(url: URL) {
  const segments = decodeURIComponent(url.pathname).split("/").filter(Boolean);
  const file = segments.pop() ?? "";
  return !file || segments.some((segment) => decorativeFolder.test(segment)) || decorativeFile.test(file);
}
const decorativeHost = /(?:^|\.)(?:gravatar\.com|feedburner\.com|doubleclick\.net|googlesyndication\.com|imrworldwide\.com|scorecardresearch\.com|facebook\.com|twitter\.com|pinterest\.com|linkedin\.com|whatsapp\.com|addtoany\.com|wp\.com\/latex)$/i;

/** Rendered width (and height) from attributes or from the resize parameters in the address. */
function imageSize(image: Element, url: URL) {
  const attribute = (name: string) => {
    const value = image.getAttribute(name) ?? "";
    return /^\d{1,5}(?:px)?$/.test(value.trim()) ? parseInt(value, 10) : 0;
  };
  let width = attribute("width") || attribute("data-width");
  let height = attribute("height") || attribute("data-height");
  const query = (names: string[]) => names.map((name) => parseInt(url.searchParams.get(name) ?? "", 10)).find((value) => value > 0) ?? 0;
  width ||= query(["w", "width", "imwidth", "resize-width"]);
  height ||= query(["h", "height"]);
  const path = decodeURIComponent(url.pathname);
  const box = path.match(/[_/-](\d{2,4})x(\d{2,4})(?:_crop|_q\d+|[_.-]|\/|$)(?!.*[_/-]\d{2,4}x\d{2,4}(?:_crop|_q\d+|[_.-]|\/|$))/);
  if (!width && box) { width = parseInt(box[1], 10); height ||= parseInt(box[2], 10); }
  const imgproxy = path.match(/\/w:(\d{2,4})\//);
  if (!width && imgproxy) width = parseInt(imgproxy[1], 10);
  return { width, height };
}

const imageKey = (url: URL) => url.hostname.replace(/^www\./, "") + decodeURIComponent(url.pathname)
  .replace(/\/\d{2,5}x\d{2,5}(?=\/)/g, "").replace(/[-_]\d{2,5}x\d{2,5}(?:_crop[\w]*)?(?=\.\w{2,5}$)/, "").replace(/-scaled(?=\.\w{2,5}$)/, "");

// ——— Text ——————————————————————————————————————————————————————————————————————————————————————————————————

/** Publisher boilerplate that sits among the paragraphs: credits, share prompts, «read also» labels. */
const readingTime = /^(?:\d{1,3}\s*(?:['’′]|min\.?|minut[io]s?|minutes?|minuten)\s*(?:di lettura|de lecture|de lectura|read|reading|lesezeit|leer)?|(?:tempo di )?lettura:?\s*\d{1,3}\s*min\w*|.{0,60}\b\d{1,3}\s*(?:minuti di lettura|min read|minutes? read|minutos de lectura|min\. lesezeit))\.?$/i;
const boilerplate = /^(?:riproduzione riservata|©\s|\(c\)\s|copyright\b|all rights reserved|tutti i diritti riservati|leggi anche|leggi pure|potrebbe interessarti|ti potrebbe interessare|hai notato errori|segnala(?:ci)? un errore|condividi|condividere|share(?: this)?(?: article| story)?\b|iscriviti|sign up\b|subscribe\b|follow us|seguici|read more\b|continua a leggere|pubblicità|advertisement|annuncio|lies auch|mehr zum thema|lire aussi|à lire aussi|lee también|también te puede interesar|related:|see also|aggiungici|i? ?questo audio è generato|puoi votare|sei già abbonat|follow topics|segui (?:i temi|gli autori)|scopri di più$|tag$|tags$)/i;
const excerptEnd = /(?:\.\.\.|…|\[…\]|\[\.\.\.\]|\[&hellip;\]|(?:continua a leggere|leggi tutto|read more|continue reading|lire la suite|weiterlesen|seguir leyendo)\W*)$/i;

function isBoilerplate(text: string) {
  const plain = text.replace(/^[\s–—\-•·|:]+/, "");
  return text.length <= 160 && (boilerplate.test(plain) || readingTime.test(plain));
}

/** Below this many characters of text, a page that declares itself for subscribers is only its teaser. */
const subscriberTeaserLength = 1200;

/** Only text, media from the article, and validated embeds leave the inert document. */
export function readNewsArticle(html: string, articleUrl: string, responseUrl?: string): NewsArticle {
  const template = templateFor(html.slice(0, articleLimit));
  if (isBlockedPage(html, template)) return { blocks: [], blocked: true };
  const articleHost = sourceUrl(articleUrl)?.hostname;
  const rule = newsSiteRule(articleHost);
  const gazzetta = isGazzettaArticle(articleUrl);
  let gazzettaBody: Element | null = null;
  if (gazzetta) {
    const address = sourceUrl(responseUrl ?? articleUrl);
    // Both open stories and subscription previews can say isAccessibleForFree=false.
    // A redirect to the preview or an access wall is authoritative. Take only the visible article markup.
    if (/_preview\.shtml$/i.test(address?.pathname ?? "") || template.querySelector(".bck-freemium__wall")) {
      return { blocks: [], publisherOnly: true };
    }
    if (responseUrl && isGazzettaArticle(responseUrl)) {
      gazzettaBody = template.querySelector("main#l-main section.body-article .gz-content-center-col:has(.content p.paragraph)");
    }
    if (!gazzettaBody && structuredArticle(template, true)) return { blocks: [], publisherOnly: true };
  }
  const structured = structuredArticle(template);
  // Read before the walk below strips the page's scripts.
  const subscriberStory = !gazzetta && !!structuredArticle(template, true);
  const videos = structuredVideos(template, articleUrl);
  const structuredName = [structured?.author].flat().map((entry) =>
    typeof entry === "string" ? entry : entry && typeof entry === "object" && "name" in entry && typeof entry.name === "string" ? entry.name : "")
    .filter(Boolean).join(", ");
  const authorNode = template.querySelector('[rel="author"], [itemprop="author"] [itemprop="name"]');
  const authorText = compact(template.querySelector('meta[name="author"], meta[property="og:article:author"], meta[property="article:author"]')?.getAttribute("content")
    ?? authorNode?.textContent ?? structuredName, 120);
  const author = authorText && !/https?:\/\/|@/.test(authorText) ? authorText : undefined;
  const googleRelay = articleHost === "news.google.com"
    && template.querySelector('meta[property="og:type"]')?.getAttribute("content") !== "article";
  // A site-wide fallback (og:image pointing at the home page or the logo) is not the article's picture.
  const hero = googleRelay ? undefined : [...template.querySelectorAll('meta[property="og:image"], meta[property="og:image:secure_url"], meta[name="twitter:image"], meta[name="twitter:image:src"], meta[itemprop="image"]')]
    .map((node) => pictureUrl(node.getAttribute("content") ?? "", articleUrl))
    .find((url) => !!url && url.pathname.length > 1 && !/(?:^|\/)(?:(?:logo|favicon|default|placeholder)[\w-]*\.\w{2,4}|null|undefined)$/i.test(url.pathname))?.href;

  // Lazy loaders keep the real <img> in <noscript>: put it back before scripts and noscript go.
  for (const fallback of Array.from(template.querySelectorAll("noscript")).slice(0, 200)) {
    const markup = fallback.textContent ?? "";
    if (!/<img\b/i.test(markup) || markup.length > 4000) continue;
    const restored = templateFor(markup).querySelector("img");
    const placeholder = fallback.previousElementSibling?.matches("img") ? fallback.previousElementSibling : null;
    if (restored) { placeholder?.remove(); fallback.replaceWith(restored); }
  }
  template.querySelectorAll("script, style, link, template, svg, iframe[src^='about:'], [hidden], [aria-hidden='true']").forEach((node) => node.remove());
  template.querySelectorAll("[role='alertdialog'], [aria-modal='true'], [id^='sp_message_container'], #onetrust-consent-sdk, #didomi-host, #qc-cmp2-container, #usercentrics-root, #CybotCookiebotDialog").forEach((node) => node.remove());
  template.querySelectorAll("header, footer, nav, aside, form, dialog, [role='navigation'], [role='complementary'], [role='dialog']").forEach((node) => {
    // Some publishers wrap the whole article in <header> or <aside>: keep a container that holds the text, and the
    // header of a list entry (Rolling Stone puts each film's trailer and title in <li><header>).
    if (node.matches("header, footer") && (node.closest("li") || node.querySelector("iframe, video, video-js, .j-player"))) return;
    if (paragraphText(node) < 600) node.remove();
  });
  const pageText = paragraphText(template as unknown as Element);
  removeJunk(template, pageText, articleUrl, rule);
  const candidate = googleRelay ? null : pickRoot(template, rule);
  const articleRoot = candidate?.closest("article") ?? template.querySelector("article");
  const gazzettaSection = gazzetta && candidate && candidate !== articleRoot
    ? candidate.closest("section") : null;
  const splitGazzetta = gazzettaSection?.parentElement === articleRoot && articleRoot
    && Array.from(articleRoot.children).some((section) => section !== gazzettaSection
      && section.matches("section") && paragraphText(section) >= 80);
  const publicBody = gazzettaBody && template.contains(gazzettaBody) ? gazzettaBody : null;
  const root = publicBody ?? (splitGazzetta ? articleRoot : candidate) ?? articleRoot ?? template.querySelector("main") ?? template;
  root.querySelectorAll(omitted).forEach((node) => {
    if (node.matches("header, footer") && (node.closest("li") || node.querySelector("iframe, video, video-js, .j-player"))) return;
    node.remove();
  });
  root.querySelectorAll("*").forEach((element) => { if (root.contains(element) && isLinkBox(element, articleUrl) && !findEmbed(element, articleUrl)) element.remove(); });
  removeArticleKeywords(root, articleUrl);

  type Item = Element | { run: string };
  // The Gazzetta column also holds banners and recommendations. Its editorial blocks are marked separately.
  const editorial = publicBody?.querySelectorAll(".content p.paragraph, .content h2, .content h3, .content h4");
  const stack: Item[] = Array.from(editorial ?? root.children).reverse();
  if (!editorial && root instanceof Element && directText(root).length >= 30) stack.splice(0, stack.length, ...splitInline(root).reverse());
  const blocks: NewsArticleBlock[] = [];
  const seen = new Set<string>();
  const visitedText = new Set<string>();
  const visitedImages = new Set<string>();
  const addEmbed = (embed: NewsEmbed) => {
    const key = embed.embedUrl ?? embed.url;
    if (blocks.length >= maxBlocks || seen.size >= maxEmbeds || seen.has(key)) return;
    seen.add(key);
    blocks.push({ kind: "embed", ...embed, poster: embed.poster ?? (embed.provider === "video" ? hero : undefined) });
  };
  const addImage = (image: Element, caption?: Element | null) => {
    if (blocks.length >= maxBlocks || visitedImages.size >= maxImages) return;
    if (image.closest("a[href]") && isLinkBox(image.closest("a[href]")!.parentElement ?? image, articleUrl)) return;
    const marks = words([image, image.parentElement, image.parentElement?.parentElement]
      .map((node) => node ? (node.getAttribute("class") ?? "") + " " + node.id : "").join(" "));
    if (marks.some((token) => ["avatar", "logo", "icon", "author", "headshot", "badge", "emoji", "share", "social", "sponsor", "ad", "adv"].includes(token))) return;
    const url = imageCandidates(image)
      .map((candidate) => pictureUrl(candidate, articleUrl))
      .find((candidate): candidate is URL => !!candidate);
    if (!url || /\.svg$/i.test(url.pathname) || decorativeImage(url) || decorativeHost.test(url.hostname)) return;
    const { width, height } = imageSize(image, url);
    if ((width > 0 && width < 200) || (height > 0 && height < 100)) return;
    url.hash = "";
    const key = imageKey(url);
    if (visitedImages.has(key)) return;
    visitedImages.add(key);
    const alt = compact(image.getAttribute("alt"), 300);
    blocks.push({ kind: "image", url: url.href, alt: alt || undefined,
      caption: compact(caption?.textContent, 400) || undefined });
  };
  const addText = (kind: "paragraph" | "heading" | "quote", normalized: string) => {
    if (normalized.length > maxParagraph) clippedText = true;
    const text = normalized.slice(0, maxParagraph);
    if (!text || visitedText.has(text) || (kind !== "quote" && isBoilerplate(text))) return;
    visitedText.add(text);
    blocks.push({ kind, text });
  };
  let clippedText = false;
  for (let i = 0; stack.length && blocks.length < maxBlocks && i < 24_000; i++) {
    const item = stack.pop()!;
    if (!(item instanceof Element)) { addText("paragraph", item.run); continue; }
    const node = item;
    const embed = findEmbed(node, articleUrl) ?? playerEmbed(node, articleUrl);
    if (embed) { addEmbed(embed); continue; }
    if (node.matches("figure, picture, img")) {
      const embedded = node.querySelector("iframe, embed, video, amp-youtube, lite-youtube, [data-yt], .ilPostSocial");
      if (embedded) {
        const nestedEmbed = findEmbed(embedded, articleUrl) ?? playerEmbed(embedded, articleUrl);
        if (nestedEmbed) { addEmbed(nestedEmbed); continue; }
      }
      const images = node.matches("img") ? [node] : Array.from(node.querySelectorAll("img")).slice(0, 8);
      if (images.length) {
        const caption = node.querySelector("figcaption");
        images.forEach((image, index) => addImage(image, index === images.length - 1 ? caption : null));
        continue;
      }
    }
    if (node.matches("ul, ol") && Array.from(node.children).every((child) => child.matches("li") && !child.querySelector("p, div, ul, ol, figure, img, iframe"))) {
      const items = Array.from(node.children).map((child) => compact(child.textContent, 2000)).filter((text) => text && !isBoilerplate(text));
      const key = items.join("\n");
      if (items.length && !visitedText.has(key)) {
        visitedText.add(key);
        blocks.push({ kind: "list", items: items.slice(0, 120), ordered: node.matches("ol") || undefined });
      }
      continue;
    }
    if (node.matches("p, h2, h3, h4, li, figcaption, blockquote, pre") &&
        !(node.matches("li") && node.querySelector("p, div, header, h2, h3, h4, figure, iframe, ul, ol, blockquote"))) {
      const normalized = compact(node.textContent, maxParagraph + 1);
      const media = Array.from(node.querySelectorAll(articleMedia + ", video, [data-yt], .j-player")).slice(0, 24);
      const links = media.filter((entry) => !entry.matches("img"));
      const embeds = links.map((link) => findEmbed(link, articleUrl)).filter((link): link is NonNullable<typeof link> => !!link);
      const onlyLink = embeds.length === 1 && links.length === 1 &&
        (normalized === compact(links[0].textContent, maxParagraph) || normalized === embeds[0].url);
      if (!onlyLink) addText(node.matches("h2,h3,h4") ? "heading" : node.matches("blockquote") ? "quote" : "paragraph", normalized);
      for (const entry of media) {
        if (entry.matches("img")) addImage(entry);
        else {
          const nested = findEmbed(entry, articleUrl) ?? playerEmbed(entry, articleUrl);
          if (nested) addEmbed(nested);
        }
      }
      continue;
    }
    if (node.matches("table")) continue;
    // A container: its own text (split on blank lines) and its child blocks, in document order.
    const parts = directText(node).length >= 30 ? splitInline(node) : Array.from(node.children);
    for (let index = parts.length - 1; index >= 0; index--) stack.push(parts[index]);
  }
  if (videos.length && !blocks.some((block) => block.kind === "embed" && block.provider === "video")) {
    // The page's own video goes first: on video pages it is the article.
    const video = videos[0];
    if (!seen.has(video.embedUrl ?? video.url)) blocks.unshift({ kind: "embed", ...video, poster: video.poster ?? hero });
  }
  const paragraphs = blocks.filter((block) => block.kind === "paragraph");
  if (!gazzetta && typeof structured?.articleBody === "string") {
    const textBlocks = structured.articleBody.split(/\r?\n+/).flatMap((part) => {
      const text = compact(part, maxParagraph + 1);
      return text ? [{ kind: "paragraph" as const, text }] : [];
    });
    const first = paragraphs[0]?.text;
    const structuredLead = textBlocks[0]?.text;
    const htmlLength = paragraphs.reduce((count, block) => count + block.text.length, 0);
    const structuredLength = textBlocks.reduce((count, block) => count + block.text.length, 0);
    const leadOnly = paragraphs.length === 1 && !!first && !!structuredLead &&
      structuredLead.startsWith(first.replace(/(?:…|\.\.\.)$/, "").trimEnd()) && structuredLength > first.length + 180;
    if (!paragraphs.length || leadOnly) {
      const start = leadOnly ? blocks.indexOf(paragraphs[0]) : blocks.findIndex((block) => block.kind !== "embed") < 0 ? blocks.length : 0;
      const replace = leadOnly ? 1 : 0;
      const count = maxBlocks - blocks.length + replace;
      clippedText ||= textBlocks.length > count || textBlocks.some(({ text }) => text.length > maxParagraph);
      blocks.splice(start, replace, ...textBlocks.slice(0, count).map((block) => ({ ...block, text: block.text.slice(0, maxParagraph) })));
    } else if (structuredLength > htmlLength * 1.6 + 400 && textBlocks.length >= 2) {
      // The HTML only rendered the top of the article (paywall teaser, lazy-loaded body): the metadata has it all.
      clippedText ||= textBlocks.some(({ text }) => text.length > maxParagraph);
      const kept = blocks.filter((block) => block.kind !== "paragraph" && block.kind !== "list");
      blocks.splice(0, blocks.length, ...kept.filter((block) => block.kind === "embed").slice(0, 1),
        ...textBlocks.slice(0, maxBlocks - 1).map((block) => ({ ...block, text: block.text.slice(0, maxParagraph) })));
    }
  }
  const partial = blocks.length > 0 && (!blocks.some((block) => block.kind === "paragraph") ||
    clippedText || stack.length > 0 || html.length > articleLimit);
  // A subscriber story (schema.org isAccessibleForFree=false, which most paywalled publishers declare) served to
  // a reader without a subscription: only its opening reaches us (la Repubblica: ~400 characters of 3–6,000).
  // Show that opening and say plainly that the rest is on the publisher's site, instead of an article that just stops.
  // Short open stories can carry the same flag, so only a short reading counts.
  const textLength = blocks.reduce((length, block) => length + (block.kind === "paragraph" || block.kind === "quote" ? block.text.length
    : block.kind === "list" ? block.items.join(" ").length : 0), 0);
  if (subscriberStory && textLength < subscriberTeaserLength) {
    return { blocks, author, hero, partial: true, publisherOnly: true };
  }
  return { blocks, author, hero, partial: partial || undefined };
}

/** Inline text of a container split into paragraphs at blank lines (two <br>), with its block children in between. */
function splitInline(element: Element): (Element | { run: string })[] {
  const parts: (Element | { run: string })[] = [];
  let run = "";
  let breaks = 0;
  const flush = () => {
    const text = compact(run, maxParagraph + 1);
    if (text.length >= 2) parts.push({ run: text });
    run = "";
  };
  for (const node of Array.from(element.childNodes)) {
    if (node instanceof Element && node.localName === "br") {
      if (++breaks >= 2) flush();
      else run += " ";
      continue;
    }
    if (node.nodeType === Node.TEXT_NODE) {
      if ((node.textContent ?? "").trim()) breaks = 0;
      run += node.textContent;
    } else if (node instanceof Element && inlineTags.has(node.localName) && !node.querySelector("img, iframe, video, " + textBlocks)) {
      breaks = 0;
      run += node.textContent;
    } else if (node instanceof Element) {
      flush();
      breaks = 0;
      parts.push(node);
    }
  }
  flush();
  return parts;
}

/** A feed «content» that is only the opening of the article: shorter than a page, or cut with «…» or «Read more». */
export function isNewsExcerpt(article: NewsArticle) {
  const texts = article.blocks.filter((block): block is Extract<NewsArticleBlock, { text: string }> => "text" in block);
  const length = texts.reduce((sum, block) => sum + block.text.length, 0);
  return length < 700 || excerptEnd.test(texts.at(-1)?.text ?? "");
}

/** What the reader shows: the page when it has the article, the feed's own copy only when it is complete or nothing else is. */
export function chooseNewsArticle(feedContent: string | undefined, articleUrl: string, page: NewsArticle | null): NewsArticle | null {
  if (page?.publisherOnly) return page;
  const fromFeed = feedContent ? readNewsArticle(feedContent, articleUrl) : null;
  const feed = fromFeed?.blocks.some((block) => block.kind === "paragraph") ? fromFeed : null;
  const textLength = (value: NewsArticle) => value.blocks.reduce((length, block) =>
    length + (block.kind === "paragraph" || block.kind === "quote" ? block.text.length : block.kind === "list" ? block.items.join(" ").length : 0), 0);
  const usable = page && !page.blocked && page.blocks.some((block) => block.kind === "paragraph" || block.kind === "list") ? page : null;
  if (usable) {
    if (!feed || isNewsExcerpt(feed) || !usable.partial || textLength(feed) <= textLength(usable)) return usable;
    return { ...feed, hero: usable.hero ?? feed.hero, author: usable.author ?? feed.author, partial: true };
  }
  if (feed) return { ...feed, partial: true };
  return page && !page.blocked && page.blocks.length ? page : null;
}

/** A summary the feed cut mid-word («… appena u…»): end it on the last whole word. */
export function tidyExcerpt(text: string) {
  const match = text.match(/^(.*?)(\s*(?:\.\.\.|…|\[…\]|\[\.\.\.\]))$/s);
  if (!match) return text;
  const body = match[1].trimEnd();
  if (/[.!?»”"')\]]$/.test(body)) return body + " […]".slice(body.endsWith(".") ? 1 : 0).trimStart();
  const words = body.split(/\s+/);
  if (words.length > 4 && words.at(-1)!.length <= 3) words.pop();
  return words.join(" ").replace(/[,;:–-]+$/, "") + "…";
}


/** IGN's embed page lists its MP4 renditions in data-json: Aster plays the file itself (its own volume, no click
 *  needed) and keeps the player page only as a fallback. Other players return undefined. */
export async function resolveNewsVideoFile(embed: NewsEmbed): Promise<string | undefined> {
  const page = embed.embedUrl ? sourceUrl(embed.embedUrl) : null;
  if (!page || !/(?:^|\.)ign\.com$/.test(page.hostname) || !/\/embed\/?$/.test(page.pathname)) return undefined;
  try {
    const markup = templateFor((await publicText(page.href)).slice(0, 400_000));
    const data: unknown = JSON.parse(markup.querySelector("[data-json]")?.getAttribute("data-json") ?? "null");
    const files = data && typeof data === "object" && "mediaFiles" in data && data.mediaFiles && typeof data.mediaFiles === "object"
      ? data.mediaFiles as Record<string, unknown> : {};
    const best = Object.entries(files).filter((entry): entry is [string, string] => typeof entry[1] === "string" && /^\d+$/.test(entry[0]))
      .sort((a, b) => Number(b[0]) - Number(a[0])).find(([height]) => Number(height) <= 1080);
    const file = best ? sourceUrl(best[1]) : null;
    return file && /\.(?:mp4|m4v|webm)$/i.test(file.pathname) ? file.href : undefined;
  } catch { return undefined; }
}

/** Opt-in text fallback for hosts that provide public oEmbed. Never put returned HTML into the reader. */
export async function enrichNewsEmbed(embed: NewsEmbed): Promise<NewsEmbed> {
  const origin = newsEmbed(embed.url);
  if (!origin?.oEmbedUrl || origin.provider !== embed.provider) return embed;
  try {
    const response = await publicText(origin.oEmbedUrl);
    if (response.length > 140_000) return embed;
    const value: unknown = JSON.parse(response);
    if (!value || typeof value !== "object" || !("html" in value) || typeof value.html !== "string") return embed;
    const markup = templateFor(value.html);
    markup.querySelectorAll(omitted).forEach((node) => node.remove());
    const quote = markup.querySelector("blockquote");
    const excerpt = embed.excerpt || compact(quote?.querySelector("p")?.textContent ?? quote?.textContent, maxExcerpt);
    let embedUrl = embed.embedUrl;
    if (!embedUrl && origin.provider === "bluesky") {
      const match = quote?.getAttribute("data-bluesky-uri")?.match(/^at:\/\/([^/]+)\/app\.bsky\.feed\.post\/([^/]+)$/);
      if (match && origin.url.endsWith("/post/" + match[2])) embedUrl = blueskyFrame(match[1], match[2]);
    }
    if (!embedUrl && origin.provider === "threads") {
      const link = Array.from(markup.querySelectorAll("a[href],[data-text-post-permalink]")).slice(0, 12)
        .map((node) => newsEmbed(node.getAttribute("data-text-post-permalink") ?? node.getAttribute("href") ?? ""))
        .find((candidate) => candidate?.provider === "threads" && candidate.embedUrl &&
          candidate.url.endsWith("/" + origin.url.split("/").filter(Boolean).at(-1) + "/"));
      embedUrl = link?.embedUrl;
    }
    return { ...embed, excerpt: excerpt || undefined, embedUrl };
  } catch { return embed; }
}
