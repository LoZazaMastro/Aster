import { t } from "../i18n";
import "./emulation-console-mark.css";

// Request 162: every console by its maker's full name (Sony PlayStation, SEGA Dreamcast, Microsoft Xbox…).
// The consoles' own «Xbox» is never the store's capitalised XBOX: see t() in i18n.ts.
const consoleNames = {
  nes: "Nintendo Entertainment System",
  fds: "Nintendo Famicom Disk System",
  snes: "Super Nintendo Entertainment System",
  n64: "Nintendo 64",
  gc: "Nintendo GameCube",
  wii: "Nintendo Wii",
  wiiu: "Nintendo Wii U",
  gb: "Nintendo Game Boy",
  gbc: "Nintendo Game Boy Color",
  gba: "Nintendo Game Boy Advance",
  nds: "Nintendo DS",
  "3ds": "Nintendo 3DS",
  switch: "Nintendo Switch",
  ps1: "Sony PlayStation",
  ps2: "Sony PlayStation 2",
  ps3: "Sony PlayStation 3",
  psp: "Sony PlayStation Portable",
  vita: "Sony PlayStation Vita",
  "master-system": "SEGA Master System",
  "mega-drive": "SEGA Mega Drive",
  saturn: "SEGA Saturn",
  dreamcast: "SEGA Dreamcast",
  xbox: "Microsoft Xbox",
  xbox360: "Microsoft Xbox 360",
  arcade: "Arcade",
} as const;

/** Console ids in the alphabetical order of their names, as the console lists show them. */
export const byConsoleName = (a: string, b: string) =>
  emulationConsoleName(a).localeCompare(emulationConsoleName(b), undefined, { sensitivity: "base", numeric: true });

/** The consoles in the order their collections are listed. */
export const emulationConsoleOrder: readonly string[] = Object.keys(consoleNames);
/** A console's name, or its id when Aster doesn't know it. */
export const emulationConsoleName = (consoleId: string): string =>
  Object.hasOwn(consoleNames, consoleId) ? consoleNames[consoleId as keyof typeof consoleNames] : consoleId;

export function hasEmulationConsoleWordmark(consoleId: string | undefined) {
  return !!consoleId && consoleId !== "arcade" && Object.hasOwn(consoleNames, consoleId);
}

// Andrea, 10 Dec (E11): the Emulation library's collections show only each console's horizontal logo
// (Dan Patrick's platform SVG set, chosen by hand, the widest legible version), no name beside it, in
// the tab's own colour like the stores' marks. Width over height of each file's viewBox:
const extendedAspect: Record<string, number> = {
  "3ds": 8.194, dreamcast: 5.824, fds: 5.654, gb: 5.623, gba: 11.186, gbc: 8.308, gc: 4.763, "master-system": 3.085,
  "mega-drive": 5.512, n64: 4.552, nds: 6.993, nes: 6.976, ps1: 5.102, ps2: 5.68, ps3: 4.374, psp: 5.798, saturn: 8.086,
  snes: 7.125, switch: 4.56, vita: 5.423, wii: 2.091, wiiu: 3.325, xbox: 3.979, xbox360: 4.855,
};
export const hasExtendedConsoleLogo = (consoleId: string | undefined) => !!consoleId && Object.hasOwn(extendedAspect, consoleId);

export function EmulationConsoleMark({ consoleId, variant = "wordmark", decorative = false }: {
  consoleId: string;
  variant?: "wordmark" | "badge" | "extended";
  decorative?: boolean;
}) {
  if (variant === "extended") {
    if (!hasExtendedConsoleLogo(consoleId)) return null;
    const url = `url("${import.meta.env.BASE_URL}emulation-console-marks/extended/${consoleId}.svg")`;
    const name = consoleNames[consoleId as keyof typeof consoleNames];
    return <span className="emulation-console-mark--extended" data-console-mark={consoleId} role={decorative ? undefined : "img"}
      aria-label={decorative ? undefined : t(name)} aria-hidden={decorative || undefined}
      style={{ "--mark-ratio": extendedAspect[consoleId], maskImage: url, WebkitMaskImage: url } as React.CSSProperties} />;
  }
  if (!Object.hasOwn(consoleNames, consoleId) || (variant === "wordmark" && !hasEmulationConsoleWordmark(consoleId))) return null;
  const wordmark = consoleId === "switch" ? "switch.png"
    : consoleId === "dreamcast" ? "dreamcast-horizontal.svg" : `${consoleId}.svg`;
  // The collections' icons are LaunchBox's own («Nostalgic Platform Icons», Andrea 9 Dec), 24 px pixel
  // art enlarged four times without smoothing, so they stay sharp at any size.
  const file = variant === "badge" ? `launchbox/${consoleId}.png` : `wide/${wordmark}`;
  const name = consoleNames[consoleId as keyof typeof consoleNames];
  return <img className={`emulation-console-mark emulation-console-mark--${variant}`}
    data-console-mark={consoleId} src={`${import.meta.env.BASE_URL}emulation-console-marks/${file}`} alt={decorative ? "" : t(name)} draggable={false} />;
}
