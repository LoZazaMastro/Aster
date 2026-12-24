import { useEffect, useState } from "react";
import { emulatedGameSettings, folderOf, saveEmulatedGameSettings, type SavedEmulatedGame, type SavedEmulatorProfile } from "../emulator";
import { errorText, t } from "../i18n";
import { toast, useStore } from "../store";
import { byEmulatorLabel, emulatorProfileLabel } from "../emulatorLabel";
import type { Game } from "../types";
import { FolderPicker } from "./FolderPicker";
import { PanelList, type PanelRow, PanelRowAction } from "./PanelList";
import { TextPrompt } from "./TextPrompt";
import { AsterLoader } from "./AsterLoader";
import { AsterIcon } from "./AsterIcon";

const emptyProfiles: SavedEmulatorProfile[] = [];

export function EmulatedGameSettings({ game, onClose, onboarding = false, onGraphics, covered = false }: {
  game: Game; onClose: () => void; onboarding?: boolean;
  /** Opens this game's graphics, where the screen is shown from the game's menu. */
  onGraphics?: () => void; covered?: boolean;
}) {
  const profiles = useStore((state) => state.settings?.aster?.emulatorProfiles ?? emptyProfiles);
  const [original, setOriginal] = useState<SavedEmulatedGame>();
  const [draft, setDraft] = useState<SavedEmulatedGame>();
  const [popin, setPopin] = useState<"title" | "rom" | "profile" | "disc" | null>(null);
  const [pending, setPending] = useState(false);
  const [issue, setIssue] = useState("");

  useEffect(() => {
    let live = true;
    void emulatedGameSettings(game.id).then((result) => {
      if (!live) return;
      setOriginal(result);
      setDraft(result);
    }).catch((error) => { if (live) setIssue(errorText(error)); });
    return () => { live = false; };
  }, [game.id]);

  const change = (patch: Partial<SavedEmulatedGame>) => {
    setDraft((previous) => previous && { ...previous, ...patch });
    setPopin(null);
    setIssue("");
  };
  const profile = profiles.find((entry) => entry.id === draft?.profileId);
  const discs = draft?.discs ?? [];
  const disc = discs.find((item) => item.path === draft?.romPath);
  const dirty = draft && original && (draft.title !== original.title || draft.romPath !== original.romPath || draft.profileId !== original.profileId);

  async function save() {
    if (!draft?.profileId || pending || !dirty) return;
    setPending(true);
    setIssue("");
    try {
      const games = await saveEmulatedGameSettings(game.id, draft);
      useStore.setState({ games });
      toast(t("Settings saved"), "good");
      onClose();
    } catch (error) { setIssue(errorText(error)); }
    finally { setPending(false); }
  }
  const rows: PanelRow[] = draft ? [
    ...(onGraphics ? [{ id: "graphics", label: t("Game graphics"), leading: <AsterIcon name="graphicsCard" />,
      detail: t("Resolution, 16:9 and the old-TV look, for this game alone"), disabled: pending, run: onGraphics }] : []),
    { id: "title", label: t("Game title"), value: draft.title, disabled: pending, run: () => setPopin("title") },
    { id: "profile", label: t("Emulator profile"), value: profile ? emulatorProfileLabel(profile) : t("Choose an emulator profile"),
      disabled: pending || profiles.length === 0, run: () => setPopin("profile") },
    ...(disc ? [{ id: "disc", label: t("Starting disc"), value: t("Disc {n}", { n: disc.number }),
      disabled: pending, run: () => setPopin("disc") }] : []),
    { id: "rom", label: t("ROM file"), detail: draft.romPath, value: <PanelRowAction label={t("Browse")} />, disabled: pending, run: () => setPopin("rom") },
    { id: "save", label: t("Save changes"), disabled: pending || !dirty || !profile || !draft.title.trim(), run: () => void save() },
  ] : [];
  const title = t("Emulation settings");

  return <>
    <PanelList game={game} title={title} rows={rows} active={!popin && !pending && !covered} themedScroll onClose={() => { if (!pending) onClose(); }}>
      {(issue || !draft || pending || !profiles.length) && <p role={issue ? "alert" : "status"} className="aster-panel-heading" aria-label={!issue && !pending && !draft ? t("Loading…") : undefined}>
        {issue || (pending ? t("Saving…") : !draft ? <AsterLoader decorative delay={200} /> : t("Add an emulator profile in Emulation"))}
      </p>}
    </PanelList>
    {popin === "title" && draft && <TextPrompt title={t("Game title")} initial={draft.title} hint=""
      maxLength={180} presentation={onboarding ? "onboarding" : undefined}
      onDone={(value) => value === null ? setPopin(null) : change({ title: value.trim() })} />}
    {popin === "rom" && draft && <FolderPicker mode="file" cancelDirect title={t("Choose a local ROM file")}
      initial={folderOf(draft.romPath)} onDone={(path) => path ? change({ romPath: path }) : setPopin(null)} />}
    {popin === "disc" && <PanelList title={t("Starting disc")} themedScroll onClose={() => setPopin(null)}
      initialId={disc?.path} rows={discs.map((item) => ({
        id: item.path, label: t("Disc {n}", { n: item.number }), value: item.path === disc?.path ? t("Selected") : undefined,
        run: () => change({ romPath: item.path }),
      }))} />}
    {popin === "profile" && <PanelList title={t("Choose an emulator profile")} themedScroll onClose={() => setPopin(null)}
      initialId={draft?.profileId ?? undefined} rows={[...profiles].sort(byEmulatorLabel).map((entry) => ({
        id: entry.id, label: emulatorProfileLabel(entry),
        detail: entry.extensions.join(", "), value: entry.id === draft?.profileId ? t("Selected") : undefined,
        run: () => change({ profileId: entry.id }),
      }))} />}
  </>;
}
