import { useEffect, useState } from "react";

type IconPath = readonly [string, (string | null)?, (string | null)?, (string | null)?];
export type ShortcutIcon = readonly [label: string, filled: 0 | 1, paths: readonly IconPath[]];
export type ShortcutIcons = Record<string, ShortcutIcon>;

export const SHORTCUT_PREFIX = "shortcuts:";
let catalogue: ShortcutIcons | undefined;
let request: Promise<ShortcutIcons> | undefined;

export function useShortcutIcons(active: boolean) {
  const [icons, setIcons] = useState(catalogue);
  useEffect(() => {
    if (!active || icons) return;
    let current = true;
    request ??= import("../assets/shortcuts/icon-catalog.json").then((module) => {
      catalogue = module.default as unknown as ShortcutIcons;
      return catalogue;
    }).catch((error) => {
      request = undefined;
      throw error;
    });
    void request.then((loaded) => { if (current) setIcons(loaded); }, () => {
      if (current) setIcons({});
    });
    return () => { current = false; };
  }, [active, icons]);
  return active ? icons : undefined;
}

export function ShortcutGlyph({ icon, className = "" }: { icon: ShortcutIcon; className?: string }) {
  const [, filled, paths] = icon;
  return <svg className={`aster-icon shortcut-glyph ${className}`.trim()} viewBox="0 0 24 24" aria-hidden="true"
    fill={filled ? "currentColor" : "none"} stroke={filled ? undefined : "currentColor"} strokeWidth={filled ? undefined : 2}
    strokeLinecap="round" strokeLinejoin="round">
    {paths.map(([d, fill, stroke, opacity], index) =>
      <path key={index} d={d} fill={fill ?? undefined} stroke={stroke ?? undefined} opacity={opacity ?? undefined} />)}
  </svg>;
}

/** The catalogue's «X (Filled)», kept inline: a cancel action shows its icon from the first frame,
 *  without waiting for the 1.7 MB Shortcuts catalogue. */
const CANCEL: ShortcutIcon = ["X (Filled)", 1, [["M6.707 5.293l5.293 5.292l5.293 -5.292a1 1 0 0 1 1.414 1.414l-5.292 5.293l5.292 5.293a1 1 0 0 1 -1.414 1.414l-5.293 -5.292l-5.293 5.292a1 1 0 1 1 -1.414 -1.414l5.292 -5.293l-5.292 -5.293a1 1 0 0 1 1.414 -1.414"]]];

export function CancelIcon({ neutral = false }: { neutral?: boolean }) {
  return <ShortcutGlyph icon={CANCEL} className={neutral ? undefined : "cancel-glyph"} />;
}

export function PinOutline() {
  return <path d="m15 4 5 5-2 2-2-1-3 3v3l-2 2-5-5 2-2h3l3-3-1-2 2-2Zm-6 12-4 4" />;
}
