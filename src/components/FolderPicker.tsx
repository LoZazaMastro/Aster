import { backdropDismiss } from "./backdropDismiss";
import { AsterLoader } from "./AsterLoader";
import { panelEntry, usePanelEntry } from "../panelMotion";
import { useScreenEntry } from "../motion";
import { motion, useIsPresent } from "motion/react";
import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { api, isTauri } from "../api";
import { folderPreview } from "../folderPreview";
import { useScrollFocus } from "../hooks";
import { t } from "../i18n";
import { Layer, useInput } from "../input";
import type { Listing, PickEntry } from "../types";
import { useHints, type Hint } from "./Hints";
import { SetupAction } from "./SetupAction";
import { TextPrompt } from "./TextPrompt";
import { SetupScroll } from "./SetupScroll";
import "./setup-folder.css";

type Props = {
  onDone: (path: string | null) => void;
  initial?: string | null;
  title?: string;
  footerNote?: string;
  embedded?: boolean;
  active?: boolean;
  mode?: "folder" | "image" | "executable" | "launchFile" | "audio" | "file";
  fileExtension?: string;
  cancelDirect?: boolean;
  priority?: number;
  portalHost?: HTMLElement;
};

const folderEntry = (entry: PickEntry) => entry.kind === "dir" || entry.kind === "drive" || entry.kind === "place";
const keyOf = (path: string) => "folder:" + path.replaceAll("/", "\\").toLowerCase();

/** Pictures read at once for the file browser: a folder of photos must not fill memory or stall the list. */
const PREVIEW_SLOTS = 3;
const previews = new Map<string, Promise<string | null>>();
let previewsRunning = 0;
const previewQueue: (() => void)[] = [];
function imagePreview(path: string) {
  const known = previews.get(path);
  if (known) return known;
  const made = new Promise<string | null>((resolve) => {
    const run = () => {
      previewsRunning++;
      void api.imagePreview(path).catch(() => null).then((url) => {
        previewsRunning--;
        previewQueue.shift()?.();
        resolve(url);
      });
    };
    if (previewsRunning < PREVIEW_SLOTS) run(); else previewQueue.push(run);
  });
  if (previews.size > 400) previews.delete(previews.keys().next().value!);
  previews.set(path, made);
  return made;
}

function ImageIcon() {
  return <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    <rect x="3" y="4" width="18" height="16" rx="2" /><path d="m3 16 5-5 4 4 2-2 7 5" /><circle cx="16.5" cy="8.5" r="1" />
  </svg>;
}

/** The picture itself next to its name, once its row comes into view; the image icon until then or when it can't be read. */
function ImageThumb({ path }: { path: string }) {
  const box = useRef<HTMLSpanElement>(null);
  const [url, setUrl] = useState<string | null>();
  const [shown, setShown] = useState(false);
  useEffect(() => {
    const node = box.current;
    if (!node) return;
    let alive = true;
    const observer = new IntersectionObserver((entries) => {
      if (!entries.some((entry) => entry.isIntersecting)) return;
      observer.disconnect();
      void imagePreview(path).then((value) => { if (alive) setUrl(value); });
    }, { rootMargin: "200px 0px" });
    observer.observe(node);
    return () => { alive = false; observer.disconnect(); };
  }, [path]);
  return <span ref={box} className="setup-folder-thumb" data-shown={shown || undefined} aria-hidden="true">
    <ImageIcon />
    {url && <img src={url} alt="" decoding="async" onLoad={() => setShown(true)} />}
  </span>;
}

export function FolderIcon({ drive = false }: { drive?: boolean }) {
  return <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round"
    strokeLinejoin="round" aria-hidden="true">
    {drive ? <><path d="m4 12 3-6h10l3 6v6H4Z" /><path d="M4 12h16m-3 3h.01" /></>
      : <path d="M3 7a2 2 0 0 1 2-2h5l2 2h7a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z" />}
  </svg>;
}

/** How many embedded pickers are open: the onboarding hides Aster while one fills the stage. */
let embeddedOpen = 0;
const embeddedListeners = new Set<(open: boolean) => void>();
/** Hides Aster in the onboarding while `open`, as an embedded picker does: for a screen that carries on from one. */
export function useEmbeddedFolderStage(open: boolean) {
  useEffect(() => {
    if (!open) return;
    embeddedOpen++;
    embeddedListeners.forEach((listener) => listener(true));
    return () => { embeddedOpen--; embeddedListeners.forEach((listener) => listener(embeddedOpen > 0)); };
  }, [open]);
}
export function useEmbeddedFolderPickerOpen() {
  const [open, setOpen] = useState(embeddedOpen > 0);
  useEffect(() => { embeddedListeners.add(setOpen); setOpen(embeddedOpen > 0); return () => { embeddedListeners.delete(setOpen); }; }, []);
  return open;
}

export function FolderPicker({ onDone, initial = null, title, footerNote, embedded = false, active = true, mode = "folder", fileExtension, cancelDirect = false, priority, portalHost }: Props) {
  const present = useIsPresent() && active;
  useEmbeddedFolderStage(embedded);
  const images = mode === "image";
  const audio = mode === "audio";
  const launchFiles = mode === "launchFile";
  const allFiles = mode === "file";
  const selectedKind = images ? "image" : audio ? "audio" : allFiles ? "file" : mode === "executable" ? "exe" : null;
  const acceptsFile = (entry: PickEntry) => (entry.kind === selectedKind && (!fileExtension || entry.path.toLowerCase().endsWith(fileExtension))) ||
    (launchFiles && (entry.kind === "exe" || entry.kind === "bat" || entry.kind === "lnk" || entry.kind === "url"));
  const heading = title ?? t(images ? "Choose image file" : audio ? "Choose an audio file" : launchFiles ? "Find launch file" :
    selectedKind ? "Choose emulator executable" : "Choose music folder");
  const inputPriority = priority ?? (embedded ? Layer.setup + 2 : Layer.modal + 1);
  const animateEntry = usePanelEntry();
  const viewport = useRef<HTMLDivElement>(null);
  const [request, setRequest] = useState({ path: initial, revision: 0 });
  const [result, setResult] = useState<{ revision: number; scope: string; listing?: Listing; failed?: boolean }>();
  const [adding, setAdding] = useState(false);
  const [editingPath, setEditingPath] = useState(false);
  const [focus, setFocus] = useState<string | null>(null);
  const rowRefs = useRef(new Map<string, HTMLButtonElement>());
  const revision = useRef(0);
  const parents = useRef(new Map<string, string | null>());
  const { path } = request;
  const folderPage = useScreenEntry<HTMLDivElement>(result?.listing?.path ?? "");
  const scope = `${images}:${audio}:${allFiles}`;
  const loading = result?.revision !== request.revision || result?.scope !== scope;
  const failed = !loading && !!result?.failed;
  const listing = !loading && !failed ? result?.listing : undefined;
  const displayed = failed ? undefined : result?.listing;
  useEffect(() => {
    let alive = true;
    void api.listDir(path, images, audio, allFiles).then((data) => {
      if (!alive || revision.current !== request.revision) return;
      if (path) parents.current.set(path, data.parent);
      setResult({ revision: request.revision, scope, listing: data });
    }, () => {
      if (alive && revision.current === request.revision) setResult((prior) => ({ ...prior, revision: request.revision, scope, failed: true }));
    });
    return () => { alive = false; };
  }, [path, request.revision, scope, images, audio, allFiles]);

  const enter = (next: string | null, nextFocus: string | null = null, parent?: string | null) => {
    if (next === path) return;
    if (next && parent !== undefined) parents.current.set(next, parent);
    setFocus(nextFocus);
    setRequest({ path: next, revision: ++revision.current });
  };
  const atRoot = !path || (!isTauri && folderPreview && listing?.parent === null);
  const back = () => {
    if (atRoot) onDone(null);
    else enter(listing ? listing.parent : parents.current.get(path) ?? null, keyOf(path));
  };

  const entries = displayed?.entries.filter((entry) => folderEntry(entry) || acceptsFile(entry)) ?? [];
  const currentFolder = !atRoot ? listing?.path : null;
  const create = async (name: string) => {
    if (!currentFolder) throw "Open a folder or drive first";
    const started = revision.current;
    const entry = await api.createFolder(currentFolder, name);
    if (revision.current !== started) return;
    setResult((former) => {
      const before = former?.listing;
      if (!former || before?.path !== currentFolder) return former;
      const folders = [entry, ...before.entries.filter((item) => item.kind === "dir" && keyOf(item.path) !== keyOf(entry.path))]
        .sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: "base" }));
      return { ...former, listing: { ...before, entries: [...folders, ...before.entries.filter((item) => item.kind !== "dir")] } };
    });
    setFocus(keyOf(entry.path));
  };
  const canChooseFolder = mode === "folder" && !!listing?.path;
  const choose = () => { if (canChooseFolder && listing?.path) onDone(listing.path); };
  // The address bar is one row of its own: parent folder, the path (editable) and New folder.
  const header = [...(!atRoot ? ["up"] : []), "path", ...(currentFolder ? ["create"] : [])];
  // Coming back up from the list returns to the item of the address bar that was left.
  const lastHeader = useRef<string | null>(null);
  if (focus && header.includes(focus)) lastHeader.current = focus;
  const headerFocus = focus && header.includes(focus) ? focus
    : lastHeader.current && header.includes(lastHeader.current) ? lastHeader.current : header[0];
  const ids = [headerFocus, ...(loading ? [] : entries.map(({ path }) => keyOf(path))), ...(canChooseFolder ? ["choose"] : [])];
  const selected = focus && (ids.includes(focus) || header.includes(focus)) ? focus
    : ids.find((id) => !header.includes(id)) ?? ids[0];
  const index = header.includes(selected) ? 0 : ids.indexOf(selected);
  // A path typed or pasted in the address bar opens if it exists; otherwise the prompt says so.
  const openTyped = async (value: string) => {
    const target = value.trim().replace(/^"(.*)"$/, "$1");
    if (!target) return;
    const data = await api.listDir(target, images, audio, allFiles).catch(() => null);
    if (!data) throw "Could not open the selected folder";
    enter(data.path ?? target, null, data.parent);
  };
  const selectedEntry = entries.find((entry) => keyOf(entry.path) === selected);
  const selectedFile = !!selectedEntry && acceptsFile(selectedEntry);
  useScrollFocus(viewport, `${request.revision}:${selected ?? ""}`, { enabled: present && !loading });

  useInput((action) => {
    if (adding || editingPath) return "silent";
    if (action === "y") return currentFolder ? setAdding(true) : "edge";
    if (action === "b" && cancelDirect) return onDone(null);
    if (action === "b") return back();
    if (loading) return "silent";
    if (action === "x") return canChooseFolder ? choose() : "edge";
    if (action === "a") {
      const row = rowRefs.current.get(selected);
      return row ? row.click() : "edge";
    }
    if (action === "up" || action === "down") {
      const next = ids[index + (action === "up" ? -1 : 1)];
      return next ? setFocus(next) : "edge";
    }
    if ((action === "left" || action === "right") && header.includes(selected)) {
      const next = header[header.indexOf(selected) + (action === "left" ? -1 : 1)];
      return next ? setFocus(next) : "edge";
    }
    return "silent";
  }, inputPriority, present);
  const hints: Hint[] = [["b", "Back"]];
  if (!loading && selected) hints.unshift(["a", selected === "choose" || selectedFile ? "Select" : selected === "up" ? "Parent folder"
    : selected === "path" ? "Edit path" : selected === "create" ? "New folder" : "Open"]);
  if (canChooseFolder) hints.splice(1, 0, ["x", "Use this folder"]);
  if (currentFolder && selected !== "create") hints.splice(hints.length - 1, 0, ["y", "New folder"]);
  useHints(hints, inputPriority, present && !adding && !editingPath);

  const focusProps = (id: string) => ({
    ref: (node: HTMLButtonElement | null) => { if (node) rowRefs.current.set(id, node); else rowRefs.current.delete(id); },
    onFocus: () => setFocus(id),
    "data-folder-focus": id,
    className: !loading && selected === id ? "is-focused" : "",
  });
  const up = focusProps("up");
  const pathField = focusProps("path");
  const createButton = focusProps("create");
  const useFolder = focusProps("choose");
  const contents = <><section className="setup-folder-picker" aria-label={heading} inert={!present || adding || editingPath}>
    <h1 className="setup-folder-title">{heading}</h1>
    <div className="setup-folder-shell">
      <div className="setup-folder-address">
        {!atRoot && <button type="button" {...up} className={"setup-folder-up " + up.className} aria-label={t("Parent folder")} onClick={back}>
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
            <path d="M12 19V5m-5 5 5-5 5 5" />
          </svg>
        </button>}
        <button type="button" {...pathField} className={"setup-folder-location " + pathField.className} aria-label={t("Edit path")}
          onClick={() => setEditingPath(true)}><FolderIcon drive={!path} /><span>{listing?.path ?? path ?? t("This PC")}</span></button>
        {(currentFolder || loading && displayed?.path) && <button type="button" {...createButton} className={"setup-folder-create " + createButton.className}
          inert={!currentFolder} aria-label={t("New folder")} onClick={() => { if (currentFolder) setAdding(true); }}>
          <span aria-hidden="true">+</span><b>{t("New folder")}</b>
        </button>}
      </div>
      <SetupScroll label={t("Browse files")} className="setup-folder-entries" viewportRef={viewport}>
        {!displayed && (failed ? <p className="setup-folder-status" role="alert">{t("Could not open the selected folder")}</p>
          : <div className="setup-folder-status"><AsterLoader variant="block" delay={200} /></div>)}
        <div ref={folderPage} className="setup-folder-list" aria-busy={loading} inert={loading}>
        {displayed && entries.length === 0 && <p className="setup-folder-status" role="status">{t(images ? "No images here" : audio ? "No audio files here" :
          launchFiles ? "No matching launch files here" : allFiles ? "No files here" : selectedKind ? "No executable files here" : "No subfolders")}</p>}
        {entries.map((entry) => {
          const props = focusProps(keyOf(entry.path));
          const file = acceptsFile(entry);
          return <button key={entry.path} type="button" {...props} className={"setup-folder-entry " + props.className}
            onClick={() => { if (!loading) file ? onDone(entry.path) : enter(entry.path, null, path); }}>
            {file && images ? <ImageThumb path={entry.path} /> : file ? <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
              <rect x="3" y="5" width="18" height="14" rx="2" /><path d="m7 10 3 2.5L7 15m6 0h4" />
            </svg> : <FolderIcon drive={entry.kind === "drive"} />}
            <span>{entry.name}</span>
            {!file && <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="m9 6 6 6-6 6" /></svg>}
          </button>;
        })}
        </div>
      </SetupScroll>
    </div>
    {mode === "folder" && <div className="setup-folder-actions" data-empty={!footerNote && !canChooseFolder && (!loading || !displayed?.path)}>
      {footerNote && <p className="setup-folder-note">{footerNote}</p>}
      <SetupAction {...useFolder} disabled={!canChooseFolder}
        focused={!loading && selected === "choose"} onClick={choose}>{t("Use this folder")}</SetupAction>
    </div>}
  </section>
  {editingPath && <TextPrompt presentation="onboarding" portalHost={portalHost} title={t("Folder path")} hint={t("Type or paste a path, then confirm.")}
    initial={listing?.path ?? path ?? ""} inputPriority={inputPriority + 1} maxLength={1024} onSubmit={openTyped} onDone={() => setEditingPath(false)} />}
  {adding && currentFolder && <TextPrompt presentation="onboarding" portalHost={portalHost} title={t("Folder name")} hint={currentFolder} initial=""
    inputPriority={inputPriority + 1} maxLength={255} onSubmit={create} onDone={() => setAdding(false)} />}
  </>;
  if (embedded) return contents;
  return createPortal(<motion.div className="folder-picker-dialog" {...backdropDismiss(() => { if (!adding) onDone(null); })} role="dialog" aria-modal="true" aria-label={heading} inert={!present}
    {...panelEntry(animateEntry)}>
    {contents}
  </motion.div>, portalHost ?? document.querySelector(".app") ?? document.body);
}
