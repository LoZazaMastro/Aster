import { AnimatePresence, motion, useIsPresent, useReducedMotion } from "motion/react";
import { useEffect, useRef, useState } from "react";
import { cancelTexturePack, emulationTextureChoices, emulationTextureLibrary, installTexturePack, removeTexturePack, texturePhaseText,
  useTextureJob, type LibraryTexturePack, type TextureChoice } from "../emulator";
import { errorText, t } from "../i18n";
import { Layer, useInput } from "../input";
import { gameDownloadNotice, toast, useStore } from "../store";
import { size, speedText } from "../util";
import { ActionConfirmation } from "./ActionConfirmation";
import { AsterIcon } from "./AsterIcon";
import { AsterLoader } from "./AsterLoader";
import { backdropDismiss } from "./backdropDismiss";
import { Img } from "./Img";
import { PanelList, PanelRowAction, type PanelRow } from "./PanelList";
import "./curtain-backdrop.css";

/** The installed packs; the games that have a pack still to download; the packs there are for one of those games. */
type Page = { kind: "installed" } | { kind: "find" } | { kind: "choices"; game: LibraryTexturePack };
type Asking = { kind: "remove"; pack: LibraryTexturePack } | { kind: "download"; game: LibraryTexturePack; choice: TextureChoice };

/** Settings → Emulation → Manage texture packs: every pack installed, each removed on its own, and new ones to find.
 *  Andrea, 8 Dec: the list of what is installed, uninstalled one at a time after a dialog, and a search for new packs. */
export function EmulationTextureManager({ onClose }: { onClose: () => void }) {
  const [library, setLibrary] = useState<LibraryTexturePack[]>();
  const [issue, setIssue] = useState("");
  const [page, setPage] = useState<Page>({ kind: "installed" });
  const [returnTo, setReturnTo] = useState<string>();
  const [choices, setChoices] = useState<TextureChoice[]>();
  const [asking, setAsking] = useState<Asking>();
  const [removing, setRemoving] = useState<string>();
  const job = useTextureJob((state) => state.job);
  const games = useStore((state) => state.games);
  const reduced = useReducedMotion();
  // Closing fades the pop-up out (139); while it fades, it takes no input.
  const present = useIsPresent();

  const latest = useRef(0);
  const load = async () => {
    const request = ++latest.current;
    setIssue("");
    try {
      const rows = await emulationTextureLibrary();
      if (request === latest.current) setLibrary(rows);
    } catch (error) {
      if (request === latest.current) setIssue(errorText(error) || t("Retry"));
    }
  };
  const jobId = job?.id;
  useEffect(() => { void load(); }, [jobId]);

  const loading = !library && !issue;
  useInput(action => action === "b" ? onClose() : "silent", Layer.modal, loading && present);

  const choicesFor = page.kind === "choices" ? page.game.id : undefined;
  useEffect(() => {
    if (!choicesFor) return;
    let live = true;
    setChoices(undefined);
    void emulationTextureChoices(choicesFor).then((result) => { if (live) setChoices(result); },
      (error) => { if (live) { setChoices([]); toast(errorText(error), "warn"); } });
    return () => { live = false; };
  }, [choicesFor]);

  const go = (next: Page, from?: string) => { setReturnTo(from); setPage(next); };
  const back = () => {
    if (page.kind === "choices") go({ kind: "find" }, "game:" + page.game.id);
    else if (page.kind === "find") go({ kind: "installed" }, "find");
    else onClose();
  };

  async function remove(pack: LibraryTexturePack) {
    setAsking(undefined);
    setRemoving(pack.id);
    try {
      await removeTexturePack(pack.id);
      toast(t("Texture Pack uninstalled · {name}", { name: pack.name }), "good", "installs");
    } catch (error) { toast(errorText(error), "warn"); }
    finally { setRemoving(undefined); }
    await load();
  }
  async function download(game: LibraryTexturePack, choice: TextureChoice) {
    setAsking(undefined);
    // The download goes on by itself: the first page shows it, and so does the RS menu.
    go({ kind: "installed" }, "job");
    try {
      await installTexturePack(game.id, game.name, choice.id);
      gameDownloadNotice(game, "Texture Pack installed");
    } catch (error) { toast(errorText(error), "warn"); }
  }

  // Andrea, 9 Dec (136): each game shows its square cover, not a generic picture or folder icon.
  const cover = (pack: LibraryTexturePack, icon: "photo" | "folder") => {
    const game = games.find((item) => item.id === pack.id);
    const art = game ? [...game.art.squareCover ?? [], ...game.art.cover] : [];
    return <span className="texture-manager-cover" aria-hidden="true">
      <Img srcs={art} cacheLocalCover tilePreview lazy fallback={<AsterIcon name={icon} />} />
    </span>;
  };
  const installed = library?.filter((pack) => pack.state === "installed") ?? [];
  const own = library?.filter((pack) => pack.state === "own") ?? [];
  const available = library?.filter((pack) => pack.state === "available") ?? [];
  const running = library?.find((pack) => pack.id === job?.id);
  const percent = job && job.total > 0 ? Math.min(100, Math.floor(100 * job.received / job.total)) : undefined;
  const jobDetail = job && (job.phase !== "download" ? texturePhaseText(job.phase)
    : !job.received ? t("Waiting for data…")
    : [texturePhaseText(job.phase), percent === undefined ? "" : `${percent}%`,
      job.speed && job.speed > 0 && Number.isFinite(job.speed) ? speedText(job.speed) : ""].filter(Boolean).join(" · "));

  const installedRows: PanelRow[] = [
    ...(job ? [{
      // Its game's cover, the bar under the text where it has the room, and a button that says what it cancels.
      id: "job", label: running?.name ?? t("Texture Pack"), leading: running ? cover(running, "photo") : <AsterIcon name="download" />,
      sectionTitle: t("Downloading"),
      detail: <span className="texture-manager-job"><span>{jobDetail}</span>
        <span className="aster-row-meter" aria-hidden="true"><i style={{ width: `${job.phase === "download" ? percent ?? 0 : 100}%` }} /></span></span>,
      value: <PanelRowAction label={t("Cancel download")} />, hint: "Cancel download", run: () => { void cancelTexturePack(job.id); },
    } satisfies PanelRow] : []),
    {
      id: "find", label: t("Find new Texture Packs"), leading: <AsterIcon name="search" />,
      detail: issue ? issue
        : available.length ? t(available.length === 1 ? "1 game has a Texture Pack to download" : "{count} games have a Texture Pack to download", { count: available.length })
        : t("No other game in your library has a Texture Pack yet"),
      // It always opens: with nothing to download, its page says so instead of the row doing nothing.
      readOnly: !library, hint: "Open", run: () => { go({ kind: "find" }); void load(); },
    },
    ...(!library ? [] : installed.length || own.length ? [
      ...installed.map((pack, index): PanelRow => ({
        id: "pack:" + pack.id, label: pack.name, leading: cover(pack, "photo"), sectionTitle: index === 0 ? t("Installed Texture Packs") : undefined,
        // E27: a pack whose game left the library stays here, to keep or uninstall.
        detail: [pack.packName, pack.id.startsWith("orphan:") ? t("Its game is no longer in your library") : undefined,
          pack.active === false ? t("Texture loading is off") : undefined]
          .filter(Boolean).join(" · ") || undefined,
        value: removing === pack.id ? <AsterLoader decorative delay={0} /> : <PanelRowAction label={t("Uninstall")} />,
        disabled: !!removing || job?.id === pack.id, hint: "Uninstall", run: () => setAsking({ kind: "remove", pack }),
      })),
      ...own.map((pack, index): PanelRow => ({
        id: "own:" + pack.id, label: pack.name, leading: cover(pack, "folder"),
        sectionTitle: index === 0 ? t("Textures you added") : undefined,
        detail: t("Aster leaves them as they are"), readOnly: true,
      })),
    ] : [{ id: "none", label: t("No Texture Pack installed"), leading: <AsterIcon name="photo" />,
      detail: available.length ? t("Find one for your games just above.") : undefined, readOnly: true, sectionTitle: t("Installed Texture Packs") }]),
  ];

  const findRows: PanelRow[] = available.length ? available.map((game) => ({
    id: "game:" + game.id, label: game.name, leading: cover(game, "photo"),
    detail: (game.choices ?? 1) > 1 ? t("{count} Texture Packs", { count: game.choices ?? 1 }) : game.size ? size(game.size) : undefined,
    hint: "Open", run: () => go({ kind: "choices", game }),
  })) : [{ id: "empty", label: t("No other game in your library has a Texture Pack yet"), leading: <AsterIcon name="photo" />, readOnly: true }];

  const choiceRows: PanelRow[] = !choices ? [
    { id: "loading", label: t("Looking for Texture Packs…"), leading: <AsterIcon name="search" />, value: <AsterLoader decorative delay={200} />, readOnly: true },
  ] : !choices.length ? [
    { id: "empty", label: t("Nobody has made a Texture Pack for this game yet."), leading: <AsterIcon name="photo" />, readOnly: true },
  ] : choices.map((choice) => ({
    id: "choice:" + choice.id, label: choice.name, leading: <AsterIcon name="photo" />,
    detail: choice.installed ? `${size(choice.size)} · ${t("Installed")}` : size(choice.size),
    readOnly: choice.installed || !!job, value: choice.installed || job ? undefined : <PanelRowAction label={t("Download")} />, hint: "Download",
    run: () => page.kind === "choices" && setAsking({ kind: "download", game: page.game, choice }),
  }));

  // Andrea, 8 Dec: «che sia un pop up in stile Aster». The card and veil of «Background artwork» (curtain-backdrop),
  // with the shared rows inside; each page cross-fades in the same card, and B or a click outside goes back one page.
  const title = page.kind === "installed" ? t("Manage Texture Packs") : page.kind === "find" ? t("Find new Texture Packs") : page.game.name;
  // Andrea, 14 Dec: «Manage Texture Packs» needs no line under it; the title already says it.
  const intro = page.kind === "installed" ? undefined
    : page.kind === "find" ? t("The games in your library with a Texture Pack you have not downloaded yet.")
    : t("Packs made by fans for this game.");
  const pageKey = page.kind === "choices" ? "choices:" + page.game.id : page.kind;
  const rows: PanelRow[] = !library && issue
    ? [{ id: "retry", label: t("Retry"), detail: issue, run: () => void load() }]
    : page.kind === "installed" ? installedRows : page.kind === "find" ? findRows : choiceRows;
  const initialId = page.kind === "installed" ? returnTo ?? (job ? "job" : "find") : page.kind === "find" ? returnTo : undefined;

  return <>
    <motion.div className="curtain-backdrop-overlay texture-manager-overlay" {...backdropDismiss(back)} inert={!!asking || !present}
      initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: reduced ? .12 : .2 }}>
      <motion.section className="curtain-backdrop-popin texture-manager-popin" role="dialog" aria-modal="true" aria-label={title}
        initial={reduced ? false : { scale: .97 }} animate={{ scale: 1 }} transition={{ duration: .24, ease: [.2, .78, .26, 1] }}>
        <motion.header key={"head:" + pageKey} initial={{ opacity: 0 }} animate={{ opacity: 1 }} transition={{ duration: .2 }}>
          <h2>{title}</h2>
          {intro && <p className="curtain-backdrop-status">{intro}</p>}
        </motion.header>
        <motion.div key={pageKey} className="texture-manager-rows" initial={{ opacity: 0 }} animate={{ opacity: 1 }} transition={{ duration: .2 }}>
          {loading ? <AsterLoader variant="block" size="4.5rem" delay={0} />
            : <PanelList embedded title={title} rows={rows} themedScroll active={!asking && present} onClose={back} initialId={initialId} />}
        </motion.div>
      </motion.section>
    </motion.div>
    <AnimatePresence>
      {asking?.kind === "remove" && <ActionConfirmation key="remove" priority={Layer.modal + 1} icon="trash" danger
        title={t("Uninstall the Texture Pack for {name}?", { name: asking.pack.name })}
        description={t("The game goes back to its original textures. You can download the pack again whenever you like.")}
        confirmLabel={t("Uninstall")} showCancel initialAction="cancel" close={() => setAsking(undefined)} confirm={() => void remove(asking.pack)} />}
      {asking?.kind === "download" && <ActionConfirmation key="download" priority={Layer.modal + 1}
        title={t("Download the Texture Pack?")}
        description={t("Download size {size}. Installation needs about four times that space. You can keep using Aster.",
          { size: size(asking.choice.size) })}
        confirmLabel={t("Download")} showCancel close={() => setAsking(undefined)} confirm={() => void download(asking.game, asking.choice)} />}
    </AnimatePresence>
  </>;
}
