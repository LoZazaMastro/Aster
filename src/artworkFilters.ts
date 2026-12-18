import type { ArtKind } from "./types";
import type { CSSProperties } from "react";

export type ArtworkSize = { width: number; height: number };

export function artworkProportions(fallback: number, size?: ArtworkSize) {
  const ratio = size ? size.width / size.height : fallback;
  return { "--art-aspect": Number.isFinite(ratio) && ratio > 0 ? ratio : fallback } as CSSProperties;
}

export function artworkDimensionsLabel({ width, height }: ArtworkSize) {
  return `${width} × ${height} px`;
}

export const artworkSources = [
  { id: "steamgriddb", label: "SteamGridDB", kinds: ["cover", "hero", "logo", "icon"] },
  { id: "playstation", label: "PlayStation", kinds: ["cover", "hero", "logo"] },
  { id: "igdb", label: "IGDB", kinds: ["cover", "hero"] },
  { id: "nintendo", label: "Nintendo", kinds: ["cover", "hero"] },
  { id: "xbox", label: "XBOX", kinds: ["cover", "hero", "icon"] },
  { id: "iidb", label: "iiDB", kinds: ["cover", "hero", "logo", "icon"] },
  { id: "launchbox", label: "LaunchBox", kinds: ["cover", "hero", "logo"] },
  { id: "ign", label: "IGN", kinds: ["cover"] },
] as const;

export type ArtworkProvider = typeof artworkSources[number]["id"];
export type ExternalArtworkProvider = Exclude<ArtworkProvider, "steamgriddb">;
export type ArtworkSourcePreference = ArtworkProvider | "local" | "alphacoders";

// Older profiles may still name the retired provider.
export function preferredArtworkSource(source?: ArtworkSourcePreference) {
  return source === "alphacoders" ? "launchbox" : source;
}
export type ArtworkKeyField = "key" | "clientId" | "accessToken";
export interface ArtworkPage {
  options: ArtworkOption[];
  connected?: boolean;
  next?: string | null;
  fingerprint?: string | null;
}

export type ArtworkOption = {
  assetId?: string;
  url: string; thumb: string; width?: number; height?: number;
  mime?: string; animated?: boolean; contentKind?: "artwork" | "screenshot";
  sensitiveMotion?: boolean;
  author?: { name: string }; notes?: string;
  sourceLabel?: string;
};
export function artworkPreviewSources(item: ArtworkOption, preferOriginal = false) {
  const moving = item.animated || item.mime === "image/gif" || item.mime === "image/apng" || /\.(?:gif|apng)(?:[?#]|$)/i.test(item.url);
  if (item.sensitiveMotion) return item.thumb !== item.url ? [item.thumb].filter(Boolean) : [];
  const urls = preferOriginal || moving ? [item.url, item.thumb] : [item.thumb, item.url];
  return [...new Set(urls.filter(Boolean))];
}
export type ArtworkProduct = { id: string; title: string; pageUrl?: string; releaseYear?: number; platform?: string };
export const artworkTags = [["untagged", "Untagged"], ["humor", "Humor"], ["nsfw", "Adult content"], ["epilepsy", "Flashing effects"]] as const;
export type ArtworkTag = typeof artworkTags[number][0];
export const defaultArtworkTags: Record<ArtworkTag, boolean> = { untagged: true, humor: false, nsfw: false, epilepsy: false };
export type ArtworkFilters = {
  dimensions?: string; mime?: string; style?: string;
  sizes?: string[]; mimes?: string[]; styles?: string[]; type?: "static" | "animated" | "both";
  tags?: Partial<Record<ArtworkTag, boolean>>;
  content?: "artwork" | "screenshot"; aspect?: "portrait" | "square" | "landscape"; minimum?: number;
};
export const sourceSupports = (provider: ArtworkProvider, kind: ArtKind) =>
  artworkSources.some((item) => item.id === provider && (item.kinds as readonly ArtKind[]).includes(kind === "square_cover" ? "cover" : kind));
export const artworkDimensions = {
  cover: ["600x900", "342x482", "660x930", "512x512", "1024x1024", "460x215", "920x430"],
  hero: ["1920x620", "3840x1240", "1600x650"], logo: [],
  icon: ["32x32", "64x64", "96x96", "128x128", "192x192", "256x256", "512x512", "1024x1024"],
};
export const artworkStyles = {
  cover: [["alternate", "Alternate"], ["white_logo", "White logo"], ["no_logo", "Without logo"], ["blurred", "Blurred"], ["material", "Minimal"]],
  hero: [["alternate", "Alternate"], ["blurred", "Blurred"], ["material", "Minimal"]],
  logo: [["official", "Official"], ["white", "White"], ["black", "Black"], ["custom", "Custom"]],
  icon: [["official", "Official"], ["custom", "Custom"]],
} as const;
const png = ["image/png", "PNG"] as const;
const jpeg = ["image/jpeg", "JPEG"] as const;
const webp = ["image/webp", "WebP"] as const;
export const artworkFormats = {
  cover: [png, jpeg, webp], hero: [png, jpeg, webp], logo: [png, webp],
  icon: [png, ["image/vnd.microsoft.icon", "ICO"]],
} as const;
export const artworkQuality = { cover: [720, 900, 1440], hero: [1280, 1920, 2560, 3200, 3840, 5120, 7680], logo: [512, 1024, 1600], icon: [128, 256, 512] };
export const sourceContent = new Set<ArtworkProvider>(["playstation", "igdb", "nintendo", "xbox", "iidb"]);
function format(item: ArtworkOption) {
  if (item.mime) return item.mime.toLowerCase().split(";")[0];
  const pathname = item.url.split(/[?#]/)[0];
  const extension = pathname.split(".").at(-1)?.toLowerCase();
  if (extension === "jpg" || extension === "jpeg") return "image/jpeg";
  if (extension === "png" || extension === "webp" || extension === "gif") return `image/${extension}`;
  return extension === "ico" ? "image/vnd.microsoft.icon" : "";
}

export function artworkMatches(item: ArtworkOption, filter: ArtworkFilters, kind: ArtKind, provider: ArtworkProvider) {
  const formats = filter.mimes ?? (filter.mime ? [filter.mime] : []);
  if (provider !== "steamgriddb" && formats.length && !formats.includes(format(item))) return false;
  if (filter.content && item.contentKind !== filter.content && provider !== "steamgriddb") return false;
  const width = item.width ?? 0;
  const height = item.height ?? 0;
  if (filter.aspect) {
    if (!width || !height) return false;
    const aspect = width / height;
    if ((aspect < .91 ? "portrait" : aspect > 1.1 ? "landscape" : "square") !== filter.aspect) return false;
  }
  if (filter.minimum) {
    const size = kind === "cover" || kind === "square_cover" ? height : kind === "icon" ? Math.min(width, height) : width;
    if (size < filter.minimum) return false;
  }
  return true;
}
