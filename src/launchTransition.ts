import type { CurtainSettings } from "./gameMedia";
import { playLaunchGesture } from "./launchGesture";

// Onda follows the real title, from its position at the press to the editor's
// final layout. Keeping these times together also gives Windows the same deadline.
export function beginLaunchTransition(settings?: CurtainSettings, volume?: number) {
  const started = performance.now();
  const selector = ".details:not([inert]) .details-title img.details-logo.is-loaded";
  const copy = settings?.showLogo === false ? null : document.querySelector<HTMLImageElement>(selector + "[data-logo-copy]");
  const image = settings?.showLogo === false ? null : copy?.naturalWidth ? copy :
    document.querySelector<HTMLImageElement>(selector);
  let box = image?.getBoundingClientRect();
  const crop = image?.style.getPropertyValue("object-view-box") ?? "";
  if (image && box?.width && box.height) {
    const [top, right = top, bottom = top, left = right] =
      /inset\(([^)]*)\)/.exec(crop)?.[1].trim().split(/\s+/).map(v => parseFloat(v) / 100) ?? [0];
    const w = image.naturalWidth * (1 - left - right), h = image.naturalHeight * (1 - top - bottom);
    if (w > 0 && h > 0) {
      // The title has a minimum height. Fly the actual bottom-left aligned artwork.
      const scale = Math.min(box.width / w, box.height / h);
      box = new DOMRect(box.left, box.bottom - h * scale, w * scale, h * scale);
    }
  }
  const from = image && box?.width && box.height && box.bottom > 0 && box.top < window.innerHeight && image.naturalWidth ? {
    src: image.currentSrc || image.src,
    crop,
    box,
  } : null;
  const flightMs = from ? 1020 / 1.3 : 350;
  const releaseMs = from ? 1010 : 620;
  const track = settings?.track;
  const hasTrack = !!track?.src && track.enabled !== false && (track.volume ?? 50) > 0 && (volume ?? 100) > 0;
  const stop = playLaunchGesture({ flightMs, logo: !!from, splash: !hasTrack });
  return { started, from, flightMs, releaseMs, hasTrack, stop, end: started + flightMs + releaseMs };
}
export type LaunchTransition = ReturnType<typeof beginLaunchTransition>;

