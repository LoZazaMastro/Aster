import { backdropDismiss } from "./backdropDismiss";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { invoke } from "../asterApi";
import { t } from "../i18n";
import { AccountCard, type AccountAction } from "./AccountCard";

import { Layer, useInput } from "../input";
import { useGridColumns, useScrollFocus } from "../hooks";
import { useHints } from "./Hints";
import { SetupScroll } from "./SetupScroll";
import "./curtain-backdrop.css";

type Kind = "portrait" | "background";
type Images = Partial<Record<Kind, string>>;
type Stored = { key: string; portrait?: Blob; background?: Blob };
type Choice = { image: string; thumbnail: string; google: boolean; publisher?: string };
export const artistImageKey = (artist: string) => artist.normalize("NFKC").trim().toLowerCase();
let images: Record<string, Images> = Object.create(null);
let db: Promise<IDBDatabase> | undefined;
const subscribers = new Set<() => void>();
const subscribe = (listener: () => void) => { subscribers.add(listener); return () => { subscribers.delete(listener); }; };

function publish(record: Stored) {
  const next: Images = {};
  for (const kind of ["portrait", "background"] as const) {
    if (record[kind]) next[kind] = URL.createObjectURL(record[kind]);
    const previous = images[record.key]?.[kind];
    if (previous) URL.revokeObjectURL(previous);
  }
  images = Object.assign(Object.create(null), images, { [record.key]: next });
}

function database() {
  if (!db) db = new Promise<IDBDatabase>((resolve, reject) => {
    const open = indexedDB.open("aster-artist-images", 1);
    open.onupgradeneeded = () => open.result.createObjectStore("artists", { keyPath: "key" });
    open.onerror = () => reject(open.error);
    open.onsuccess = () => {
      const connection = open.result;
      const all = connection.transaction("artists").objectStore("artists").getAll();
      all.onerror = () => { connection.close(); reject(all.error); };
      all.onsuccess = () => {
        (all.result as Stored[]).forEach(publish);
        subscribers.forEach(fn => fn());
        resolve(connection);
      };
    };
  }).catch((error) => { db = undefined; throw error; });
  return db;
}

export function useArtistImages() {
  useEffect(() => { void database().catch(() => {}); }, []);
  return useSyncExternalStore(subscribe, () => images);
}

async function save(artist: string, kind: Kind, blob: Blob) {
  const connection = await database();
  const key = artistImageKey(artist);
  await new Promise<void>((resolve, reject) => {
    const transaction = connection.transaction("artists", "readwrite");
    const store = transaction.objectStore("artists");
    const found = store.get(key);
    let record: Stored;
    found.onsuccess = () => {
      record = found.result ?? { key };
      record[kind] = blob;
      store.put(record);
    };
    transaction.oncomplete = () => { publish(record); subscribers.forEach(fn => fn()); resolve(); };
    transaction.onabort = () => reject(transaction.error);
  });
}

async function bitmap(file: Blob, kind: Kind) {
  if (file.size > 40 * 1024 * 1024) throw new Error();
  const source = await createImageBitmap(file);
  try {
    const ratio = Math.min(1, (kind === "portrait" ? 1000 : 3200) / Math.max(source.width, source.height));
    const canvas = document.createElement("canvas");
    canvas.width = Math.max(1, Math.round(source.width * ratio));
    canvas.height = Math.max(1, Math.round(source.height * ratio));
    const ctx = canvas.getContext("2d");
    if (!ctx) throw new Error();
    ctx.drawImage(source, 0, 0, canvas.width, canvas.height);
    return await new Promise<Blob>((resolve, reject) => canvas.toBlob(blob => blob ? resolve(blob) : reject(new Error()), "image/webp", .93));
  } finally { source.close(); }
}

function ArtistImageGrid({ artist, kind, choices, busy, failure, onSelect, onClose }: {
  artist: string; kind: Kind; choices: Choice[]; busy: boolean; failure: boolean;
  onSelect: (choice: Choice) => void; onClose: () => void;
}) {
  const [index, setIndex] = useState(0);
  const grid = useRef<HTMLDivElement>(null);
  const columns = useGridColumns(grid);
  const label = t(kind === "portrait" ? "Search artist portraits" : "Search artist backgrounds");
  useScrollFocus(grid, index);
  useEffect(() => { grid.current?.querySelector<HTMLButtonElement>(".is-focused")?.focus({ preventScroll: true }); }, [index]);
  useInput(action => {
    if (action === "b") return onClose();
    if (busy) return "silent";
    if (action === "a") {
      if (choices[index]) return onSelect(choices[index]);
      return "silent";
    }
    const step = { up: -columns, down: columns, left: -1, right: 1 }[action as "up" | "down" | "left" | "right"];
    if (!step) return "silent";
    const next = index + step;
    if (next < 0 || next >= choices.length) return "edge";
    setIndex(next);
  }, Layer.modal + 1);
  useHints([["a", "Select"], ["b", "Back"]], Layer.modal + 1);
  return <div className="curtain-backdrop-overlay" {...backdropDismiss(onClose)}>
    <section className="curtain-backdrop-popin" role="dialog" aria-modal="true" aria-label={artist} aria-busy={busy}>
      <h2>{artist}</h2><p className="curtain-backdrop-status">{label}</p>
      <SetupScroll label={label} viewportRef={grid} className="curtain-backdrop-grid" frameClassName="is-panel-list">
        {choices.map((choice, n) => <button key={choice.image} type="button" className={"setting curtain-backdrop-tile" + (index === n ? " is-focused" : "")}
          style={{ aspectRatio: kind === "portrait" ? "1" : "16 / 9" }}
          aria-label={[`${label} ${n + 1}`, choice.google ? t("Google Images") : "", choice.publisher].filter(Boolean).join(" · ")}
          title={choice.google ? t("Google Images") : undefined}
          tabIndex={index === n ? 0 : -1} onFocus={() => setIndex(n)} aria-disabled={busy}
          onClick={() => { if (!busy) onSelect(choice); }}><img src={choice.thumbnail} alt="" loading="lazy"
            referrerPolicy={choice.google ? "no-referrer" : undefined} />
          {choice.publisher && <span aria-hidden="true">{choice.publisher}</span>}
        </button>)}
      </SetupScroll>
      {failure && <p role="alert">{t("Could not save the image")}</p>}
    </section>
  </div>;
}

export function ArtistImagesDialog({ artist, googlePortraits = false, onClose }: {
  artist: string; googlePortraits?: boolean; onClose: () => void;
}) {
  const [failure, setFailure] = useState(false);
  const [busy, setBusy] = useState(false);
  const [searchMessage, setSearchMessage] = useState("");
  const [picker, setPicker] = useState<{ slot: Kind; choices: Choice[] }>();
  const lastSearch = useRef<Kind>("portrait");
  const request = useRef(0);
  const applying = useRef(false);
  const committing = useRef(false);
  useEffect(() => () => {
    request.current++;
    applying.current = false;
    committing.current = false;
  }, [artist]);
  const searching = busy && !picker;
  useInput(action => {
    if (action === "b") {
      request.current++;
      onClose();
    }
    return "silent";
  }, Layer.modal + 1, searching);
  useHints([["b", "Back"]], Layer.modal + 1, searching);
  async function search(slot: Kind) {
    lastSearch.current = slot;
    const id = ++request.current;
    setBusy(true); setFailure(false); setSearchMessage("");
    try {
      const choices = googlePortraits && slot === "portrait"
        ? await invoke<Choice[]>("artist_portrait_search", { artist })
        : (await invoke<string[]>("artist_artwork_search", { artist, kind: slot }))
          .map(image => ({ image, thumbnail: image, google: false }));
      if (request.current !== id) return;
      if (choices.length) setPicker({ slot, choices });
      else setSearchMessage(t("No artist images found"));
    } catch { if (request.current === id) setSearchMessage(t("Artist image search unavailable")); }
    finally { if (request.current === id) setBusy(false); }
  }
  async function applyResult(choice: Choice) {
    if (!picker || busy || applying.current) return;
    applying.current = true;
    const id = ++request.current;
    setBusy(true); setFailure(false);
    try {
      const command = choice.google ? "artist_portrait_download" : "artist_artwork_download";
      const bytes = await invoke<ArrayBuffer>(command, { image: choice.image });
      const blob = await bitmap(new Blob([bytes]), picker.slot);
      if (id !== request.current) return;
      committing.current = true;
      await save(artist, picker.slot, blob);
      if (id === request.current) setPicker(undefined);
    } catch { if (request.current === id) setFailure(true); }
    finally {
      if (request.current === id) {
        applying.current = false;
        committing.current = false;
        setBusy(false);
      }
    }
  }
  if (picker) {
    const back = () => {
      if (committing.current) return;
      request.current++;
      applying.current = false;
      setPicker(undefined);
      setBusy(false);
      setFailure(false);
    };
    return <ArtistImageGrid artist={artist} kind={picker.slot} choices={picker.choices} busy={busy} failure={failure}
      onClose={back} onSelect={choice => void applyResult(choice)} />;
  }
  const actions: AccountAction[] = [];
  for (const slot of ["portrait", "background"] as const) {
    actions.push({ id: "search-" + slot, label: t(slot === "portrait" ? "Search artist portraits" : "Search artist backgrounds"), icon: "sync",
      pending: searching && lastSearch.current === slot, run: () => void search(slot) });
  }
  return <AccountCard compact title={artist} intro={t("Artist images")} onClose={onClose} actions={actions} busy={busy}
    initialAction={"search-" + lastSearch.current}
    feedback={failure ? t("Could not save the image") : searchMessage} />;
}
