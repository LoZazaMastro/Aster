import { AsterLoader } from "./AsterLoader";
import { backdropDismiss } from "./backdropDismiss";
import { motion } from "motion/react";
import { useEffect, useId, useRef, useState } from "react";
import { usePanelEntry } from "../panelMotion";
import { api } from "../api";
import { useScrollFocus } from "../hooks";
import { errorText, t } from "../i18n";
import { Layer, useInput } from "../input";
import { ease, spring, useScreenEntry } from "../motion";
import { rescan, toast, useStore } from "../store";
import type { AppChoice, Game, Listing, PickEntry, Suggestion } from "../types";
import { size } from "../util";
import { SetupScroll } from "./SetupScroll";
import { HintGlyphButton, useHints, type Hint } from "./Hints";
import { Img } from "./Img";
import "./add-game.css";

type Tab = "suggested" | "browse";

function PickerTabs<T extends string>({ tabs, value, label, onSelect }: {
  tabs: readonly T[];
  value: T;
  label: (id: T) => string;
  onSelect: (id: T) => void;
}) {
  const selection = useId();
  const change = (step: number) => onSelect(tabs[(tabs.indexOf(value) + step + tabs.length) % tabs.length]);
  return <div className="addgame-tabs" role="group" aria-label={t("Tabs")}>
    <HintGlyphButton button="lb" label={t("Tabs") + " ←"} onActivate={() => change(-1)} />
    {tabs.map((id) => <button key={id} type="button" className={`addgame-tab${value === id ? " is-active" : ""}`}
      aria-pressed={value === id} onClick={() => onSelect(id)}>
      {value === id && <motion.span layoutId={selection} className="addgame-tab-selection" transition={spring.rail} aria-hidden="true" />}
      {label(id)}
    </button>)}
    <HintGlyphButton button="rb" label={t("Tabs") + " →"} onActivate={() => change(1)} />
  </div>;
}

const KIND_ICON: Record<PickEntry["kind"] | "app", React.ReactNode> = {
  drive: <><rect x="3" y="13" width="18" height="7" rx="2" /><path d="M5 13l2.5-7h9L19 13M17 16.5h.01" /></>,
  place: <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />,
  dir: <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />,
  exe: <><rect x="3" y="4" width="18" height="16" rx="2.5" /><path d="M3 8.5h18M7 13l2.5 2L7 17M12 17h4" /></>,
  lnk: <path d="M14 4h6v6M20 4l-9 9M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5" />,
  url: <><circle cx="12" cy="12" r="8.5" /><path d="M3.5 12h17M12 3.5c2.5 2.7 2.5 14.3 0 17M12 3.5c-2.5 2.7-2.5 14.3 0 17" /></>,
  bat: <><rect x="3" y="4" width="18" height="16" rx="2.5" /><path d="M7 9l3 3-3 3M12 15h5" /></>,
  image: <><rect x="3" y="4" width="18" height="16" rx="2.5" /><circle cx="9" cy="10" r="1.8" /><path d="M21 16l-5-5-9 9" /></>,
  audio: <><path d="M9 18V6l12-3v12M9 9l12-3" /><ellipse cx="6" cy="18" rx="3" ry="2" /><ellipse cx="18" cy="15" rx="3" ry="2" /></>,
  file: <path d="M6 3h8l4 4v14H6V3Zm8 0v5h4M9 12h6m-6 4h6" />,
  app: <><rect x="3" y="3" width="7.5" height="7.5" rx="2" /><rect x="13.5" y="3" width="7.5" height="7.5" rx="2" /><rect x="3" y="13.5" width="7.5" height="7.5" rx="2" /><rect x="13.5" y="13.5" width="7.5" height="7.5" rx="2" /></>,
};

const PICKABLE = new Set<PickEntry["kind"]>(["exe", "lnk", "url", "bat"]);
const FOLDERS = new Set<PickEntry["kind"]>(["dir", "drive", "place"]);
const visibleEntries = (listing?: Listing | null) => (listing?.entries ?? []).filter(({ kind }) => PICKABLE.has(kind) || FOLDERS.has(kind));

/**
 * Adding a game by hand without a mouse: shortcuts Aster found on its own, or a file
 * browser that only shows folders and things that can be launched.
 */
export function AddGame({ onClose }: { onClose: () => void }) {
  const animateEntry = usePanelEntry();
  const [tab, setTab] = useState<Tab>("suggested");
  const [suggestions, setSuggestions] = useState<Suggestion[] | null>(null);
  const [listing, setListing] = useState<Listing | null>(null);
  const [index, setIndex] = useState(0);
  const [added, setAdded] = useState<Set<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const list = useRef<HTMLDivElement>(null);

  useEffect(() => {
    api.appSuggestions().then(setSuggestions).catch(() => setSuggestions([]));
    api.listDir(null).then(setListing).catch(() => {});
  }, []);

  const rows: { key: string; name: string; sub?: string; kind: PickEntry["kind"] | "app"; pick: () => void }[] =
    tab === "suggested"
      ? (suggestions ?? []).map((s) => ({ key: s.path, name: s.name, sub: s.target, kind: "app", pick: () => add(s.path, s.name, s.target) }))
      : visibleEntries(listing).map((e) => ({
          key: e.path,
          name: e.name,
          sub: e.size ? size(e.size) : undefined,
          kind: e.kind,
          pick: () => (PICKABLE.has(e.kind) ? add(e.path) : open(e.path)),
        }));
  const i = Math.min(index, Math.max(0, rows.length - 1));
  useScreenEntry(`${tab}:${listing?.path ?? ""}`, list);
  useScrollFocus(list, `${tab}:${listing?.path}:${i}`);

  async function open(path: string | null, back = false) {
    try {
      const next = await api.listDir(path);
      setListing(next);
      // Going up returns the cursor to the folder we came out of.
      const from = back ? listing?.path : null;
      setIndex(from ? Math.max(0, visibleEntries(next).findIndex((e) => e.path === from)) : 0);
    } catch (e) {
      toast(errorText(e), "warn");
    }
  }

  async function add(path: string, name?: string, target?: string) {
    if (busy || added.has(path)) return;
    setBusy(true);
    try {
      const games = await api.addCustomGame(path, name, target);
      useStore.setState({ games });
      setAdded((s) => new Set(s).add(path));
      const game = games.find((g) => g.source === "custom" && g.installDir && (target ?? path).startsWith(g.installDir));
      const label = game?.name ?? name;
      toast(label ? t("Added {name}", { name: label }) : t("Added the game"), "good");
      rescan(true);
    } catch (e) {
      toast(errorText(e), "warn");
    } finally {
      setBusy(false);
    }
  }

  const switchTab = (t: Tab) => {
    if (t === tab) return "edge" as const;
    setTab(t);
    setIndex(0);
  };

  useInput(
    (a) => {
      if (busy) return "silent";
      switch (a) {
        case "up":
          return i > 0 ? setIndex(i - 1) : "edge";
        case "down":
          return i < rows.length - 1 ? setIndex(i + 1) : "edge";
        case "lb":
          return switchTab("suggested");
        case "rb":
          return switchTab("browse");
        case "a":
          rows[i]?.pick();
          return;
        case "b":
          if (tab === "browse" && listing?.path) {
            void open(listing.parent, true);
            return;
          }
          return onClose();
        case "y":
          if (tab === "browse" && listing?.path) void open(null, true);
          return;
        default:
          return "silent";
      }
    },
    Layer.modal,
  );
  const focused = rows[i];
  const inFolder = tab === "browse" && !!listing?.path;
  const hints: Hint[] = [
    ["a", focused && (focused.kind === "dir" || focused.kind === "drive" || focused.kind === "place") ? "Open" : "Add"],
    [["lb", "rb"], "Tabs"],
    ["b", inFolder ? "Up" : "Close"],
  ];
  if (inFolder) hints.push(["y", "Top"]);
  useHints(hints, Layer.modal);

  return (
    <motion.div className="keyflow addgame-overlay" {...backdropDismiss(() => { if (!busy) onClose(); })} initial={animateEntry ? { opacity: 0 } : false} animate={{ opacity: 1 }}>
      <motion.div className="keyflow-card addgame" initial={animateEntry ? { opacity: 0, y: 24, scale: 0.98 } : false} animate={{ opacity: 1, y: 0, scale: 1 }} transition={{ duration: animateEntry ? 0.5 : 0, ease }} role="dialog" aria-modal="true" aria-label={t("Add a game")}>
        <h2 className="keyflow-title">{t("Add a game")}</h2>
        <PickerTabs tabs={["suggested", "browse"]} value={tab} onSelect={switchTab}
          label={(id) => t(id === "suggested" ? "Suggested" : "Browse files")} />
        <div className="addgame-where">
          {tab === "suggested"
            ? t("Games in your Start menu and on your desktop that aren't in Aster yet")
            : listing?.path ?? t("Pick a place to start. Folders and launchable files only")}
        </div>
        <SetupScroll className="addgame-list" frameClassName="is-panel-list" viewportRef={list} label={t("Browse files")}>
          {tab === "suggested" && suggestions === null && (
            <div className="addgame-empty">
              <AsterLoader caption={t("Looking for games…")} />
            </div>
          )}
          {rows.length === 0 && (suggestions !== null || tab === "browse") && (
            <div className="addgame-empty">{tab === "suggested" ? t("Nothing new found. Try Browse files.") : t("No folders or launchable files here.")}</div>
          )}
          {rows.map((r, n) => (
            <button
              key={r.key}
              type="button"
              className={`addgame-row ${n === i ? "is-focused" : ""} ${added.has(r.key) ? "is-added" : ""}`}
              onClick={() => {
                setIndex(n);
                r.pick();
              }}
            >
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round">
                {KIND_ICON[r.kind]}
              </svg>
              <span className="addgame-text">
                <span className="addgame-name">{r.name}</span>
                {r.sub && <span className="addgame-sub">{r.sub}</span>}
              </span>
              {added.has(r.key) && <span className="addgame-badge">{t("Added")}</span>}
            </button>
          ))}
        </SetupScroll>
      </motion.div>
    </motion.div>
  );
}

/** The Add app dialog's tabs, LT/RT going left and right through them. */
const APP_TABS = ["installed", "sites", "files"] as const;
type AppTab = (typeof APP_TABS)[number];

/**
 * Adding to the Apps tab: apps from the Start menu (programs, Microsoft Store apps, sites
 * installed from a browser), a site that opens in a window of its own, or any program or
 * shortcut picked from the file system.
 */
export function AddApp({ onClose, inputPriority = Layer.modal }: { onClose: () => void; inputPriority?: number }) {
  const [tab, setTab] = useState<AppTab>("installed");
  const [choices, setChoices] = useState<AppChoice[] | null>(null);
  const [listing, setListing] = useState<Listing | null>(null);
  const [index, setIndex] = useState(0);
  const [added, setAdded] = useState<Set<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const list = useRef<HTMLDivElement>(null);

  useEffect(() => {
    api.appChoices().then(setChoices).catch(() => setChoices([]));
    api.listDir(null).then(setListing).catch(() => {});
  }, []);

  type Row = { key: string; name: string; sub?: string; icon?: string | null; color?: string | null; kind: PickEntry["kind"] | "app"; pick: () => void };
  const sub = (c: AppChoice) =>
    c.kind === "site" ? new URL(c.target).hostname.replace(/^www\./, "") : c.kind === "web" ? t("Website") : c.kind === "store" ? t("Microsoft Store") : t("Program");
  // Sites a browser installed are in the Start menu: they're with the installed apps.
  const rows: Row[] =
    tab === "files"
      ? visibleEntries(listing).map((e) => ({
          key: e.path,
          name: e.name,
          sub: e.size ? size(e.size) : undefined,
          kind: e.kind,
          pick: () => (PICKABLE.has(e.kind) ? void addFile(e.path, e.name) : void open(e.path)),
        }))
      : (choices ?? [])
          .filter((c) => (tab === "sites") === (c.kind === "site"))
          .map((c) => ({ key: c.target, name: c.name, sub: sub(c), icon: c.icon, color: c.color, kind: c.kind === "site" ? "url" : "app", pick: () => void add(c) }));
  const i = Math.min(index, Math.max(0, rows.length - 1));
  useScreenEntry(`${tab}:${listing?.path ?? ""}`, list);
  useScrollFocus(list, `${tab}:${listing?.path}:${i}`);

  async function open(path: string | null, back = false) {
    try {
      const next = await api.listDir(path);
      setListing(next);
      // Going up returns the cursor to the folder we came out of.
      const from = back ? listing?.path : null;
      setIndex(from ? Math.max(0, visibleEntries(next).findIndex((e) => e.path === from)) : 0);
    } catch (e) {
      toast(errorText(e), "warn");
    }
  }

  async function adding(key: string, name: string, run: () => Promise<Game[]>) {
    if (busy || added.has(key)) return;
    setBusy(true);
    try {
      useStore.setState({ games: await run() });
      setAdded((s) => new Set(s).add(key));
      toast(t("Added {name} to Apps", { name }), "good");
    } catch (e) {
      toast(errorText(e), "warn");
    } finally {
      setBusy(false);
    }
  }
  const add = (c: AppChoice) => adding(c.target, c.name, () => api.addApp(c.target));
  const addFile = (path: string, name: string) => adding(path, name.replace(/\.(exe|lnk|url|bat|cmd)$/i, ""), () => api.addAppFile(path));

  const switchTab = (d: number) => {
    const next = APP_TABS[APP_TABS.indexOf(tab) + d];
    if (!next) return "edge" as const;
    setTab(next);
    setIndex(0);
  };

  const inFolder = tab === "files" && !!listing?.path;
  useInput(
    (a) => {
      if (busy) return "silent";
      switch (a) {
        case "up":
          return i > 0 ? setIndex(i - 1) : "edge";
        case "down":
          return i < rows.length - 1 ? setIndex(i + 1) : "edge";
        case "lb":
          return switchTab(-1);
        case "rb":
          return switchTab(1);
        case "a":
          rows[i]?.pick();
          return;
        case "b":
          if (inFolder) return void open(listing!.parent, true);
          return onClose();
        case "y":
          if (inFolder) void open(null, true);
          return;
        default:
          return "silent";
      }
    },
    inputPriority,
  );
  const focused = rows[i];
  const hints: Hint[] = [
    ["a", focused && (focused.kind === "dir" || focused.kind === "drive" || focused.kind === "place") ? "Open" : "Add"],
    [["lb", "rb"], "Tabs"],
    ["b", inFolder ? "Up" : "Close"],
  ];
  if (inFolder) hints.push(["y", "Top"]);
  useHints(hints, inputPriority);

  const where =
    tab === "installed"
      ? t("Apps in your Start menu that aren't in Aster yet")
      : tab === "sites"
        ? t("Sites that open in a window of their own, like an app")
        : listing?.path ?? t("Pick a place to start. Folders and launchable files only");
  const loading = tab !== "files" && choices === null;

  return (
    <motion.div className="keyflow addgame-overlay" {...backdropDismiss(() => { if (!busy) onClose(); })} initial={{ opacity: 0 }} animate={{ opacity: 1 }}>
      <motion.div className="keyflow-card addgame" initial={{ opacity: 0, y: 24, scale: 0.98 }} animate={{ opacity: 1, y: 0, scale: 1 }} transition={{ duration: 0.5, ease }} role="dialog" aria-modal="true" aria-label={t("Add an app")}>
        <h2 className="keyflow-title">{t("Add an app")}</h2>
        <PickerTabs tabs={APP_TABS} value={tab} onSelect={(id) => switchTab(APP_TABS.indexOf(id) - APP_TABS.indexOf(tab))}
          label={(id) => t(id === "installed" ? "Installed apps" : id === "sites" ? "Websites" : "Browse files")} />
        <div className="addgame-where">{where}</div>
        <SetupScroll className="addgame-list" frameClassName="is-panel-list" viewportRef={list} label={t("Browse files")}>
          {loading && (
            <div className="addgame-empty">
              <AsterLoader caption={t("Looking for apps…")} />
            </div>
          )}
          {!loading && rows.length === 0 && <div className="addgame-empty">{tab === "files" ? t("No folders or launchable files here.") : t("Nothing new found.")}</div>}
          {rows.map((r, n) => (
            <button
              key={r.key}
              type="button"
              className={`addgame-row ${n === i ? "is-focused" : ""} ${added.has(r.key) ? "is-added" : ""}`}
              onClick={() => {
                setIndex(n);
                r.pick();
              }}
            >
              {tab === "files" ? (
                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round">
                  {KIND_ICON[r.kind]}
                </svg>
              ) : (
                <span className="addgame-icon" style={{ "--tile": r.color ?? undefined } as React.CSSProperties}>
                  <Img
                    srcs={r.icon ? [r.icon] : []}
                    trim
                    fallback={
                      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round">
                        {KIND_ICON[r.kind]}
                      </svg>
                    }
                  />
                </span>
              )}
              <span className="addgame-text">
                <span className="addgame-name">{r.name}</span>
                {r.sub && <span className="addgame-sub">{r.sub}</span>}
              </span>
              {added.has(r.key) && <span className="addgame-badge">{t("Added")}</span>}
            </button>
          ))}
        </SetupScroll>
      </motion.div>
    </motion.div>
  );
}
