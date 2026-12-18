import { DEFAULT_ACCENT } from "./aster";
import originalLogo from "./aster-logo.png";
import highResolutionLogo from "../src-tauri/icons/aster-logo.png";

type RGB = readonly [number, number, number];
type HSL = { hue: number; saturation: number; lightness: number };

const defaultRGB: RGB = [255, 207, 18];
const defaultKey = defaultRGB.join(",");
const maxCachedColors = 24;
const logos = new Map<string, Promise<string>>();
const sourcePixels = new Map<boolean, Promise<ImageData>>();

export const asterLogoAsset = (large = false) => large ? highResolutionLogo : originalLogo;

function hexRGB(value: string): RGB | null {
  if (!/^#[\da-f]{3}(?:[\da-f]{3})?$/i.test(value)) return null;
  const hex = value.slice(1);
  const full = hex.length === 3 ? [...hex].map((digit) => digit.repeat(2)).join("") : hex;
  return [parseInt(full.slice(0, 2), 16), parseInt(full.slice(2, 4), 16), parseInt(full.slice(4, 6), 16)];
}

function cssRGB(accent: string): RGB | null {
  const hex = hexRGB(accent.trim());
  if (hex) return hex;
  if (typeof document === "undefined") return null;
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = 1;
  const context = canvas.getContext("2d");
  if (!context) return null;
  context.fillStyle = "transparent";
  context.fillStyle = accent;
  context.fillRect(0, 0, 1, 1);
  const [red, green, blue, alpha] = context.getImageData(0, 0, 1, 1).data;
  return alpha ? [red, green, blue] : null;
}

function rgbToHsl(red: number, green: number, blue: number): HSL {
  const r = red / 255, g = green / 255, b = blue / 255;
  const max = Math.max(r, g, b), min = Math.min(r, g, b);
  const spread = max - min;
  const lightness = (max + min) / 2;
  if (!spread) return { hue: 0, saturation: 0, lightness };
  const sector = max === r ? (g - b) / spread : max === g ? (b - r) / spread + 2 : (r - g) / spread + 4;
  return {
    hue: (sector / 6 + 1) % 1,
    saturation: spread / (1 - Math.abs(2 * lightness - 1)),
    lightness,
  };
}

function hslToRgb(hue: number, saturation: number, lightness: number): RGB {
  const channel = (offset: number) => {
    const k = (offset + hue * 12) % 12;
    const amount = saturation * Math.min(lightness, 1 - lightness);
    return 255 * (lightness - amount * Math.max(-1, Math.min(k - 3, 9 - k, 1)));
  };
  return [channel(0), channel(8), channel(4)];
}

const sourceColor = rgbToHsl(...defaultRGB);

export function recolorAsterLogoPixels(pixels: Uint8ClampedArray, accent: RGB) {
  const tinted = new Uint8ClampedArray(pixels);
  if (accent.join(",") === defaultKey) return tinted;
  const target = rgbToHsl(...accent);
  for (let index = 0; index < pixels.length; index += 4) {
    if (pixels[index + 3] === 0) continue;
    const r = pixels[index], g = pixels[index + 1], b = pixels[index + 2];
    const spread = Math.max(r, g, b) - Math.min(r, g, b);
    if (spread <= 12) continue;
    const source = rgbToHsl(r, g, b);
    const offset = (source.hue - sourceColor.hue + 1.5) % 1 - .5;
    const strength = Math.min(1, (spread - 12) / 35)
      * Math.max(0, Math.min(1, (.16 - Math.abs(offset)) / .07));
    if (!strength) continue;
    const lightness = source.lightness <= sourceColor.lightness
      ? source.lightness * target.lightness / sourceColor.lightness
      : target.lightness + (source.lightness - sourceColor.lightness) * (1 - target.lightness) / (1 - sourceColor.lightness);
    const saturation = Math.min(1, source.saturation * target.saturation / sourceColor.saturation);
    const adjusted = hslToRgb((target.hue + offset + 1) % 1, saturation, lightness);
    tinted[index] = r + (adjusted[0] - r) * strength;
    tinted[index + 1] = g + (adjusted[1] - g) * strength;
    tinted[index + 2] = b + (adjusted[2] - b) * strength;
  }
  return tinted;
}

function loadSourcePixels(large = false): Promise<ImageData> {
  const cached = sourcePixels.get(large);
  if (cached) return cached;
  const request = new Promise<ImageData>((resolve, reject) => {
    const image = new Image();
    image.onload = () => {
      try {
        const canvas = document.createElement("canvas");
        canvas.width = image.naturalWidth;
        canvas.height = image.naturalHeight;
        const context = canvas.getContext("2d");
        if (!context) throw new Error("Logo canvas is unavailable");
        context.drawImage(image, 0, 0);
        resolve(context.getImageData(0, 0, canvas.width, canvas.height));
      } catch (error) {
        reject(error);
      }
    };
    image.onerror = () => reject(new Error("Logo image is unavailable"));
    image.src = asterLogoAsset(large);
  }).catch((error) => {
    sourcePixels.delete(large);
    throw error;
  });
  sourcePixels.set(large, request);
  return request;
}

export function preloadAsterLogo() {
  if (typeof document !== "undefined") void loadSourcePixels().catch(() => {});
}

export function getAccentedAsterLogo(accent: string, large = false): Promise<string> {
  const rgb = cssRGB(accent);
  const original = asterLogoAsset(large);
  if (!rgb || rgb.join(",") === defaultKey || typeof document === "undefined") return Promise.resolve(original);
  const key = `${large ? "large:" : ""}${rgb.join(",")}`;
  const existing = logos.get(key);
  if (existing) return existing;
  const request = loadSourcePixels(large).then((source) => {
    const canvas = document.createElement("canvas");
    canvas.width = source.width;
    canvas.height = source.height;
    const context = canvas.getContext("2d");
    if (!context) return original;
    context.putImageData(new ImageData(recolorAsterLogoPixels(source.data, rgb), source.width, source.height), 0, 0);
    return canvas.toDataURL("image/png");
  }).catch(() => {
    if (logos.get(key) === request) logos.delete(key);
    return original;
  });
  if (logos.size >= maxCachedColors) {
    const oldest = logos.keys().next().value;
    if (oldest) logos.delete(oldest);
  }
  logos.set(key, request);
  return request;
}

export function isDefaultAsterLogo(accent: string) {
  return !accent || accent.trim().toUpperCase() === DEFAULT_ACCENT;
}
