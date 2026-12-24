import { useEffect, useState } from "react";
import { addGameGeckoCode, cancelTexturePack, emulationTextureChoices, emulationTexturePack,
  gameHasTexturePack, gameImprovements, installTexturePack, loadTexturePack, openTextureFolder,
  removeTexturePack, saveGameImprovement, useTextureJob, type GameImprovement, type GameImprovements,
  type TextureChoice, type TexturePack } from "../emulator";
import { errorText, t } from "../i18n";
import { Layer } from "../input";
import { gameDownloadNotice, toast } from "../store";
import type { Game } from "../types";
import { size, speedText } from "../util";
import { ActionConfirmation } from "./ActionConfirmation";
import { AsterIcon } from "./AsterIcon";
import { AsterLoader } from "./AsterLoader";
import { PanelList, type PanelRow, PanelRowAction } from "./PanelList";
import { GameWorkspace } from "./GameWorkspace";
import { TextPrompt } from "./TextPrompt";

const Switch = ({ on }: { on: boolean }) => <span aria-hidden="true" className={`switch${on ? " on" : ""}`}><span /></span>;

/** Main page, the game's texture pack, and the list of the packs there are for it. B goes back one page. */
type Page = "main" | "textures" | "list" | "gecko" | "patches";
type Asking = { kind: "download"; choice?: TextureChoice } | { kind: "remove" };

/** What can make one emulated game look better: its 16:9 picture and its texture pack. */
/** `texturesOnly`: opened from the game's graphics (Andrea, E6): the Texture Pack and its list, B back to the graphics. */
export function EmulationEnhancements({ game, onClose, texturesOnly, initialTexture, initialImprovements }: {
  game: Game;
  onClose: () => void;
  texturesOnly?: boolean;
  initialTexture?: TexturePack;
  initialImprovements?: GameImprovements;
}) {
  const [improvements, setImprovements] = useState(initialImprovements);
  const [textures, setTextures] = useState(initialTexture);
  const [textureIssue, setTextureIssue] = useState("");
  const [asking, setAsking] = useState<Asking>();
  const [saving, setSaving] = useState<string>();
  const [removing, setRemoving] = useState(false);
  const [editor, setEditor] = useState<{ step: "name" } | { step: "code"; name: string }>();
  const [openPage, setPage] = useState<Page>(texturesOnly ? "textures" : "main");
  const [returnTo, setReturnTo] = useState<string>();
  const [choices, setChoices] = useState<TextureChoice[]>();
  const [choicesIssue, setChoicesIssue] = useState("");
  const job = useTextureJob((state) => state.job?.id === game.id ? state.job : undefined);
  const busyElsewhere = useTextureJob((state) => !!state.job && state.job.id !== game.id);
  // Andrea, 14 Dec: «se… non ci sono altre opzioni oltre a patch e trucchi, fammi andare direttamente sulla pagina
  // con le patch e i trucchi… Nel caso in cui ci fossero più opzioni disponibili, allora sì che ha senso come menu
  // intermedio». With one thing to open, the list of one row is skipped and B leaves from that page.
  const preview = improvements?.patchPreview ?? [];
  const sections = [
    improvements && (improvements.gecko.length || improvements.addGecko) ? "gecko" : undefined,
    (improvements?.patches.length || preview.length) ? "patches" : undefined,
    improvements?.edenStatus ? "main" : undefined,
    gameHasTexturePack(textures) || job ? "textures" : undefined,
  ].filter((entry): entry is Page => !!entry);
  const only = !texturesOnly && improvements && (textures || textureIssue) && sections.length === 1 && sections[0] !== "main"
    ? sections[0] : undefined;
  const page: Page = openPage === "main" && only ? only : openPage;

  useEffect(() => {
    let live = true;
    if (!texturesOnly && !initialImprovements) void gameImprovements(game.id)
      .then((result) => { if (live) setImprovements(result); }, () => {});
    if (!initialTexture) void emulationTexturePack(game.id)
      .then((result) => { if (live) setTextures(result); }, (error) => { if (live) setTextureIssue(errorText(error)); });
    return () => { live = false; };
  }, [game.id, initialImprovements, initialTexture, texturesOnly]);

  useEffect(() => {
    if (page !== "list") return;
    let live = true;
    setChoices(undefined);
    setChoicesIssue("");
    void emulationTextureChoices(game.id).then((result) => { if (live) setChoices(result); })
      .catch((error) => { if (live) { setChoices([]); setChoicesIssue(errorText(error)); } });
    return () => { live = false; };
  }, [page, game.id]);

  const go = (next: Page, from?: string) => { setReturnTo(from); setPage(next); };
  const back = () => {
    if (page === "list") go("textures", "find");
    else if (page === "textures" && !texturesOnly && !only) go("main", "textures");
    else if ((page === "gecko" || page === "patches") && !only) go("main", page);
    else onClose();
  };

  async function toggleImprovement(row: GameImprovement) {
    if (saving) return;
    setSaving(row.id);
    // Andrea, 14 Dec: «quando si attivano o disattivano dei toggle tutta l'interfaccia scompare e appare. Solo le
    // scritte». Every row was switched off while one was being saved, so all the text dimmed and came back. Now
    // the switch moves at once and the rows stay as they are; a second press while saving is ignored above.
    const flip = (entry: GameImprovement) => entry.id === row.id ? { ...entry, enabled: !row.enabled } : entry;
    setImprovements((current) => current && { ...current, gecko: current.gecko.map(flip), patches: current.patches.map(flip) });
    try {
      await saveGameImprovement(game.id, row.id, !row.enabled);
      setImprovements(await gameImprovements(game.id));
    } catch (error) {
      toast(errorText(error), "warn");
      void gameImprovements(game.id).then(setImprovements, () => {});
    }
    finally { setSaving(undefined); }
  }
  async function addGecko(name: string, code: string) {
    if (saving) return;
    setEditor(undefined);
    setSaving("add-gecko");
    try {
      await addGameGeckoCode(game.id, name, code);
      setImprovements(await gameImprovements(game.id));
    } catch (error) { toast(errorText(error), "warn"); }
    finally { setSaving(undefined); }
  }
  async function download(choice?: TextureChoice) {
    setAsking(undefined);
    setTextureIssue("");
    // The download runs on its own; the texture page shows how it goes.
    if (page === "list") go("textures", "status");
    try {
      setTextures(await installTexturePack(game.id, game.name, choice?.id));
      gameDownloadNotice(game, "Texture Pack installed");
    } catch (error) { setTextureIssue(errorText(error)); }
  }
  // Andrea, 18 Dec: «se faccio remove texture pack da un gioco non succede niente». The pack was removed (log and
  // disk), but deleting thousands of files takes seconds with no sign on the page and no word at the end. Now the
  // row waits with the loader and a notice says when the pack is gone, as in the Texture Pack manager.
  async function remove() {
    setAsking(undefined);
    setTextureIssue("");
    setRemoving(true);
    const name = textures?.name ?? t("Texture Pack");
    try {
      setTextures(await removeTexturePack(game.id));
      toast(t("Texture Pack uninstalled · {name}", { name }), "good", "installs");
    } catch (error) { setTextureIssue(errorText(error)); }
    finally { setRemoving(false); }
  }
  async function switchOn() {
    setTextureIssue("");
    try {
      const next = await loadTexturePack(game.id);
      setTextures(next);
      if (next.active === false) toast(t("The emulator's settings could not be changed. Start the game once, then try again."), "warn");
    } catch (error) { setTextureIssue(errorText(error)); }
  }
  async function openFolder() {
    try { await openTextureFolder(game.id); }
    catch (error) { toast(errorText(error), "warn"); }
  }

  const percent = job && job.total > 0 ? Math.min(100, Math.floor(100 * job.received / job.total)) : undefined;
  const installed = textures?.state === "installed";
  const searchable = !!textures && (textures.state === "available" || textures.state === "installed" || textures.state === "none");
  const stateText = !textures ? undefined
    : textures.state === "installed" && textures.active === false ? t("Installed. Texture loading is off.")
    : textures.state === "installed" ? t("Installed. The game uses it from its next start.")
    : textures.state === "available" ? t("There is a Texture Pack for this game. Find it in the list.")
    : textures.state === "own" ? t("This game already has textures you added. Aster leaves them as they are.")
    : textures.state === "none" ? t("Nobody has made a Texture Pack for this game yet.")
    : textures.state === "unidentified" ? t("This game's code could not be read from its file, so its pack cannot be told from another's.")
    : t("Texture downloads are unavailable for this emulator configuration.");
  const jobText = job && (job.phase === "verify" ? t("Checking the downloaded file")
    : job.phase === "extract" ? t("Putting the textures in place")
    : !job.received ? t("Waiting for data…")
    : [percent === undefined ? t("Downloading") : t("Downloading · {percent}%", { percent }),
      job.speed && job.speed > 0 && Number.isFinite(job.speed) ? speedText(job.speed) : undefined].filter(Boolean).join(" · "));

  // Main page: the pack's name stands on the right of its row, as Andrea asked; the row opens the pack's page.
  const mainRows: PanelRow[] = [
    ...(improvements && (improvements.gecko.length || improvements.addGecko) ? [{
      id: "gecko", label: t("Gecko codes"), leading: <AsterIcon name="settings" />,
      detail: t("Choose which Dolphin codes to apply the next time you start this game."),
      hint: "Open", run: () => go("gecko"),
    }] : []),
    ...(improvements?.patches.length || preview.length ? [{
      id: "patches", label: t("Patches and cheats"), leading: <AsterIcon name="layoutWide" />,
      detail: preview.length ? t("Preview") : t("Choose which patches to apply the next time you start this game."),
      hint: "Open", run: () => go("patches"),
    }] : []),
    ...(improvements?.edenStatus ? [{
      id: "eden-status", label: t("Patches and cheats"), leading: <AsterIcon name="layoutWide" />,
      detail: t(improvements.edenStatus === "needsLaunch"
        ? "Launch the game from Aster and close it once so Aster can identify its version."
        : "Aster could not check for patches. Close this menu and try again."),
      readOnly: true,
    }] : []),
    ...(gameHasTexturePack(textures) || job ? [{
      id: "textures", label: t("Texture Pack"), leading: <AsterIcon name="photo" />,
      detail: jobText ?? (textureIssue || (installed ? undefined : stateText)),
      meter: job ? (job.phase === "download" ? percent : 100) : undefined,
      value: !textures && !textureIssue ? <AsterLoader decorative delay={200} /> : installed ? textures?.name ?? t("Installed") : undefined,
      readOnly: !textures && !textureIssue, hint: "Open", run: () => go("textures"),
    }] : []),
  ];

  const codeRows: PanelRow[] = (page === "gecko" ? improvements?.gecko : improvements?.patches ?? [])?.map((row): PanelRow => ({
    id: row.id, label: row.id === "flycast:widescreen" ? t("Widescreen Patch") : row.name, leading: <AsterIcon name="settings" />, checked: row.enabled,
    // Andrea, 14 Dec: «togli quell'avviso per le patch widescreen di Flycast»: it is a visual patch, and he
    // unlocked an achievement with it on. The row says nothing about RetroAchievements.
    detail: row.id === "flycast:widescreen" ? undefined
      : row.retroAchievements === "compatible" ? t("Compatible with RetroAchievements")
      : row.retroAchievements === "incompatible" ? t("Not compatible with RetroAchievements Hardcore")
      : undefined,
    value: <Switch on={row.enabled} />, hint: "Change", run: () => void toggleImprovement(row),
  })) ?? [];
  if (page === "patches" && preview.length) {
    codeRows.push({
      id: "preview", label: t("Preview"), leading: <AsterIcon name="layoutWide" />, readOnly: true,
      detail: t("Launch the game from Aster and close it once so Aster can identify its version."),
    });
    preview.forEach((name, index) => codeRows.push({
      id: "preview-" + index, label: name, readOnly: true,
    }));
  }
  if (page === "gecko" && improvements?.addGecko) codeRows.push({
    id: "add-gecko", label: t("Add a Gecko code"), leading: <AsterIcon name="addGame" />,
    detail: t("Enter a name and a code. Aster saves it switched off."),
    hint: "Open", run: () => { if (!saving) setEditor({ step: "name" }); },
  });

  // The pack's page: what is installed, where it is, and what can be done with it.
  const textureRows: PanelRow[] = [
    {
      id: "status", label: installed ? textures?.name ?? t("Texture Pack") : textures?.state === "own" ? t("Your own textures") : t("No Texture Pack installed"),
      leading: <AsterIcon name="photo" />, detail: jobText ?? (textureIssue || stateText),
      meter: job ? (job.phase === "download" ? percent : 100) : undefined,
      ...(job ? { value: <PanelRowAction label={t("Cancel")} />, hint: "Cancel", run: () => { void cancelTexturePack(game.id); } }
        : removing ? { value: <AsterLoader decorative delay={0} />, readOnly: true }
        : installed && textures?.active === false ? { value: <PanelRowAction label={t("Turn on")} />, hint: "Turn on", run: () => void switchOn() }
        : { readOnly: true }),
    },
    ...(installed || textures?.state === "own" ? [{
      id: "folder", label: t("Open in File Explorer"), leading: <AsterIcon name="folder" />,
      detail: t("The folder where the emulator reads this game's textures."), hint: "Open", run: () => void openFolder(),
    } satisfies PanelRow] : []),
    ...(installed ? [{
      id: "remove", label: t("Remove the Texture Pack"), leading: <AsterIcon name="trash" />, disabled: !!job || removing,
      detail: t("The game goes back to its original textures."), hint: "Remove", run: () => setAsking({ kind: "remove" }),
    } satisfies PanelRow] : []),
    ...(searchable ? [{
      id: "find", label: t("Find a Texture Pack"), leading: <AsterIcon name="search" />, disabled: !!job || busyElsewhere || removing,
      detail: busyElsewhere ? t("Another Texture Pack is being installed") : t("Packs made by fans for this game."),
      hint: "Open", run: () => go("list"),
    } satisfies PanelRow] : []),
  ];

  // The list: every pack there is for the game, the one installed marked.
  const listRows: PanelRow[] = !choices ? [
    { id: "loading", label: t("Looking for Texture Packs…"), leading: <AsterIcon name="search" />, value: <AsterLoader decorative delay={200} />, readOnly: true },
  ] : !choices.length ? [
    { id: "empty", label: choicesIssue || t("Nobody has made a Texture Pack for this game yet."), leading: <AsterIcon name="photo" />, readOnly: true },
  ] : choices.map((choice) => ({
    id: "choice:" + choice.id, label: choice.name, leading: <AsterIcon name="photo" />,
    detail: choice.installed ? `${size(choice.size)} · ${t("Installed")}` : size(choice.size),
    readOnly: choice.installed || !!job, value: choice.installed ? undefined : <PanelRowAction label={t("Download")} />,
    hint: "Download", run: () => setAsking({ kind: "download", choice }),
  }));

  const chosen = asking?.kind === "download" ? asking.choice : undefined;
  const chosenSize = size(chosen?.size ?? textures?.size ?? 0);
  const title = page === "main" ? t("Enhancements")
    : page === "gecko" ? t("Gecko codes")
    : page === "patches" ? t("Patches and cheats")
    : page === "list" ? t("Texture Packs for this game")
    : texturesOnly ? t("Texture Pack") + " · " + game.name : t("Texture Pack");
  const rows = page === "main" ? mainRows : page === "textures" ? textureRows : page === "list" ? listRows : codeRows;
  // Only reset the list and its scroll position. Keep the opaque canvas and cover mounted on A and B.
  const panel = <PanelList key={page} embedded={!texturesOnly} title={title} rows={rows}
    active={!asking && !editor} themedScroll onClose={back} initialId={returnTo} />;

  return <>
    {texturesOnly ? panel : <GameWorkspace game={game} title={title} entryKey={null}>{panel}</GameWorkspace>}
    {editor?.step === "name" && <TextPrompt key="gecko-name" title={t("Gecko code name")} hint="" initial="" maxLength={120}
      onDone={(name) => setEditor(name ? { step: "code", name } : undefined)} />}
    {editor?.step === "code" && <TextPrompt key="gecko-code" title={t("Gecko code")} initial=""
      hint={t("Enter pairs of eight hexadecimal digits, one pair per line or separated by commas.")}
      maxLength={8192} multiline onDone={(code) => {
        if (code) void addGecko(editor.name, code);
        else setEditor(undefined);
      }} />}
    {asking?.kind === "download" && <ActionConfirmation priority={Layer.modal + 1}
      title={installed ? t("Replace the Texture Pack?") : t("Download the Texture Pack?")}
      description={installed
        ? t("Downloading a new Texture Pack replaces the installed one ({name}). Download size {size}. The old pack is removed once the new one is ready.",
          { name: textures?.name ?? t("Texture Pack"), size: chosenSize })
        : t("Download size {size}. Installation needs about four times that space. You can keep using Aster.", { size: chosenSize })}
      confirmLabel={t("Download")} showCancel initialAction={installed ? "cancel" : undefined}
      close={() => setAsking(undefined)} confirm={() => void download(chosen)} />}
    {asking?.kind === "remove" && <ActionConfirmation priority={Layer.modal + 1} title={t("Remove the Texture Pack?")} icon="trash" danger
      description={t("The game goes back to its original textures. You can download the pack again whenever you like.")}
      confirmLabel={t("Remove")} showCancel initialAction="cancel" close={() => setAsking(undefined)} confirm={() => void remove()} />}
  </>;
}
