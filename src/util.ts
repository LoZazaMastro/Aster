import { formatCalendarDate } from "./clock";
import { toSrc } from "./api";
import { artEdge, thumbSrc } from "./artLoader";
import { locale, t } from "./i18n";
import type { Game, InstallProgress, Source } from "./types";

export const SOURCE_NAME: Record<Source, string> = {
  steam: "Steam",
  epic: "Epic Games",
  gog: "GOG",
  xbox: "XBOX",
  ubisoft: "Ubisoft Connect",
  amazon: "Amazon Games",
  ea: "EA app",
  battlenet: "Battle.net",
  itch: "itch.io",
  custom: "Local games",
};

const durationUnit = (value: number, unit: "hour" | "minute") => new Intl.NumberFormat(locale(), {
  style: "unit", unit, unitDisplay: "long", maximumFractionDigits: 1,
}).format(value);

export function playtime(minutes: number): string {
  if (minutes <= 0) return t("Not played yet");
  if (minutes < 60) return durationUnit(minutes, "minute");
  const h = Math.floor(minutes / 60);
  const m = minutes % 60;
  const hours = durationUnit(h, "hour");
  return h >= 100 || !m ? hours : `${hours} ${durationUnit(m, "minute")}`;
}

export function playedTime(minutes: number): string {
  return minutes < 60 ? durationUnit(minutes, "minute") : durationUnit(minutes / 60, "hour");
}

const calendarDay = (date: Date) => Date.UTC(date.getFullYear(), date.getMonth(), date.getDate()) / 86400000;

export function lastPlayed(ts?: number | null): string | null {
  if (!ts || !Number.isFinite(ts) || ts < 0 || ts * 1000 > Date.now()) return null;
  const date = new Date(ts * 1000);
  const days = calendarDay(new Date()) - calendarDay(date);
  if (days <= 0) return t("Today");
  if (days === 1) return t("Yesterday");
  if (days < 7) return t("{days} days ago", { days });
  if (days < 30) {
    const w = Math.floor(days / 7);
    return w === 1 ? t("Last week") : t("{w} weeks ago", { w });
  }
  return formatCalendarDate(new Intl.DateTimeFormat(locale(), { day: "numeric", month: "short", year: days > 330 ? "numeric" : undefined }), date);
}

export function size(bytes?: number | null): string {
  if (!bytes || !Number.isFinite(bytes) || bytes < 0) return "—";
  if (bytes < 1024 ** 2) {
    const unit = bytes < 1024 ? "byte" : "kilobyte";
    const amount = unit === "byte" ? bytes : bytes / 1024;
    return amount.toLocaleString(locale(), { style: "unit", unit, maximumFractionDigits: unit === "byte" ? 0 : 1 });
  }
  const gb = bytes / 1024 ** 3;
  const digits = gb >= 100 ? 0 : 1;
  const n = gb.toLocaleString(locale(), { minimumFractionDigits: digits, maximumFractionDigits: digits });
  return gb >= 1 ? t("{n} GB", { n }) : t("{n} MB", { n: Math.round(bytes / 1024 ** 2) });
}

/** A price the Store gives as a number, in the player's format. */
export function money(value: number, currency: string | null): string {
  if (!value) return t("Free");
  try {
    return new Intl.NumberFormat(locale(), { style: "currency", currency: currency ?? "USD" }).format(value);
  } catch {
    return `${value} ${currency ?? ""}`.trim();
  }
}

export function speedText(bytesPerSecond: number): string {
  if (bytesPerSecond < 99_950) {
    const kilobytes = bytesPerSecond / 1000;
    const options = kilobytes > 0 && kilobytes < 1 ? { maximumSignificantDigits: 2 } : { maximumFractionDigits: 1 };
    return t("{n} kB/s", { n: kilobytes.toLocaleString(locale(), options) });
  }
  return t("{n} MB/s", { n: (bytesPerSecond / 1024 ** 2).toLocaleString(locale(), { minimumFractionDigits: 1, maximumFractionDigits: 1 }) });
}

export function timeLeft(seconds: number): string {
  const minutes = Math.ceil(seconds / 60);
  if (minutes <= 1) return t("Less than a minute left");
  const h = Math.floor(minutes / 60);
  return h ? t("{h} h {m} min left", { h, m: minutes % 60 }) : t("{m} min left", { m: minutes });
}

/** Steam reports network bytes during download and bytes to apply during installation.
 * Neither is the final installed size, particularly for patches. */
export function installSizeStat(p: InstallProgress, fallback?: number | null) {
  const steam = p.id.startsWith("steam:");
  // Windows reports 1 until it knows the size.
  const all = Number.isSafeInteger(p.total) && p.total > 1 ? p.total : steam ? null : fallback;
  if (steam) {
    if (p.state === "installing") {
      return { shown: all && p.downloaded > 0 ? { value: size(all), label: t("Installing…") } : null, all: null };
    }
    if (!["downloading", "paused", "pending"].includes(p.state)) return { shown: null, all: null };
    if (!(p.downloaded > 0)) return { shown: all ? { value: size(all), label: t("Download size") } : null, all };
  }
  const label = all ? t("of {size}", { size: size(all) }) : p.downloaded ? t("Downloaded") : t("Download size");
  return { shown: { value: size(p.downloaded), label }, all };
}

export function installLabel(p: InstallProgress): string {
  const source = p.id.split(":", 1)[0] as Source;
  // Steam uses different byte counters for transfer and staging. Match the
  // activity ring whenever we have the actual numerator and denominator.
  const measured = steamBytesKnown(p);
  const value = measured ? 100 * p.downloaded / p.total : Number.isFinite(p.percent) ? p.percent : 0;
  const limit = p.state === "downloading" || (measured && p.downloaded < p.total) ? 99 : 100;
  const percent = Math.min(limit, Math.max(0, Math.floor(value)));
  // The store's own step comes first: «Download 40%» while it checks files or waits would be wrong.
  if (p.state === "downloading" || p.state === "installing") {
    if (p.phase === "retrying") return retryLabel(p.retryAt);
    if (p.phase === "verifying") {
      return p.state === "installing" && p.total > 0 && percent < 100 ? t("Verifying files… {percent}%", { percent }) : t("Verifying files…");
    }
  }
  // DLC go through the update queue but never read as the game's update.
  if (p.content === "dlc") {
    if (p.state === "pending" && source === "steam") return t("Waiting for Steam…");
    if (p.state === "pending") return p.queuePosition ? [t("Queued"), SOURCE_NAME[source], "#" + p.queuePosition].filter(Boolean).join(" · ") : t("Waiting to install…");
    if (p.state === "downloading" && !downloadComplete(p)) {
      return p.total > 0 ? t("Downloading DLC… {percent}%", { percent }) : t("Downloading DLC…");
    }
    if (p.state === "downloading" || p.state === "installing") return t("Installing DLC…");
    if (p.state === "done") return t("Installed");
  }
  switch (p.state) {
    case "client":
      // Steam reaches this state only when its own window asks for the install: say where to answer.
      if (source === "steam") return t("Confirm the installation in Steam's window");
      return t("Waiting for {store}", { store: SOURCE_NAME[source] ?? t("Store") });
    case "pending":
      if (p.queuePosition && p.queuePosition > 0) {
        return [t(p.update ? "Update queued" : "Queued"), SOURCE_NAME[source], "#" + p.queuePosition].filter(Boolean).join(" · ");
      }
      return p.id.startsWith("steam:") ? t("Waiting for Steam…") : t("Waiting to install…");
    case "paused":
      return t(p.update ? "Update paused" : "Install paused");
    case "canceling":
      return t("Canceling…");
    case "done":
      return t("Installed");
    case "downloading":
      // Andrea, 19 Dec: a finished download is no longer «Download 100%». Stores keep reporting
      // "downloading" while they unpack and check the files, so a complete download reads as the next step.
      if (downloadComplete(p)) return t("Installing…");
      // An update has two steps, as Steam shows them: the download, then applying it to the game.
      if (p.update) return t("Downloading update… {percent}%", { percent });
      return p.total > 0 ? t("Downloading… {percent}%", { percent }) : t("Downloading…");
    default:
      if (p.update && source === "steam" && (p.total <= 0 || percent === 100)) return t("Installing…");
      if (p.update) return t("Applying update… {percent}%", { percent });
      return percent >= 100 || p.total <= 0 ? t("Installing…") : t("Installing… {percent}%", { percent });
  }
}

/** «Waiting to retry · 0:08» until the store tries again, then «Retrying…». */
export function retryLabel(at: number | undefined, now = Date.now()): string {
  const left = at === undefined || !Number.isFinite(at) ? 0 : Math.ceil((at - now) / 1000);
  return left > 0 ? t("Waiting to retry · {time}", { time: countdownClock(left) }) : t("Retrying…");
}

/** «File in use · retrying in 0:04» while a move waits for a file another program holds. */
export function fileInUseLabel(at: number | undefined, now = Date.now()): string {
  const left = at === undefined || !Number.isFinite(at) ? 0 : Math.ceil((at - now) / 1000);
  return left > 0 ? t("File in use · retrying in {time}", { time: countdownClock(left) }) : t("Retrying…");
}

function countdownClock(seconds: number): string {
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
}

function steamBytesKnown(p: InstallProgress): boolean {
  return p.id.startsWith("steam:") && Number.isSafeInteger(p.total) && p.total > 0
    && Number.isSafeInteger(p.downloaded) && p.downloaded >= 0;
}

// A single-precision percentage can round to 100 before the last bytes arrive.
export function downloadComplete(p: InstallProgress): boolean {
  if (steamBytesKnown(p)) return p.downloaded >= p.total;
  return p.percent >= 100 || (p.total > 0 && p.downloaded >= p.total);
}

// In the Steam queue only a partial byte counter belongs to this download.
// The overall percentage may still describe a previous or pending disk step.
export function installBarPercent(p: InstallProgress): number | undefined {
  if (!p.id.startsWith("steam:")) return p.percent;
  if (p.state === "downloading" && downloadComplete(p)) return undefined;
  if ((p.state === "downloading" || p.state === "paused") && steamBytesKnown(p)) return 100 * Math.min(p.downloaded, p.total) / p.total;
  if (p.state === "pending" || p.state === "installing") {
    if (!steamBytesKnown(p) || p.downloaded <= 0 || p.downloaded > p.total) return undefined;
    if (p.state === "pending" && p.downloaded === p.total) return undefined;
    return 100 * p.downloaded / p.total;
  }
  return p.percent;
}

export function hash(s: string): number {
  let h = 2166136261;
  for (let i = 0; i < s.length; i++) h = Math.imul(h ^ s.charCodeAt(i), 16777619);
  return h >>> 0;
}

/** A stable two-tone gradient per title, for games with no art at all. */
export function placeholderHue(name: string): number {
  return hash(name) % 360;
}

const normalize = (s: string) =>
  s.toLowerCase().normalize("NFKD").replace(/[̀-ͯ]/g, "").replace(/[^\p{L}\p{N}]+/gu, " ").trim();

const EDITION_WORDS = new Set(
  "standard deluxe ultimate gold complete definitive goty game of the year cross gen edition bundle for windows pc launcher elite".split(" "),
);

/** A store title without its edition, for matching the same game across listings:
 * "Forza Horizon 5 Standard Edition" and "Forza Horizon 5" both become "forza horizon 5". */
export function baseTitle(name: string): string {
  const words = normalize(name).split(" ");
  while (words.length > 1 && EDITION_WORDS.has(words[words.length - 1])) words.pop();
  return words.join(" ");
}

/** Substring match, plus initials ("rdr" → Red Dead Redemption). */
export function matches(game: Game, query: string): boolean {
  const q = normalize(query);
  if (!q) return true;
  const name = normalize(game.name);
  if (name.includes(q)) return true;
  const initials = name.split(" ").map((w) => w[0]).join("");
  return q.length >= 2 && !q.includes(" ") && initials.startsWith(q);
}

// ---- Accent colour from cover art ------------------------------------------------

export const DEFAULT_ACCENT = "#ff6b3d";
const accentCache = new Map<string, string>();

function rgbToHsl(r: number, g: number, b: number): [number, number, number] {
  r /= 255; g /= 255; b /= 255;
  const max = Math.max(r, g, b), min = Math.min(r, g, b);
  const l = (max + min) / 2;
  if (max === min) return [0, 0, l];
  const d = max - min;
  const s = l > 0.5 ? d / (2 - max - min) : d / (max + min);
  const h = max === r ? (g - b) / d + (g < b ? 6 : 0) : max === g ? (b - r) / d + 2 : (r - g) / d + 4;
  return [h * 60, s, l];
}

export function loadCors(src: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.crossOrigin = "anonymous";
    img.onload = () => resolve(img);
    img.onerror = reject;
    img.src = src;
  });
}

export async function accentForImage(path: string, includeNeutral = false): Promise<string | null> {
  // Sampled down to 24×36 anyway: a 64 px copy instead of decoding a 1200×1800 cover on the main thread.
  const small = thumbSrc(path, artEdge.accent());
  const image = await loadCors(small).catch((error) => {
    if (small === toSrc(path)) throw error;
    return loadCors(toSrc(path));
  });
  const canvas = document.createElement("canvas");
  canvas.width = 24;
  canvas.height = 36;
  const context = canvas.getContext("2d", { willReadFrequently: true });
  if (!context) return null;
  context.drawImage(image, 0, 0, 24, 36);
  const pixels = context.getImageData(0, 0, 24, 36).data;
  const buckets = Array.from({ length: 12 }, () => ({ weight: 0, hue: 0, saturation: 0 }));
  let lightnessTotal = 0;
  let visiblePixels = 0;
  for (let i = 0; i < pixels.length; i += 4) {
    if (pixels[i + 3] < 128) continue;
    const [hue, saturation, lightness] = rgbToHsl(pixels[i], pixels[i + 1], pixels[i + 2]);
    lightnessTotal += lightness;
    visiblePixels++;
    if (lightness < .12 || lightness > .92 || saturation < .2) continue;
    const weight = saturation * saturation * (1 - Math.abs(lightness - .5));
    const bucket = buckets[Math.floor(hue / 30) % 12];
    bucket.weight += weight;
    bucket.hue += hue * weight;
    bucket.saturation += saturation * weight;
  }
  const best = buckets.reduce((a, b) => b.weight > a.weight ? b : a);
  if (best.weight < .6) return includeNeutral && visiblePixels
    ? `hsl(0 0% ${Math.round(56 + 24 * lightnessTotal / visiblePixels)}%)`
    : null;
  const hue = Math.round(best.hue / best.weight);
  const saturation = Math.round(Math.min(95, Math.max(60, best.saturation / best.weight * 100)));
  return `hsl(${hue} ${saturation}% 62%)`;
}

export async function accentFor(game: Game): Promise<string> {
  const cached = accentCache.get(game.id);
  if (cached) return cached;
  for (const path of [...game.art.cover, ...game.art.hero, ...(game.kind === "app" ? game.art.icon : [])]) {
    try {
      const color = await accentForImage(path) ?? DEFAULT_ACCENT;
      accentCache.set(game.id, color);
      return color;
    } catch {
      // Tainted or missing: try the next candidate.
    }
  }
  accentCache.set(game.id, DEFAULT_ACCENT);
  return DEFAULT_ACCENT;
}

// ---- Logo trimming -----------------------------------------------------------------

const trimCache = new Map<string, Promise<string | null>>();
const MAX_LOGO_TRIMS = 512;

/**
 * Store logos ship with wide transparent margins. Returns an `object-view-box` inset that
 * crops to the visible pixels, or null when the image can't be read (no CORS) or is tight.
 */
export function logoViewBox(src: string, image: HTMLImageElement): Promise<string | null> {
  const cached = trimCache.get(src);
  if (cached) return cached;
  const pending = trimLogo(src, image);
  if (trimCache.size >= MAX_LOGO_TRIMS) {
    const oldest = trimCache.keys().next().value;
    if (oldest !== undefined) trimCache.delete(oldest);
  }
  trimCache.set(src, pending);
  return pending;
}

async function trimLogo(src: string, image: HTMLImageElement): Promise<string | null> {
  let box: string | null = null;
  try {
    const owner = image.ownerDocument;
    const url = new URL(src, owner.baseURI);
    const readable = url.protocol === "data:" || url.origin === owner.location?.origin;
    const img = readable ? image : await loadCors(src);
    const w = 200;
    const h = Math.max(1, Math.round((w * img.naturalHeight) / img.naturalWidth));
    const canvas = owner.createElement("canvas");
    canvas.width = w;
    canvas.height = h;
    const c = canvas.getContext("2d", { willReadFrequently: true })!;
    // Decoded and shrunk off the main thread: drawing the full-size logo straight onto the canvas decoded it
    // synchronously, a visible stall while the Home shelf moved.
    const small = typeof createImageBitmap === "function"
      ? await createImageBitmap(img, { resizeWidth: w, resizeHeight: h, resizeQuality: "low" }).catch(() => null) : null;
    if (small) {
      c.drawImage(small, 0, 0, w, h);
      small.close();
    } else {
      c.drawImage(img, 0, 0, w, h);
    }
    const px = c.getImageData(0, 0, w, h).data;
    let [x0, y0, x1, y1] = [w, h, -1, -1];
    for (let y = 0; y < h; y++) {
      for (let x = 0; x < w; x++) {
        if (px[(y * w + x) * 4 + 3] > 24) {
          if (x < x0) x0 = x;
          if (x > x1) x1 = x;
          if (y < y0) y0 = y;
          if (y > y1) y1 = y;
        }
      }
    }
    if (x1 >= 0) {
      const pct = (n: number, of: number) => `${Math.max(0, (n / of) * 100 - 0.5).toFixed(2)}%`;
      const inset = [pct(y0, h), pct(w - 1 - x1, w), pct(h - 1 - y1, h), pct(x0, w)];
      if (inset.some((v) => parseFloat(v) > 3)) box = `inset(${inset.join(" ")})`;
    }
  } catch {
    // Tainted canvas or failed load: show the logo untrimmed.
  }
  return box;
}
