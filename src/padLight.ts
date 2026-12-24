/**
 * Andrea, 14 Dec: the DualSense light bar shows the colour Aster shows. The interface's accent is the base; a
 * colour the focus is resting on (the accent swatches in Settings, the colour in Aster's eye in the onboarding)
 * is shown at once, before it is chosen, and the base comes back when the focus leaves it.
 */
import { isTauri } from "./api";

let base = "";
let preview: string | null = null;
let nowPlaying: string | null = null;
let sent = "";

/** The automatic accent is written as «hsl(h s% l%)»; the pad takes #rrggbb. Null for anything else. */
export function padLightHex(color: string): string | null {
  if (/^#[0-9a-f]{6}$/i.test(color)) return color.toLowerCase();
  const short = /^#([0-9a-f])([0-9a-f])([0-9a-f])$/i.exec(color);
  if (short) return ("#" + short[1] + short[1] + short[2] + short[2] + short[3] + short[3]).toLowerCase();
  const hsl = /^hsl\(\s*(-?[\d.]+)(?:deg)?[\s,]+([\d.]+)%[\s,]+([\d.]+)%\s*\)$/i.exec(color);
  if (!hsl) return null;
  const hue = ((Number(hsl[1]) % 360) + 360) % 360, s = Math.min(1, Number(hsl[2]) / 100), l = Math.min(1, Number(hsl[3]) / 100);
  const a = s * Math.min(l, 1 - l);
  const part = (n: number) => {
    const k = (n + hue / 30) % 12;
    return Math.round(255 * (l - a * Math.max(-1, Math.min(k - 3, 9 - k, 1)))).toString(16).padStart(2, "0");
  };
  return "#" + part(0) + part(8) + part(4);
}

/** Andrea, 14 Dec: «anche se la rotazione dei colori è in corso il led del controller non cambia». While the
 *  automatic colour is turning through the spectrum (the onboarding's accent step, the automatic swatch in
 *  Settings) the turn is a CSS animation: the colour on screen is read here, several times a second. */
const TURNING = [
  [".setup[data-automatic-accent]", "--setup-spectrum-hue"],
  [".aster-settings[data-automatic-accent=\"true\"]:has(.aster-settings-appearance), .aster-settings:has(.aster-setting-accent-demo.is-automatic)", "--settings-spectrum-hue"],
] as const;
let turning: string | null = null;
// Live collections: checking them costs nothing, unlike a :has() query and getComputedStyle, which force a
// style pass of the whole page. Those run only while the onboarding or Settings is open (Andrea, 17 Dec:
// «ogni tanto il menu … soffre di qualche piccolo rallentamento», on Home too).
const hosts = typeof document !== "undefined"
  ? [document.getElementsByClassName("setup"), document.getElementsByClassName("aster-settings")] : [];
function readTurning() {
  let found: string | null = null;
  if (hosts.every((list) => list.length === 0)) {
    if (turning !== null) { turning = null; push(); }
    return;
  }
  for (const [selector, property] of TURNING) {
    const element = document.querySelector(selector);
    const hue = element ? parseFloat(getComputedStyle(element).getPropertyValue(property)) : NaN;
    if (Number.isFinite(hue)) { found = `hsl(${Math.round(hue)} 78% 57%)`; break; }
  }
  if (found === turning) return;
  turning = found;
  push();
}
if (isTauri && typeof window !== "undefined") window.setInterval(readTurning, 120);

function push() {
  const color = padLightHex(preview || turning || nowPlaying || base) ?? "";
  if (!isTauri || color === sent || !color) return;
  sent = color;
  void import("@tauri-apps/api/core").then(({ invoke }) => invoke("pad_light", { color })).catch(() => { sent = ""; });
}

/** The interface's accent, the automatic one too, as it changes. */
export function setPadLight(color: string) {
  base = color;
  push();
}

/** The colour under the focus, or null when the focus is on nothing that has one. */
export function previewPadLight(color: string | null) {
  preview = color;
  push();
}

export function setNowPlayingPadLight(color: string | null) {
  nowPlaying = color;
  push();
}
