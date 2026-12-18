import type { Action } from "../input";

/** Vertical fields, up to two columns of helper actions, an optional removal row and Continue. */
export function credentialNavigation(
  action: Action, position: number, first: number, last: number, remembered: number, splitRemoval: boolean,
): number | "edge" | "silent" {
  const end = splitRemoval ? Math.min(last, first + 2) : last;
  const inHelpers = position >= first && position < end;
  const helper = Math.min(end - 1, remembered);
  if (action === "up") {
    if (position === 0) return "edge";
    if (position === last && end < last) return end;
    if (position >= end) return helper;
    return inHelpers ? first - 1 : position - 1;
  }
  if (action === "down") {
    if (position === last) return "edge";
    if (inHelpers) return end;
    if (position === end) return last;
    return position === first - 1 ? helper : position + 1;
  }
  if (action === "left" || action === "right") {
    const neighbor = position + (action === "left" ? -1 : 1);
    return inHelpers && neighbor >= first && neighbor < end ? neighbor : "edge";
  }
  return "silent";
}
