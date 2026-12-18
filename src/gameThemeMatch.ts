// Which video is a game's theme, and which games had none: no service is called from here, so
// this part can be tested on its own (gameThemeMatch.test.mjs).
import type { YouTubeResult } from "./asterApi";

const theme = /(?:^| )(?:main (?:menu|title|theme)|title screen|opening theme|theme song)(?: |$)/;
const official = /(?:^| )(?:official soundtrack|original soundtrack)(?: |$)/;
const variant = /(?:^| )(?:remix|cover|parody|reaction|lofi|lo fi|piano cover|fan made|extended|loop|full album|trailer|epic version|epic cover|slowed|nightcore|8 bit|\d+ hours?)(?: |$)/;
const marker = /^(?:(?:the )?(?:official |original )?soundtrack|ost|main |title screen|opening theme|theme\b)/;

// A search that worked and found nothing is remembered for a week, so the next automatic pass
// does not ask the service again for the same game. A failed search is never remembered.
const MISSES = "aster.themeMisses.v1";
const MISS_TTL = 7 * 24 * 60 * 60 * 1000;
type MissKind = "theme" | "soundbite";
function misses(): Record<string, number> {
  if (typeof localStorage === "undefined") return {};
  try {
    const stored = JSON.parse(localStorage.getItem(MISSES) || "{}");
    return stored && typeof stored === "object" ? stored : {};
  } catch { return {}; }
}
const missKey = (kind: MissKind, name: string) => kind + ":" + words(soundtrackTitle(name));
export function knownThemeMiss(kind: MissKind, name: string, now = Date.now()) {
  const at = misses()[missKey(kind, name)];
  return typeof at === "number" && now - at < MISS_TTL && at <= now;
}
export function rememberThemeMiss(kind: MissKind, name: string, now = Date.now()) {
  if (typeof localStorage === "undefined") return;
  const fresh = Object.entries(misses()).filter(([, at]) => typeof at === "number" && now - at < MISS_TTL)
    .sort((left, right) => right[1] - left[1]).slice(0, 1999);
  try { localStorage.setItem(MISSES, JSON.stringify({ ...Object.fromEntries(fresh), [missKey(kind, name)]: now })); } catch { /* storage full: nothing to remember */ }
}

// A sequel is «II» in the library and «2» in half the video titles: both are read as the number.
// A lone «i» stays a word and so does «x»: «Mega Man X» is not «Mega Man 10».
const roman: Record<string, string> = { ii: "2", iii: "3", iv: "4", v: "5", vi: "6", vii: "7", viii: "8", ix: "9",
  xi: "11", xii: "12", xiii: "13", xiv: "14", xv: "15", xvi: "16" };
function words(value: string) {
  return value.replace(/[™®©]/g, "").normalize("NFKD").replace(/\p{Mark}/gu, "").toLowerCase()
    .replace(/&/g, " and ").replace(/[^\p{Letter}\p{Number}]+/gu, " ").trim()
    .split(" ").map((word) => roman[word] ?? word).join(" ");
}

function wholePhrase(title: string, phrase: string) {
  return (" " + title + " ").includes(" " + phrase + " ");
}

export function soundtrackTitle(name: string) {
  const trimmed = name.replace(/\s*(?:[-–—:]\s*)?\b(?:(?:digital\s+)?(?:deluxe|standard|gold|ultimate|goty|game of the year|definitive|enhanced|complete|anniversary|special|legendary|premium)\s+edition|goty|(?:hd\s+)?remaster(?:ed)?|director['’]?s\s+cut)\s*$/i, "").trim();
  return trimmed || name;
}

function directTitleMatch(result: string, game: string) {
  const before = result.startsWith(game + " ") && marker.test(result.slice(game.length + 1));
  const after = (result.endsWith(" " + game) || result.includes(" " + game + " "))
    && /^(?:the )?(?:(?:official |original )?soundtrack|main (?:menu|theme)|opening theme|theme song|title screen) (?:of |from |for )?/.test(result)
    && marker.test(result.split(game, 2)[1]?.trim() || "theme");
  return before || after;
}

export function rankGameThemes(name: string, titles: readonly string[], candidates: YouTubeResult[]) {
  const game = words(soundtrackTitle(name));
  if (!game) return [];
  const conflicting = titles.map(title => words(soundtrackTitle(title))).filter((title) => title.length > game.length && wholePhrase(title, game));
  const ranked: { item: YouTubeResult; score: number }[] = [];
  for (const item of candidates) {
    const title = words(item.title);
    if (!wholePhrase(title, game) || variant.test(title) || conflicting.some(other => wholePhrase(title, other))) continue;
    const following = (" " + title + " ").split(" " + game + " ")[1]?.trim() ?? "";
    // A number right after the name is another chapter; «1» is this one, as people write the first.
    if (/^(?:(?!1(?: |$))\d+|x)(?: |$)/.test(following)) continue;
    if (item.duration != null && (item.duration < 15 || item.duration > 900)) continue;
    if (!/\b(ost|soundtrack|theme|menu|opening|title)\b/.test(title)) continue;
    const score = Number(directTitleMatch(title, game)) * 4 + Number(theme.test(title)) * 2 + Number(official.test(title));
    ranked.push({ item, score });
  }
  return ranked.sort((left, right) => right.score - left.score).map(({ item }) => item);
}
