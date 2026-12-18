// Andrea, 14 Dec: Settings → Stremio → «Manage sections», made like «Manage tabs» (TabManager): the same
// pop-up, rows and switches, X to move a row and A to confirm. The sections are the rows Stremio's Home has
// right now; they have no icon to change.
import { useReducedMotion } from "motion/react";
import { useLayoutEffect, useRef, useState } from "react";
import { patchAster } from "../aster";
import { arrangeCinemaSections, useCinemaSections } from "../cinemaSections";
import { t } from "../i18n";
import { Layer, useInput } from "../input";
import { toast, useStore } from "../store";
import type { Hint, PanelRow } from "../ui";
import { SettingsPopup } from "./SettingsPopup";

export function CinemaSectionManager({ onClose }: { onClose: () => void }) {
  const prefs = useStore((s) => s.settings?.aster);
  const known = useCinemaSections();
  const hidden = prefs?.cinemaHiddenSections ?? [];
  const all = arrangeCinemaSections(known, ({ id }) => id, prefs?.cinemaSectionOrder, hidden, true);
  const [focus, setFocus] = useState<string | null>(null);
  const [draft, setDraft] = useState<string[] | null>(null);
  const [moving, setMoving] = useState<string | null>(null);
  const save = (patch: Parameters<typeof patchAster>[0]) => { void patchAster(patch).catch(() => toast(t("Could not save settings"), "warn")); };
  const toggle = (id: string) => {
    const shown = all.filter((section) => !hidden.includes(section.id));
    if (shown.length === 1 && shown[0].id === id) return toast(t("Keep at least one section visible"), "warn");
    save({ cinemaHiddenSections: hidden.includes(id) ? hidden.filter((entry) => entry !== id) : [...hidden, id] });
  };
  const shownItems = draft ? draft.flatMap((id) => all.filter((section) => section.id === id)) : all;
  const current = all.find((section) => section.id === (moving ?? focus)) ?? all[0];
  // A moved section slides to its new place, and the one it swaps with slides the other way.
  const reduced = useReducedMotion();
  const drawn = useRef<Map<string, number> | null>(null);
  const rowBoxes = () => new Map(Array.from(document.querySelectorAll<HTMLElement>(".settings-popup [data-guide-target^='row-']"),
    (row) => [row.dataset.guideTarget!, row.getBoundingClientRect().top]));
  useLayoutEffect(() => {
    const before = drawn.current;
    drawn.current = null;
    if (!before || reduced) return;
    for (const row of document.querySelectorAll<HTMLElement>(".settings-popup [data-guide-target^='row-']")) {
      const top = row.getBoundingClientRect().top;
      const shift = (before.get(row.dataset.guideTarget!) ?? top) - top;
      if (shift) row.animate([{ transform: `translateY(${shift}px)` }, { transform: "none" }], { duration: 200, easing: "cubic-bezier(.2, .8, .2, 1)" });
    }
  }, [draft]);
  const confirm = (keep: boolean) => {
    if (keep && draft) save({ cinemaSectionOrder: draft });
    if (moving) setFocus(moving);
    setDraft(null);
    setMoving(null);
  };
  useInput((action, repeat) => {
    if (draft) {
      // Andrea, 14 Dec: «se premo A o B mentre sto spostando non succede un cazzo»: A fell into the
      // "silent" below before reaching the row, and X, which started the move, did too. Both keep the new place.
      if (action === "a" || action === "x") return repeat ? "silent" : confirm(true);
      if (action === "b") return confirm(false);
      if (action === "up" || action === "down") {
        const at = draft.indexOf(moving!);
        const to = at + (action === "up" ? -1 : 1);
        if (to < 0 || to >= draft.length) return "edge";
        const next = draft.slice();
        [next[at], next[to]] = [next[to], next[at]];
        drawn.current = rowBoxes();
        setDraft(next);
        return;
      }
      return "silent";
    }
    if (action === "x" && current && all.length > 1) {
      setDraft(all.map(({ id }) => id));
      setMoving(current.id);
      return;
    }
    return false;
  }, Layer.modal + 1, all.length > 0);
  const rows: PanelRow[] = all.length ? shownItems.map((section) => {
    const visible = !hidden.includes(section.id);
    return {
      id: section.id, label: section.label,
      value: <span className={`switch${visible ? " on" : ""}`} aria-hidden="true"><span /></span>,
      checked: draft ? undefined : visible, pressed: moving === section.id || undefined,
      hint: draft ? "Confirm" : visible ? "Hide section" : "Show section",
      run: () => draft ? confirm(true) : toggle(section.id),
    };
  }) : [{ id: "none", label: t("Open Stremio once to see its sections here"), readOnly: true }];
  const hints: Hint[] = draft ? [["dpad", "Move"]] : all.length > 1 ? [["x", "Reorder sections"]] : [];
  return <SettingsPopup label={t("Manage sections")} heading={t("Manage sections")} rows={rows} extraHints={hints}
    listKey="overview" initialId={moving ?? focus ?? undefined}
    onFocusRow={draft ? undefined : setFocus} onClose={onClose} />;
}