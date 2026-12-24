import { motion, useIsPresent, useReducedMotion } from "motion/react";
import { useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { byEmulatorLabel, emulatorProfileLabel } from "../emulatorLabel";
import { ease, screenEntryDuration } from "../motion";
import type { SavedEmulatorProfile } from "../emulator";
import { useScrollFocus } from "../hooks";
import { t } from "../i18n";
import { Layer, useInput } from "../input";
import { EmulatorMark } from "./EmulatorMark";
import { useHints } from "./Hints";
import { PanelRowButton } from "./PanelList";
import { SetupScroll } from "./SetupScroll";

export function EmulationPersonalize({ profiles: given, present: windowPresent, close, configure, renderEditor }: {
  profiles: SavedEmulatorProfile[];
  present: boolean;
  close: () => void;
  configure: () => void;
  renderEditor: (id: string, active: boolean, activate: () => void, back: () => void) => ReactNode;
}) {
  // Leaves with a fade over the graphics window (request 130): no input while it fades out.
  const profiles = useMemo(() => [...given].sort(byEmulatorLabel), [given]);
  const ownPresent = useIsPresent();
  const reduced = useReducedMotion();
  const present = windowPresent && ownPresent;
  const [selectedId, select] = useState(profiles[0]?.id);
  const [editing, setEditing] = useState(false);
  const viewport = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLElement>(null);
  const index = Math.max(0, profiles.findIndex(profile => profile.id === selectedId));
  const selected = profiles[index];
  const editorActive = !!selected && editing;
  const priority = Layer.modal + 1;
  const rowId = selected?.id ?? "configure";
  useScrollFocus(viewport, rowId, { enabled: present && !editorActive });

  useLayoutEffect(() => {
    if (present && !editorActive) list.current?.querySelector<HTMLElement>("button.is-focused")?.focus({ preventScroll: true });
  }, [editorActive, present, rowId]);

  function openEditor() {
    if (selected) setEditing(true);
    else configure();
  }

  useInput((action, repeat) => {
    if (action === "b" && !repeat) return close();
    if ((action === "a" || action === "right") && !repeat) return openEditor();
    if (action === "up" || action === "down") {
      const next = profiles[index + (action === "up" ? -1 : 1)];
      return next ? select(next.id) : "edge";
    }
    return "silent";
  }, priority, present && !editorActive);
  useHints([["a", "Select"], ["b", "Back"]], priority, present && !editorActive);

  return <motion.section className="aster-modal emulation-personalize" role="dialog" aria-modal="true" aria-label={t("Customize")}
    inert={!present} data-emulation-customize
    initial={false} exit={{ opacity: 0 }} transition={{ duration: reduced ? 0 : screenEntryDuration, ease }}>
    <header className="aster-panel-heading"><h1>{t("Customize")}</h1></header>
    <div className="emulation-personalize-columns">
      <nav className="emulation-personalize-profiles" aria-label={t("Emulators")} ref={list}>
        <SetupScroll viewportRef={viewport} label={t("Emulators")} frameClassName="is-panel-list" className="aster-list">
          {profiles.map(profile => <PanelRowButton key={profile.id} row={{ label: emulatorProfileLabel(profile) }}
            leading={<EmulatorMark preset={profile.preset} />} focused={!editorActive && selected.id === profile.id}
            data-panel-row={profile.id} data-emulation-custom-profile={profile.id}
            aria-current={selected.id === profile.id || undefined}
            onFocus={() => { select(profile.id); setEditing(false); }}
            onClick={() => { select(profile.id); setEditing(true); }} />)}
          {!selected && <PanelRowButton row={{ label: t("Set up an emulator") }} focused data-panel-row="configure" onClick={configure} />}
        </SetupScroll>
      </nav>
      {selected && renderEditor(selected.id, editorActive, () => setEditing(true), () => setEditing(false))}
    </div>
  </motion.section>;
}
