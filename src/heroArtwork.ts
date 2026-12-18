import { useEffect, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";

import { isThumbSrc, thumbSrc } from "./artLoader";

export type HeroCrop = { path: string; width: number; height: number; centered?: boolean };

type Entry = { result?: HeroCrop | null; pending: Promise<HeroCrop | null> };
const crops = new Map<string, Entry>();

function eligible(source: string) {
  return isTauri() && /^(?:https:\/\/|[a-z]:[\\/]|[\\/])/i.test(source) &&
    !/\.(?:jpg|jpeg|gif|svg|bmp)(?:[?#]|$)/i.test(source);
}

/** Undefined means the original still needs to be checked. Null means use the original. */
export function knownHeroCrop(source: string): HeroCrop | null | undefined {
  return eligible(source) ? crops.get(source)?.result : null;
}

// A failed native crop can leave only the original in remote-art. Keep the
// existing local image protocol and check the alpha, never just the dimensions.
async function centeredHero(source: string): Promise<HeroCrop | null> {
  if (!/^https:\/\/(?:[a-z0-9-]+\.)*steamgriddb\.com\/hero\/[^/?#]+\.png(?:[?#]|$)/i.test(source)) return null;
  try {
    const path = thumbSrc(source, 3840);
    if (!isThumbSrc(path)) return null;
    const image = new Image();
    image.crossOrigin = "anonymous";
    image.src = path;
    await image.decode();
    const { naturalWidth: width, naturalHeight: height } = image;
    const center = height * 16 / 9;
    if (height < 90 || width < center * 1.1) return null;
    const canvas = document.createElement("canvas");
    const w = canvas.width = 512;
    const h = canvas.height = Math.round(w * height / width);
    if (h < 32) return null;
    const ctx = canvas.getContext("2d", { willReadFrequently: true });
    if (!ctx) return null;
    ctx.drawImage(image, 0, 0, w, h);
    const rgba = ctx.getImageData(0, 0, w, h).data;
    const edge = (width - center) * w / (2 * width);
    for (let y = 0; y < h; y++) {
      for (let x = 0; x < w; x++) {
        const d = Math.min(x, w - x - 1) + .5 - edge;
        const alpha = rgba[4 * (y * w + x) + 3];
        if ((d < -1.5 && alpha > 8) || (d > 1.5 && alpha < 247)) return null;
      }
    }
    return { path, width: Math.round(center), height, centered: true };
  } catch { return null; }
}

export function heroCrop(source: string): Promise<HeroCrop | null> {
  if (!eligible(source)) return Promise.resolve(null);
  const found = crops.get(source);
  if (found) return found.pending;
  if (crops.size >= 512) {
    for (const [key, entry] of crops) {
      if (entry.result !== undefined) { crops.delete(key); break; }
    }
  }
  const pending = invoke<HeroCrop | null>("hero_crop", { source }).then(result => result ?? centeredHero(source), async error => {
    const recovered = await centeredHero(source);
    if (!recovered) throw error;
    return recovered;
  }).then((result) => {
    entry.result = result;
    return result;
  }, () => {
    crops.delete(source);
    return null;
  });
  const entry: Entry = { pending };
  crops.set(source, entry);
  return pending;
}

export function useHeroCrop(source: string, active: boolean) {
  const [settled, setSettled] = useState<{ source: string; crop: HeroCrop | null }>();
  const known = active ? knownHeroCrop(source) : null;
  useEffect(() => {
    if (known !== undefined) return;
    let current = true;
    void heroCrop(source).then((crop) => { if (current) setSettled({ source, crop }); });
    return () => { current = false; };
  }, [source, known]);
  return known !== undefined ? known : settled?.source === source ? settled.crop : undefined;
}
