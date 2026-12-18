import { AnimatePresence, motion, useIsPresent, useReducedMotion } from "motion/react";
import { useEffect, useRef, useState, type CSSProperties } from "react";
import { createPortal } from "react-dom";
import { api } from "../api";
import { useInterfaceAccent } from "../artworkAccent";
import { applyGameFolder, gameAssociation, listLinkedGameFolders, prepareLinkedGameArt, previewGameFolder, setGameAssociation, setLinkedGameExecutable, unlinkGameFolder,
  type FolderPreviewGame, type FolderScanIssue, type GameAssociation, type GameFolderPreview, type LinkedGameFolder } from "../asterApi";
import { useScrollFocus } from "../hooks";
import { findFolderGameAssociation } from "../folderGameAssociation";
import { searchAssociationOptions } from "../gameAssociationSources";
import { folderScanWarning } from "../folderScanStatus";
import { errorText, t } from "../i18n";
import { Layer, useInput } from "../input";
import { replaceAssociatedGames, toast, useStore } from "../store";
import type { Game } from "../types";
import { AccountCard } from "./AccountCard";
import { AsterIcon } from "./AsterIcon";
import { AsterLoader } from "./AsterLoader";
import { CoverPlaceholder } from "./Cover";
import { FolderIcon, FolderPicker, useEmbeddedFolderPickerOpen, useEmbeddedFolderStage } from "./FolderPicker";
import { GameAssociationPicker } from "./GameAssociationPicker";
import { useHints, type Hint } from "./Hints";
import { Img } from "./Img";
import { PanelList } from "./PanelList";
import { SetupAction } from "./SetupAction";
import { SetupGuide, type GuideSlot } from "./SetupGuide";
import { FolderScene } from "./asterScenes/FolderScene";
import { guideLines } from "./setupGuideLines";
import { SetupScroll } from "./SetupScroll";
import { CheckGlyph, SetupCheck } from "./SetupCheck";
import "./setup-folder.css";

const ADD_FOLDER = "add";
const NEXT = "next";
export const gameFolderGuideSlot: GuideSlot = { selector: ".setup-guide-slot", bubble: "say" };
const pathKey = (path: string) => path.replaceAll("/", "\\").replace(/\\+$/, "").toLowerCase();
const folderName = (path: string) => path.replace(/[\\/]+$/, "").split(/[\\/]/).at(-1) || path;
const titleKey = (name: string) => name.toLowerCase().normalize("NFKD").replace(/[^\p{L}\p{N}]+/gu, "");

/** Installers and runtimes a game folder ships with: listed, but left out unless checked. */
const SUPPORT_NAME = /physx|directx|dxsetup|dxwebsetup|vc_?redist|visual c\+\+|redistributable|\bredist\b|\.net framework|dotnet|netfx|xnafx|oalinst|openal|ue[345]?prereq|prerequisite|\bsetup\b|installer|uninstall|unins\d|easyanticheat|battleye|crash ?(handler|report)/i;
const SUPPORT_FOLDER = /(^|[\\/])(_{0,2}common_?redist|_?redist|redistributables?|directx|dotnet|physx|vcredist|prereq\w*|installers?|support|setup)[\\/]/i;
export function isSupportExecutable(name: string, relative: string) {
  const file = relative.split(/[\\/]/).at(-1) ?? relative;
  return SUPPORT_NAME.test(name) || SUPPORT_NAME.test(file.replace(/\.exe$/i, "").replace(/[_.-]+/g, " ")) || SUPPORT_FOLDER.test(relative);
}

type Exe = FolderPreviewGame & { relative: string; file: string; dir: string };
type Row = {
  key: string;
  exes: Exe[];
  exe: string;
  checked: boolean;
  support: boolean;
  /** The library id of this game when its folder was linked before: changing its executable keeps it. */
  linkedGame?: string;
  /** Set when the player corrected the match here: `null` restores the automatic one. */
  association?: GameAssociation | null;
  covers?: string[];
  squareCovers?: string[];
  autoMatch?: Awaited<ReturnType<typeof findFolderGameAssociation>>;
};
type Draft = {
  key: string;
  path: string;
  /** The linked folder this draft edits, for folders linked before. */
  linkedId?: string;
  /** The games a linked folder already had: kept checked by its scan, again after a rescan. */
  members?: string[];
  status: "scanning" | "ready" | "failed";
  error?: string;
  truncated?: boolean;
  scanIssue?: FolderScanIssue;
  rows: Row[];
};
type Picking = { mode: "add" } | { mode: "change"; key: string; path: string };

let draftSerial = 0;
const newKey = () => "d" + (++draftSerial).toString(36);

/** One row per game: a title's executables together (and titles the scan grouped apart but named
 *  alike, like a launcher next to the game), redistributables on rows of their own. */
export function folderRows(preview: GameFolderPreview, members?: ReadonlySet<string>): Row[] {
  const root = preview.path.replace(/[\\/]+$/, "");
  const rows: Row[] = [];
  const byGroup = new Map<string, Row>();
  const byName = new Map<string, Row>();
  for (const game of preview.games) {
    const relative = game.path.slice(root.length).replace(/^[\\/]+/, "") || game.path;
    const parts = relative.split(/[\\/]/);
    const exe: Exe = { ...game, relative, file: parts.at(-1) ?? relative, dir: parts.slice(0, -1).join("\\") };
    const support = isSupportExecutable(game.name, relative);
    const name = (support ? "support:" : "game:") + titleKey(game.name);
    const group = (support ? "support:" : "game:") + (support ? titleKey(game.name) : game.group);
    const row = byGroup.get(group) ?? byName.get(name);
    if (row) row.exes.push(exe);
    else {
      const created: Row = { key: game.path, exes: [exe], exe: game.path, checked: !support, support };
      rows.push(created);
      byGroup.set(group, created);
      byName.set(name, created);
    }
  }
  for (const row of rows) {
    const linked = members && row.exes.find((exe) => members.has(exe.gameId));
    const first = linked ?? row.exes.find((exe) => exe.recommended) ?? row.exes[0];
    row.exe = first.path;
    row.key = first.path;
    if (members) row.checked = !!linked;
    if (linked) row.linkedGame = linked.gameId;
  }
  return rows;
}

const chosenExe = (row: Row) => row.exes.find((exe) => exe.path === row.exe) ?? row.exes[0];
/** A folder still being scanned when Continue was pressed: linked once its scan ends, with the games the
 *  review would have checked, and the library brought up to date. */
async function linkWhenScanned(job: Promise<GameFolderPreview>, members?: readonly string[]) {
  const preview = await job.catch(() => null);
  if (!preview) return;
  const rows = folderRows(preview, members ? new Set(members) : undefined);
  const chosen = new Set(rows.filter((row) => row.checked).map((row) => pathKey(chosenExe(row).path)));
  if (!chosen.size) return;
  const paths = rows.flatMap((row) => row.exes.map((exe) => exe.path));
  try {
    await applyGameFolder(preview.path, paths.filter((path) => chosen.has(pathKey(path))), paths.filter((path) => !chosen.has(pathKey(path))));
  } catch (cause) {
    toast(errorText(cause), "warn");
    return;
  }
  const library = await api.getLibrary(false).catch(() => null);
  if (library) replaceAssociatedGames(library, []);
}
const rowName = (row: Row) => row.association?.title ?? row.autoMatch?.association.title ?? chosenExe(row).name;
const rowCovers = (row: Row) => row.covers ?? (row.association === undefined ? row.autoMatch?.covers ?? [] : []);

/** The rows shown: a game found by two nested folders is listed with the first one. */
function visibleRows(drafts: readonly Draft[]) {
  const seen = new Set<string>();
  return new Map(drafts.map((draft) => {
    const rows = draft.rows.filter((row) => {
      const fresh = row.exes.some((exe) => !seen.has(pathKey(exe.path)));
      row.exes.forEach((exe) => seen.add(pathKey(exe.path)));
      return fresh;
    });
    return [draft.key, { rows, shared: draft.rows.length - rows.length }] as const;
  }));
}

/** Kept while the step is left for Back, so coming back shows the same choices. */
let saved: { drafts: Draft[]; removed: string[] } | null = null;
/** Setup over: what was left ticked on a skipped «Your games» must not come back on «Run setup again». */
export const clearFolderDrafts = () => { saved = null; };

function previewGame(row: Row): Game {
  const exe = chosenExe(row);
  const id = row.linkedGame ?? exe.gameId;
  return { id, source: "custom", sourceId: id.replace(/^custom:/, ""), name: rowName(row), installDir: null,
    art: { cover: rowCovers(row), hero: [], logo: [], icon: [] }, playtimeMinutes: 0, favorite: false, hidden: false, installed: true };
}


const EXE_ICON = <svg className="aster-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
  <rect x="3" y="5" width="18" height="14" rx="2" /><path d="m7 10 3 2.5L7 15m6 0h4" />
</svg>;

function nextImportFocus(items: HTMLButtonElement[], current: HTMLButtonElement, direction: "up" | "down" | "left" | "right") {
  const grouped = new Map<Element, HTMLButtonElement[]>();
  const rowOf = (item: HTMLButtonElement) => item.closest("[data-import-row]") ?? item;
  for (const item of items) {
    const row = rowOf(item);
    const entries = grouped.get(row);
    if (entries) entries.push(item);
    else grouped.set(row, [item]);
  }
  const rows = [...grouped.values()];
  const row = grouped.get(rowOf(current))!;
  const step = direction === "up" || direction === "left" ? -1 : 1;
  if (direction === "left" || direction === "right") return row[row.indexOf(current) + step];
  const adjacent = rows[rows.indexOf(row) + step];
  if (!adjacent) return;
  const column = current.dataset.importFocus?.split(":", 1)[0];
  const aligned = adjacent.find((item) => item.dataset.importFocus?.split(":", 1)[0] === column);
  if (aligned) return aligned;
  const centre = (item: HTMLButtonElement) => {
    const box = item.getBoundingClientRect();
    return box.left + box.width / 2;
  };
  const x = centre(current);
  return adjacent.reduce((nearest, item) => Math.abs(centre(item) - x) < Math.abs(centre(nearest) - x) ? item : nearest);
}

export function SettingsGameFolderImport({ onClose, onImported }: { onClose: () => void; onImported: (folders: LinkedGameFolder[]) => void }) {
  const present = useIsPresent();
  const reduced = !!useReducedMotion();
  const folderPicking = useEmbeddedFolderPickerOpen();
  const accent = useInterfaceAccent();
  const host = document.querySelector(".app") ?? document.body;
  return createPortal(<motion.div className="setup has-guide" role="dialog" aria-modal="true" inert={!present}
    aria-label={t("Import from a folder")} style={{ "--setup-accent": accent } as CSSProperties}
    initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: reduced ? 0 : .18 }}>
    <main className="setup-step is-folders"><GameFolderImport onClose={onClose} onImported={onImported} /></main>
    <SetupGuide sceneKey="folders" slot={folderPicking ? null : gameFolderGuideSlot} lines={guideLines("folders")}
      scene={() => <FolderScene reduced={reduced} />} back={false} reduced={reduced} leaving={!present} />
  </motion.div>, host);
}

export function GameFolderImport({ onClose, onContinue, onImported }: {
  onClose: () => void; onContinue?: () => void; onImported?: (folders: LinkedGameFolder[]) => void;
}) {
  const onboarding = !!onContinue;
  const present = useIsPresent();
  const reduced = useReducedMotion();
  const [drafts, setDrafts] = useState<Draft[] | undefined>(() => onboarding ? saved?.drafts : undefined);
  const [removed, setRemoved] = useState<string[]>(() => onboarding ? saved?.removed ?? [] : []);
  const [loadError, setLoadError] = useState(false);
  const [picking, setPicking] = useState<Picking | null>(null);
  const [confirm, setConfirm] = useState<string | null>(null);
  const [editing, setEditing] = useState<{ draft: string; row: string; kind: "match" | "exe" } | null>(null);
  const [applying, setApplying] = useState(false);
  const [applyError, setApplyError] = useState("");
  const [focus, setFocus] = useState(ADD_FOLDER);
  const root = useRef<HTMLElement>(null);
  const viewport = useRef<HTMLDivElement>(null);
  const mounted = useRef(true);
  const coverTasks = useRef(new Set<string>());
  const linkedPaths = useRef(new Set<string>());
  const latest = useRef(drafts);
  /** Each folder's scan under way: Continue does not wait for it (request 149); the folder is linked when it ends. */
  const scanJobs = useRef(new Map<string, Promise<GameFolderPreview>>());
  latest.current = drafts;
  const overlay = !!picking || !!confirm || !!editing;
  useScrollFocus(viewport, focus, { enabled: present && !overlay });
  // Once applied, the links are the truth: coming back reads them again.
  const finished = useRef(false);
  useEffect(() => { if (onboarding && drafts && !finished.current) saved = { drafts, removed }; }, [onboarding, drafts, removed]);

  const update = (key: string, change: (draft: Draft) => Draft) =>
    setDrafts((items) => items?.map((draft) => draft.key === key ? change(draft) : draft));
  const scan = (key: string, path: string, members?: ReadonlySet<string>) => {
    update(key, (draft) => ({ ...draft, status: "scanning", error: undefined }));
    const job = previewGameFolder(path);
    scanJobs.current.set(key, job);
    void job.then((preview) => {
      if (!mounted.current) return;
      update(key, (draft) => {
        if (draft.path !== path) return draft;
        if (!onboarding && linkedPaths.current.has(pathKey(preview.path))) {
          return { ...draft, status: "failed", error: t("This folder is already linked"), rows: [] };
        }
        return { ...draft, path: preview.path, status: "ready", truncated: preview.truncated,
          scanIssue: preview.scanIssue, rows: folderRows(preview, members) };
      });
    }, (cause) => {
      if (mounted.current) update(key, (draft) => draft.path !== path ? draft : { ...draft, status: "failed", error: errorText(cause), rows: [] });
    });
  };

  useEffect(() => {
    mounted.current = true;
    // Request 148: the onboarding keeps this step's folders while you go forward and back. A folder left
    // while it was being scanned came back «scanning» for ever: its scan ended unseen. It scans again now.
    for (const draft of latest.current ?? []) {
      if (draft.status === "scanning") scan(draft.key, draft.path, draft.members ? new Set(draft.members) : undefined);
    }
    if (!latest.current) void listLinkedGameFolders().then((folders) => {
      if (!mounted.current || latest.current) return;
      if (!onboarding) {
        linkedPaths.current = new Set(folders.map((folder) => pathKey(folder.path)));
        setDrafts([]);
        return;
      }
      const linked = folders.map((folder): Draft => ({ key: newKey(), path: folder.path, linkedId: folder.id, members: folder.gameIds ?? [], status: "scanning", rows: [] }));
      setDrafts(linked);
      linked.forEach((draft, index) => scan(draft.key, draft.path, new Set(folders[index].gameIds ?? [])));
    }, () => { if (mounted.current) { setDrafts([]); setLoadError(true); } });
    return () => { mounted.current = false; };
  }, []);

  // Two lookups at a time, starting with the selected or first result. Each response
  // is tied to the executable checked in the row at dispatch time.
  useEffect(() => {
    if (coverTasks.current.size >= 2) return;
    const waiting = drafts?.flatMap((draft) => draft.rows.filter((row) => !row.support && row.autoMatch === undefined && !row.association)
      .map((row) => ({ draft: draft.key, row, exe: chosenExe(row), focused: focus.endsWith(":" + draft.key + ":" + row.key) }))) ?? [];
    waiting.sort((a, b) => Number(b.focused) - Number(a.focused));
    for (const next of waiting) {
      if (coverTasks.current.size >= 2) break;
      const task = next.draft + "|" + next.exe.path;
      if (coverTasks.current.has(task)) continue;
      coverTasks.current.add(task);
      const known = useStore.getState().games.find((game) =>
        next.row.association !== null && game.id === (next.row.linkedGame ?? next.exe.gameId)
          && (game.art.cover.length > 0 || game.art.squareCover?.length));
      const lookup = async () => {
        const linked = next.row.linkedGame && next.row.association !== null
          ? await gameAssociation(next.row.linkedGame).catch(() => null) : null;
        if (!linked) return findFolderGameAssociation(next.exe.name, next.exe.dir);
        const options = known?.art.cover.length ? [] : await searchAssociationOptions(linked.source, linked.title).catch(() => []);
        const selected = options.find((option) => (option.association.key ?? option.association.id) === (linked.key ?? linked.id));
        return { association: linked, covers: known?.art.cover.length ? known.art.cover : selected?.covers ?? [] };
      };
      void lookup().catch(() => null).then((autoMatch) => {
        coverTasks.current.delete(task);
        if (!mounted.current) return;
        setDrafts((items) => items?.map((draft) => draft.key !== next.draft ? draft : {
          ...draft, rows: draft.rows.map((row) => row.key === next.row.key && row.exe === next.exe.path && row.association === next.row.association
            ? {
              ...row, autoMatch,
              covers: known?.art.cover.length ? known.art.cover : undefined,
              squareCovers: known?.art.squareCover,
            } : row),
        }));
      });
    }
  }, [drafts, focus]);

  // A folder just added or changed: once its games are listed, its header comes fully into view at the top.
  const focusedStatus = drafts?.find((draft) => focus === "folder:" + draft.key)?.status;
  useEffect(() => {
    if (focusedStatus !== "ready") return;
    const header = root.current?.querySelector<HTMLElement>(`[data-import-focus="${focus}"]`);
    const box = viewport.current;
    if (!header || !box) return;
    const top = header.getBoundingClientRect().top - box.getBoundingClientRect().top + box.scrollTop - box.clientTop;
    const visible = top >= box.scrollTop && top + header.offsetHeight <= box.scrollTop + box.clientHeight;
    if (!visible) box.scrollTo({ top: Math.max(0, top - 8), behavior: reduced ? "instant" : "smooth" });
  }, [focusedStatus, focus, reduced]);
  const list = drafts ?? [];
  const shown = visibleRows(list);
  const rowsOf = (key: string) => shown.get(key)?.rows ?? [];
  const total = list.reduce((sum, draft) => sum + rowsOf(draft.key).length, 0);
  const selected = list.reduce((sum, draft) => sum + rowsOf(draft.key).filter((row) => row.checked).length, 0);
  const hasFolders = list.length > 0;
  useEmbeddedFolderStage(present && hasFolders);

  const finishPicking = (path: string | null) => {
    const request = picking;
    setPicking(null);
    if (!path || !request) return;
    const same = list.find((draft) => pathKey(draft.path) === pathKey(path));
    if (same) return setFocus("folder:" + same.key);
    if (!onboarding && linkedPaths.current.has(pathKey(path))) return toast(t("This folder is already linked"), "warn");
    if (request.mode === "add") {
      const key = newKey();
      setDrafts((items) => [...items ?? [], { key, path, status: "scanning", rows: [] }]);
      setFocus("folder:" + key);
      scan(key, path);
      return;
    }
    const previous = list.find((draft) => draft.key === request.key);
    if (!previous) return;
    if (previous.linkedId) setRemoved((ids) => [...ids, previous.linkedId!]);
    update(request.key, () => ({ key: request.key, path, status: "scanning", rows: [] }));
    setFocus("folder:" + request.key);
    scan(request.key, path);
  };
  const removeFolder = (key: string) => {
    const index = list.findIndex((draft) => draft.key === key);
    const draft = list[index];
    setConfirm(null);
    if (!draft) return;
    if (draft.linkedId) setRemoved((ids) => [...ids, draft.linkedId!]);
    const rest = list.filter((item) => item.key !== key);
    setDrafts(rest);
    const neighbour = rest[Math.min(index, rest.length - 1)];
    setFocus(neighbour ? "folder:" + neighbour.key : ADD_FOLDER);
  };
  const toggle = (draft: string, key: string) =>
    update(draft, (item) => ({ ...item, rows: item.rows.map((row) => row.key === key ? { ...row, checked: !row.checked } : row) }));
  const editRow = (draft: string, key: string, change: Partial<Row>) =>
    update(draft, (item) => ({ ...item, rows: item.rows.map((row) => row.key === key ? { ...row, ...change } : row) }));

  async function apply() {
    if (applying) return;
    if (!hasFolders && !removed.length) return (onContinue ?? onClose)();
    setApplying(true);
    setApplyError("");
    try {
      let linked: LinkedGameFolder[] | undefined;
      for (const id of removed) linked = await unlinkGameFolder(id);
      const chosen = new Set<string>();
      const corrections: [string, GameAssociation | null][] = [];
      const artwork = new Map<string, string[]>();
      const relocations = new Map<string, [string, string][]>();
      for (const draft of list) for (const row of rowsOf(draft.key)) {
        if (!row.checked) continue;
        const exe = chosenExe(row);
        chosen.add(pathKey(exe.path));
        const association = row.association !== undefined ? row.association : row.linkedGame ? undefined : row.autoMatch?.association;
        const id = row.linkedGame ?? exe.gameId;
        if (association !== undefined) corrections.push([id, association]);
        if (!row.linkedGame || association !== undefined) artwork.set(id, rowCovers(row));
        // A game imported before keeps its id, playtime and metadata: it moves to the chosen executable.
        if (row.linkedGame && row.linkedGame !== exe.gameId) relocations.set(draft.key, [...relocations.get(draft.key) ?? [], [row.linkedGame, exe.path]]);
      }
      // Folders still being scanned are linked as soon as their scan ends, with the games it would have
      // checked: Continue never waits for them (Andrea, 9 Dec: «Continua è oscurato!!! MAI!»).
      for (const draft of list) {
        const job = draft.status === "scanning" ? scanJobs.current.get(draft.key) : undefined;
        if (job) void linkWhenScanned(job, draft.members);
      }
      for (const draft of list) {
        if (draft.status !== "ready") continue;
        const paths = draft.rows.flatMap((row) => row.exes.map((exe) => exe.path));
        const include = paths.filter((path) => chosen.has(pathKey(path)));
        // A new folder with nothing chosen isn't linked: a later sync would bring its games in.
        if (!include.length && !draft.linkedId) continue;
        for (const [game, path] of relocations.get(draft.key) ?? []) await setLinkedGameExecutable(game, path);
        linked = await applyGameFolder(draft.path, include, paths.filter((path) => !chosen.has(pathKey(path))));
      }
      let library: Game[] | null = null;
      const associated = new Map<string, GameAssociation | null>();
      for (const [id, association] of corrections) {
        try {
          library = await setGameAssociation(id, association, true);
          associated.set(id, association);
        } catch {
          if (artwork.has(id)) artwork.set(id, []);
          toast(t("Could not save game association"), "warn");
        }
      }
      library = await api.getLibrary(false).catch(() => library);
      if (library) replaceAssociatedGames(library, [...associated.keys()]);
      if (artwork.size) void prepareLinkedGameArt([...artwork], Object.fromEntries(associated)).catch(() => {});
      finished.current = true;
      if (onboarding) saved = null;
      if (!mounted.current) return;
      if (linked) onImported?.(linked);
      (onContinue ?? onClose)();
    } catch (cause) {
      if (mounted.current) setApplyError(errorText(cause));
    } finally {
      if (mounted.current) setApplying(false);
    }
  }

  const items = () => Array.from(root.current?.querySelectorAll<HTMLButtonElement>("[data-import-focus]:not(:disabled)") ?? [])
    .filter((item) => item.checkVisibility({ visibilityProperty: true }) && !item.closest("[inert], [hidden]"));
  const focusOf = (id: string) => {
    const [kind, draft, ...rest] = id.split(":");
    return { kind, draft: list.find((item) => item.key === draft), row: rest.join(":") };
  };
  const target = focusOf(focus);
  useInput((action) => {
    if (applying) return "silent";
    if (action === "b") return onClose();
    if (action === "y") return onContinue ? onContinue() : "silent";
    if (action === "x") return target.kind === "folder" && target.draft ? setConfirm(target.draft.key) : "silent";
    if (action !== "a" && action !== "up" && action !== "down" && action !== "left" && action !== "right") return "silent";
    const available = items();
    const current = available.find((item) => item.dataset.importFocus === focus);
    if (action === "a") return current ? current.click() : "silent";
    const next = current ? nextImportFocus(available, current, action) : available[0];
    if (!next?.dataset.importFocus) return "edge";
    next.focus({ preventScroll: true });
    setFocus(next.dataset.importFocus);
  }, Layer.setup + 2, present && !overlay);
  const focusedRow = target.draft?.rows.find((row) => row.key === target.row);
  const hints: Hint[] = [];
  if (!applying) {
    if (target.kind === "game" && focusedRow) hints.push(["a", focusedRow.checked ? "Exclude" : "Include"]);
    else if (target.kind === "match") hints.push(["a", "Correct association"]);
    else if (target.kind === "exe") hints.push(["a", "Change executable"]);
    else if (target.kind === "folder") hints.push(["a", "Change folder"], ["x", "Remove folder"]);
    else if (target.kind === "remove") hints.push(["a", "Remove folder"]);
    else hints.push(["a", "Select"]);
  }
  hints.push(["b", "Back"]);
  if (onContinue) hints.push(["y", "Skip", true]);
  useHints(applying ? [] : hints, Layer.setup + 2, present && !overlay);

  const focusProps = (id: string) => ({
    "data-import-focus": id,
    onFocus: () => setFocus(id),
    className: focus === id ? "is-focused" : "",
  });
  const editingDraft = editing && list.find((draft) => draft.key === editing.draft);
  const editingRow = editingDraft?.rows.find((row) => row.key === editing?.row);
  const host = document.querySelector(".setup") ?? document.querySelector(".app") ?? document.body;
  const confirmDraft = confirm ? list.find((draft) => draft.key === confirm) : undefined;
  const countLine = (count: number, of: number) => t("Selected: {n} of {total}", { n: count, total: of });

  const review = <section className="setup-folder-review setup-folder-import is-review" ref={root} inert={!present || overlay}
    aria-label={t("Import from a folder")} aria-busy={applying || undefined}>
    <h1 className="setup-folder-title">{t("Import your PC games from a folder")}</h1>
    <div className="setup-folder-shell">
      <SetupScroll layoutScroll className="setup-folder-entries setup-folder-import-results" viewportRef={viewport} label={t("Game folders")}>
        {loadError && <p className="setup-folder-status is-error" role="alert">{t("Could not load synced folders")}</p>}
        {list.map((draft) => {
          const { rows, shared } = shown.get(draft.key) ?? { rows: [], shared: 0 };
          const header = focusProps("folder:" + draft.key);
          const trash = focusProps("remove:" + draft.key);
          const retry = focusProps("retry:" + draft.key);
          return <motion.section layout={reduced ? false : "position"} key={draft.key} className="setup-folder-import-group"
            aria-label={draft.path} aria-busy={draft.status === "scanning" || undefined}
            initial={reduced ? false : { opacity: 0 }} animate={{ opacity: 1 }} transition={{ duration: reduced ? 0 : .2 }}>
            <div className="setup-folder-address" data-import-row>
              <button type="button" {...header} className={"setup-folder-location setup-folder-import-folder " + header.className}
                aria-label={t("Change folder") + ": " + draft.path} onClick={() => setPicking({ mode: "change", key: draft.key, path: draft.path })}>
                <FolderIcon />
                <span className="setup-folder-import-folder-text">
                  <b>{folderName(draft.path)}</b>
                  <small>{draft.path}</small>
                </span>
                {draft.status === "ready" && <span className="setup-folder-import-count">
                  {rows.length ? countLine(rows.filter((row) => row.checked).length, rows.length) : t("No games in this folder")}
                </span>}
              </button>
              <button type="button" {...trash} className={"setup-folder-import-action is-remove " + trash.className}
                aria-label={t("Remove folder")} onClick={() => setConfirm(draft.key)}>
                <AsterIcon name="trash" /><span role="tooltip">{t("Remove folder")}</span>
              </button>
            </div>
            <AnimatePresence initial={false} mode="popLayout">
              {draft.status === "scanning" ? <motion.div key="scan" className="setup-folder-import-state"
                initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: reduced ? 0 : .18 }}>
                <AsterLoader caption={t("Scanning this folder…")} />
              </motion.div>
              : draft.status === "failed" ? <motion.div key="failed" className="setup-folder-import-state"
                initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: reduced ? 0 : .18 }}>
                <p className="setup-folder-status is-error" role="alert">{draft.error}</p>
                <SetupAction compact {...retry} focused={focus === "retry:" + draft.key} onClick={() => scan(draft.key, draft.path)}>{t("Retry")}</SetupAction>
              </motion.div>
              : <motion.div key="rows" className="setup-folder-list setup-folder-import-rows"
                initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: reduced ? 0 : .2 }}>
                {rows.map((row) => {
                  const id = draft.key + ":" + row.key;
                  const toggleProps = focusProps("game:" + id);
                  const match = focusProps("match:" + id);
                  const exeChoice = focusProps("exe:" + id);
                  const exe = chosenExe(row);
                  return <div key={row.key} className={"setup-folder-import-row" + (row.checked ? " is-checked" : "")} data-import-row>
                    <button type="button" role="checkbox" aria-checked={row.checked} {...toggleProps}
                      className={"setup-folder-entry setup-folder-import-game " + toggleProps.className} onClick={() => toggle(draft.key, row.key)}>
                      <SetupCheck checked={row.checked} />
                      <span className="setup-folder-import-cover" aria-hidden="true">
                        <Img srcs={[...new Set([...(row.squareCovers ?? []), ...rowCovers(row)])]} lazy requireShape="square"
                          fallback={row.support ? EXE_ICON : <CoverPlaceholder game={previewGame(row)} />} />
                      </span>
                      <span className="setup-folder-import-text">
                        <strong>{rowName(row)}</strong>
                        <small><b>{exe.file}</b>{exe.dir && <> · <span>{exe.dir}</span></>}</small>
                      </span>
                      {row.support && <span className="setup-tag">{t("Not a game")}</span>}
                    </button>
                    {row.exes.length > 1 && <button type="button" {...exeChoice} className={"setup-folder-import-action is-exe " + exeChoice.className}
                      aria-label={t("Change executable") + ": " + exe.file} onClick={() => setEditing({ draft: draft.key, row: row.key, kind: "exe" })}>
                      {EXE_ICON}<span role="tooltip">{t("Change executable")}</span>
                    </button>}
                    {/* A runtime or installer has no game to match, unless it's checked as one. */}
                    {(!row.support || row.checked) && <button type="button" {...match} className={"setup-folder-import-action is-match " + match.className}
                      aria-label={t("Correct association") + ": " + rowName(row)} onClick={() => setEditing({ draft: draft.key, row: row.key, kind: "match" })}>
                      <AsterIcon name="search" /><span role="tooltip">{t("Correct association")}</span>
                    </button>}
                  </div>;
                })}
                {draft.truncated && draft.scanIssue !== "unreadableEntries" && <p className="setup-folder-status is-error" role="status">{folderScanWarning(draft.scanIssue)}</p>}
                {shared > 0 && <p className="setup-folder-status">{t("Shared games are shown with the first folder.")}</p>}
              </motion.div>}
            </AnimatePresence>
          </motion.section>;
        })}
      </SetupScroll>
    </div>
    <div className="setup-folder-actions" data-import-row>
      <p className="setup-folder-note" role={applyError ? "alert" : "status"}>
        {applying ? <AsterLoader caption={t("Importing games…")} /> : applyError ? <span className="is-error">{applyError}</span>
          : list.length > 1 && total ? countLine(selected, total) : null}
      </p>
      <SetupAction compact {...focusProps(ADD_FOLDER)} focused={focus === ADD_FOLDER} disabled={applying}
        onClick={() => setPicking({ mode: "add" })}>{t("Add another folder")}</SetupAction>
      <SetupAction compact={onboarding} {...focusProps(NEXT)} focused={focus === NEXT} disabled={applying}
        onClick={() => void apply()}>{t("Continue")}</SetupAction>
    </div>
  </section>;

  const empty = <section className="setup-folder-review setup-folder-import" ref={root} inert={!present || overlay} aria-label={t("Import from a folder")}>
    <div className="setup-guide-slot is-folder" aria-hidden="true" />
    <div className="setup-guide-say" aria-hidden="true" />
    <header className="setup-folder-import-header">
      <h1 className="setup-folder-title">{t("Import your PC games from a folder")}</h1>
      <SetupAction compact focused={focus === ADD_FOLDER} {...focusProps(ADD_FOLDER)} disabled={!drafts}
        onClick={() => setPicking({ mode: "add" })}>{t("Browse folders")}</SetupAction>
    </header>
    {!drafts && <div className="setup-folder-status"><AsterLoader variant="block" delay={200} /></div>}
    {loadError && <p className="setup-folder-status is-error" role="alert">{t("Could not load synced folders")}</p>}
    {onContinue && <SetupAction {...focusProps(NEXT)} focused={focus === NEXT} onClick={() => void apply()}>{t("Continue")}</SetupAction>}
  </section>;

  const stage = picking ? "pick" : hasFolders ? "review" : "empty";
  return <>
    <AnimatePresence initial={false} mode="wait">
      <motion.div key={stage} className="setup-folder-stage" initial={{ opacity: 0 }} animate={{ opacity: 1 }}
        exit={{ opacity: 0 }} transition={{ duration: reduced ? 0 : .18 }}>
        {picking ? <FolderPicker embedded active={present} initial={picking.mode === "change" ? picking.path : list.at(-1)?.path ?? null}
          title={t("Choose a folder")} onDone={finishPicking} />
          : hasFolders ? review : empty}
      </motion.div>
    </AnimatePresence>
    {createPortal(<AnimatePresence>
      {confirmDraft && <motion.div key="confirm" className="setup-folder-import-dialog" initial={{ opacity: 0 }} animate={{ opacity: 1 }}
        exit={{ opacity: 0 }} transition={{ duration: reduced ? 0 : .2 }}>
        <AccountCard role="alertdialog" title={t("Remove this folder?")} backLabel="No"
          intro={t("Its games won’t be imported. No files are deleted from your PC.")} onClose={() => setConfirm(null)} actions={[
            { id: "no", icon: "back", label: t("No"), run: () => setConfirm(null) },
            { id: "yes", icon: "trash", label: t("Yes"), run: () => removeFolder(confirmDraft.key) },
          ]}>
          <p className="setup-folder-import-dialog-path">{confirmDraft.path}</p>
        </AccountCard>
      </motion.div>}
      {editing?.kind === "match" && editingRow && editingDraft && <motion.div key="match" className="setup-folder-import-dialog"
        initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: reduced ? 0 : .2 }}>
        <GameAssociationPicker game={previewGame(editingRow)}
          association={editingRow.association !== undefined ? editingRow.association
            : editingRow.linkedGame ? undefined : editingRow.autoMatch?.association ?? null} onClose={() => setEditing(null)}
          onPick={(association, covers) => {
            editRow(editingDraft.key, editingRow.key, association
              ? { association, covers, squareCovers: undefined, checked: true }
              : { association: null, covers: undefined, squareCovers: undefined, autoMatch: undefined });
            setEditing(null);
          }} />
      </motion.div>}
      {editing?.kind === "exe" && editingRow && editingDraft && <motion.div key="exe" className="setup-folder-import-dialog"
        initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: reduced ? 0 : .2 }}>
        <PanelList title={t("Change executable")} game={previewGame(editingRow)} gameClassName="setup-folder-import-exes"
          inputPriority={Layer.modal + 4} initialId={editingRow.exe} onClose={() => setEditing(null)}
          rows={editingRow.exes.map((exe) => ({
            id: exe.path, label: exe.file, detail: [exe.dir || editingDraft.path, exe.name].join(" · "), leading: EXE_ICON,
            value: exe.path === editingRow.exe ? <CheckGlyph /> : undefined, pressed: exe.path === editingRow.exe,
            run: () => {
              editRow(editingDraft.key, editingRow.key, { exe: exe.path, checked: true,
                ...(!editingRow.association && editingRow.exe !== exe.path
                  ? { covers: undefined, squareCovers: undefined, autoMatch: undefined } : {}) });
              setEditing(null);
            },
          }))} />
      </motion.div>}
    </AnimatePresence>, host)}
  </>;
}
