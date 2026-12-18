import { AnimatePresence } from "motion/react";
import { useEffect, useRef, useState } from "react";
import { patchAster } from "../aster";
import { cancelTexturePack, emulationTextureLibrary, installTexturePack, useTextureJob, type LibraryTexturePack } from "../emulator";
import { errorText, t } from "../i18n";
import { Layer } from "../input";
import { gameDownloadNotice, toast, useStore } from "../store";
import { size } from "../util";
import { ActionConfirmation } from "./ActionConfirmation";
import { AsterIcon } from "./AsterIcon";
import { AsterLoader } from "./AsterLoader";
import { DEFAULT_EMULATION_GRAPHICS } from "./EmulationGraphicsControls";
import { PanelList, type PanelRow, PanelRowAction } from "./PanelList";
import { SettingsContext } from "./SettingsContext";

/** Settings → Emulation → Enhancements: 16:9 for every game, and the HD textures of the whole library. */
export function EmulationEnhancementsSettings({ onClose }: { onClose: () => void }) {
  const emulation = useStore((state) => state.settings?.aster?.emulation);
  const widescreen = emulation?.widescreen ?? DEFAULT_EMULATION_GRAPHICS.widescreen;
  const [library, setLibrary] = useState<LibraryTexturePack[]>();
  const [issue, setIssue] = useState("");
  const [asking, setAsking] = useState<LibraryTexturePack[]>();
  const [saving, setSaving] = useState(false);
  const stopped = useRef(false);
  const job = useTextureJob((state) => state.job);

  const load = () => emulationTextureLibrary().then(setLibrary, (error) => { setLibrary([]); setIssue(errorText(error)); });
  useEffect(() => { void load(); }, []);

  async function toggleWidescreen() {
    if (saving) return;
    setSaving(true);
    try {
      const current = useStore.getState().settings?.aster?.emulation;
      await patchAster({ emulation: { ...DEFAULT_EMULATION_GRAPHICS, roots: [], ...current, widescreen: !widescreen } });
    } catch (error) { toast(errorText(error), "warn"); }
    finally { setSaving(false); }
  }
  // One pack after the other: each is large, and archive.org serves one download well.
  async function download(packs: LibraryTexturePack[]) {
    setAsking(undefined);
    setIssue("");
    stopped.current = false;
    let installed = 0;
    for (const pack of packs) {
      if (stopped.current) break;
      try {
        await installTexturePack(pack.id, pack.name);
        installed += 1;
      } catch (error) {
        setIssue(errorText(error));
        break;
      }
    }
    if (installed === 1) gameDownloadNotice(packs[0], "Texture Pack installed");
    else if (installed > 1) toast(t("HD textures installed for {count} games", { count: installed }), "good", "installs");
    await load();
  }

  const available = library?.filter((pack) => pack.state === "available") ?? [];
  const total = available.reduce((sum, pack) => sum + (pack.size ?? 0), 0);
  const running = library?.find((pack) => pack.id === job?.id);
  const percent = job && job.total > 0 ? Math.round(job.received / job.total * 100) : 0;
  const rows: PanelRow[] = [
    { id: "emulation-enhancements-widescreen", label: t("16:9 picture for every game"), leading: <AsterIcon name="layoutWide" />,
      checked: widescreen, disabled: saving, hint: "Change", run: () => void toggleWidescreen(),
      value: <span aria-hidden="true" className={`switch${widescreen ? " on" : ""}`}><span /></span> },
    job ? {
      id: "emulation-enhancements-textures", label: t("HD textures"), leading: <AsterIcon name="download" />, hint: "Cancel",
      detail: `${running?.name ?? ""}${running ? " · " : ""}${job.phase === "download" ? t("Downloading · {percent}%", { percent })
        : job.phase === "verify" ? t("Checking the downloaded file") : t("Putting the textures in place")}`,
      meter: job.phase === "download" ? percent : 100, value: <PanelRowAction label={t("Cancel")} />,
      run: () => { stopped.current = true; void cancelTexturePack(job.id); },
    } : !library ? {
      id: "emulation-enhancements-textures", label: t("HD textures"), leading: <AsterIcon name="download" />,
      value: <AsterLoader decorative delay={200} />, readOnly: true,
    } : {
      id: "emulation-enhancements-textures", label: t("Download every HD Texture Pack"), leading: <AsterIcon name="download" />,
      detail: available.length ? t("{count} games · {size}", { count: available.length, size: size(total) })
        : library.length ? t("Every pack there is for your games is installed") : t("No pack was found for the games in your library"),
      readOnly: !available.length, value: available.length ? <PanelRowAction label={t("Download")} /> : undefined, hint: "Download", run: () => setAsking(available),
    },
    ...(library ?? []).map((pack, index): PanelRow => ({
      id: "pack:" + pack.id, label: pack.name, leading: <AsterIcon name="photo" />, sectionTitle: index === 0 ? t("Your games") : undefined,
      detail: pack.state === "installed" && pack.active === false ? t("Installed. Texture loading is off.")
        : pack.state === "installed" ? t("Installed") : pack.state === "own" ? t("Textures you added") : pack.size ? size(pack.size) : undefined,
      readOnly: pack.state !== "available" || !!job, value: pack.state === "available" && !job ? <PanelRowAction label={t("Download")} /> : undefined,
      hint: "Download", run: () => setAsking([pack]),
    })),
  ];
  const asked = asking?.reduce((sum, pack) => sum + (pack.size ?? 0), 0) ?? 0;

  return <>
    <PanelList title={t("Enhancements")} settingsRows canonical themedScroll active={!asking} onClose={onClose} rows={rows}
      initialId="emulation-enhancements-widescreen"
      context={(row) => <SettingsContext item={{ id: row.id.startsWith("pack:") ? "emulation-enhancements-game" : row.id, label: row.label }} />}>
      {issue && <p className="emulator-status is-error" role="alert">{issue}</p>}
    </PanelList>
    <AnimatePresence>{asking && <ActionConfirmation key="download" priority={Layer.modal + 1} title={t("Download the HD textures?")}
      description={t("Download size {size}. Installation needs about four times that space. You can keep using Aster.", { size: size(asked) })}
      confirmLabel={t("Download")} showCancel close={() => setAsking(undefined)} confirm={() => void download(asking)} />}</AnimatePresence>
  </>;
}
