/**
 * The name of a news source as people call it, not the title of the site's tab.
 *
 * Feed titles are written for browser tabs and search results: «Videogiochi per PC e console |
 * Multiplayer.it», «Tutti i contenuti - BadTaste», «Il Sole 24 ORE - Italia». The source is the
 * part that names the site: the segment whose letters match the site's host. When none does,
 * the segment that is not a generic description; otherwise the shortest meaningful one.
 * Pure (no DOM, no app imports): checked by scripts/check-news-source-names.ts.
 */

const SEPARATORS = /\s+[|\-–—·:»]\s+|\s*[|·»]\s*/;

/** Words that describe a section or the site's tagline, never its name. */
const GENERIC = new RegExp("^(?:" + [
  "home(?:\\s*page)?", "homepage", "news", "notizie", "ultime(?:\\s+notizie)?", "ultim[oa]ra", "ultim[ei]\\s+news",
  "tutt[ei](?:\\s+(?:i|le|gli))?(?:\\s+(?:contenuti|notizie|articoli|news))?", "tutti\\s+i\\s+contenuti", "all(?:\\s+(?:news|stories|posts|articles))?",
  "latest(?:\\s+(?:news|stories|headlines))?", "top\\s+stories", "headlines", "feed", "rss(?:\\s+feed)?", "atom", "blog", "magazine",
  "italia", "italy", "world", "mondo", "españa", "france", "deutschland", "us", "uk", "international", "edizione\\s+italiana",
  "front\\s*page", "prima\\s+pagina", "portada", "une", "à\\s+la\\s+une", "schlagzeilen", "startseite", "nachrichten", "actualités?",
  "noticias", "últimas\\s+noticias", "новости", "главное",
  "videogiochi(?:\\s+per\\s+pc\\s+e\\s+console)?", "video\\s*games?", "gaming", "games?", "tecnologia", "technology", "tech",
  "cinema", "cinema\\s+e\\s+serie\\s+tv", "movies?", "music[ao]?", "sport", "sports", "politica", "politics", "economia", "cronaca", "cultura",
].join("|") + ")$", "i");

const letters = (text: string) => text.normalize("NFKD").replace(/[̀-ͯ]/g, "").toLowerCase().replace(/[^a-z0-9а-яё]/g, "");

/** The site's own name in its host: multiplayer.it → multiplayer, www.ilsole24ore.com → ilsole24ore. */
function hostCore(address: string | undefined) {
  if (!address) return "";
  try {
    const host = new URL(address).hostname.toLowerCase().replace(/^(?:www|m|feeds?|rss|it|en|amp)\./, "");
    if (host === "news.google.com" || host.endsWith("feedburner.com")) return "";
    const parts = host.split(".");
    // Second-level country domains (co.uk, com.au…) keep one more label out.
    const tail = parts.length > 2 && /^(?:co|com|org|net|gov|ac)$/.test(parts[parts.length - 2]) ? 2 : 1;
    return letters(parts.slice(0, -tail).join(".")).replace(/^(?:www)/, "");
  } catch { return ""; }
}

function matchesHost(segment: string, core: string) {
  if (!core || core.length < 3) return false;
  const own = letters(segment);
  if (own.length < 3) return false;
  // «Multiplayer.it» → multiplayerit; «Il Sole 24 ORE» → ilsole24ore; «BadTaste» → badtaste.
  return own === core || own.startsWith(core) || core.startsWith(own) || own.includes(core);
}

/**
 * `raw` is the title a feed or an item gives; `site` an address on the source's own site (the feed or
 * an article) used to recognise its name.
 */
export function newsSourceName(raw: string, site?: string): string {
  const title = raw.replace(/\s+/g, " ").trim();
  if (!title) return "";
  const segments = title.split(SEPARATORS).map((part) => part.trim()).filter(Boolean);
  if (segments.length < 2) return title;
  const core = hostCore(site);
  const named = segments.find((segment) => matchesHost(segment, core));
  if (named) return named;
  const specific = segments.filter((segment) => !GENERIC.test(segment) && /\p{L}/u.test(segment));
  if (specific.length === 1) return specific[0];
  const pool = specific.length ? specific : segments;
  // A site's name is usually the short one; the long ones are taglines.
  return [...pool].sort((a, b) => a.length - b.length)[0];
}

/** Host selected by a single-source Google News RSS feed. URLSearchParams decodes the saved site%3A form. */
export function googleNewsFeedSite(feed: URL) {
  if (feed.hostname !== "news.google.com" || feed.pathname !== "/rss/search") return undefined;
  return /^site:([a-z0-9.-]+)(?:\s+when:7d)?$/i.exec(feed.searchParams.get("q")?.trim() ?? "")?.[1]?.toLowerCase();
}

// Andrea, 17 Dec: Reuters too, since its articles never load (saved profiles lose it as well).
const removedNewsHost = /(?:^|\.)(?:eurosport\.(?:[a-z]{2,3})(?:\.[a-z]{2})?|gazzetta\.it|reuters\.com|corriere\.it)\.?$/i;
const removedPublisher = /^(?:eurosport(?:\s+(?:italia|italy|uk|france|deutschland|españa))?|(?:la\s+)?gazzetta(?:\s+dello\s+sport|\.it)?)$/i;

export function removedNewsSource(address: string, publisher = ""): boolean {
  if (removedPublisher.test(newsSourceName(publisher, address))) return true;
  try {
    const url = new URL(address);
    return removedNewsHost.test(googleNewsFeedSite(url) ?? url.hostname);
  } catch {
    return false;
  }
}

/** Examples kept next to the rule: scripts/check-news-source-names.ts runs them. */
export const NEWS_SOURCE_NAME_EXAMPLES: [raw: string, site: string | undefined, expected: string][] = [
  ["Videogiochi per PC e console | Multiplayer.it", "https://multiplayer.it/feed/rss/homepage/", "Multiplayer.it"],
  ["Tutti i contenuti - BadTaste", "https://www.badtaste.it/feed", "BadTaste"],
  ["Il Sole 24 ORE - Italia", "https://www.ilsole24ore.com/rss/italia.xml", "Il Sole 24 ORE"],
  ["Il Sole 24 ORE - Italia", undefined, "Il Sole 24 ORE"],
  ["Fanpage", "https://www.fanpage.it/feed/", "Fanpage"],
  ["Tom's Hardware", "https://www.tomshw.it/feed/no-offerte", "Tom's Hardware"],
  ["Rolling Stone Italia", "https://www.rollingstone.it/feed/", "Rolling Stone Italia"],
  ["IGN Italia - Videogiochi, Film, Serie TV", "https://it.ign.com/feed.xml", "IGN Italia"],
  ["Ultime notizie – ANSA.it", "https://www.ansa.it/sito/notizie/topnews/topnews_rss.xml", "ANSA.it"],
  ["The Verge -  All Posts", "https://www.theverge.com/rss/index.xml", "The Verge"],
  ["Ars Technica - All content", "https://feeds.arstechnica.com/arstechnica/index", "Ars Technica"],
  ["Le Monde.fr - Actualités et Infos en France et dans le monde", "https://www.lemonde.fr/rss/une.xml", "Le Monde.fr"],
  ["tagesschau.de - die erste Adresse für Nachrichten und Information", "https://www.tagesschau.de/index~rss2.xml", "tagesschau.de"],
  ["Il Post", "https://www.ilpost.it/feed", "Il Post"],
];
