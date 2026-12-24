import { AsterSearching } from "./AsterSearching";
import { AsterLoader } from "./AsterLoader";
import { backdropDismiss } from "./backdropDismiss";
import { AnimatePresence, motion } from "motion/react";
import { useId, useRef, useState } from "react";
import { api, toSrc } from "../api";
import { artworkProviderChoices } from "../asterApi";
import { artworkDimensionsLabel, artworkPreviewSources, artworkProportions, artworkSources, preferredArtworkSource, sourceSupports, type ArtworkOption, type ArtworkProvider, type ArtworkSize } from "../artworkFilters";
import { useGridColumns, useScrollFocus } from "../hooks";
import { errorText, language, t } from "../i18n";
import { Layer, useInput } from "../input";
import { useScreenEntry } from "../motion";
import { useStore } from "../store";
import type { Game } from "../types";
import { AsterIcon } from "./AsterIcon";
import { AsterSearchField } from "./AsterSearchField";
import { artworkAuthor, ArtworkPreview, type ArtworkPreviewImage } from "./ArtworkPreview";
import { ArtworkSourcesSettings } from "./ArtworkSourcesSettings";
import { FolderPicker } from "./FolderPicker";
import { useHints, type Hint } from "./Hints";
import { Img } from "./Img";
import { InlineKeyboard } from "./InlineKeyboard";
import { SetupAction } from "./SetupAction";
import { SetupScroll } from "./SetupScroll";
import { useArtworkPages } from "./useArtworkPages";
import "./curtain-backdrop.css";
import "./art-saved.css";

type Props = { game: Game; current?: string; apply: (src: string | null) => Promise<void>; onClose: () => void };
type Focus = "search" | "provider" | "gallery";
type Tile = { id: string; label: string; images: string[]; source?: string | null; choice?: ArtworkOption; size?: ArtworkSize };
const priority = Layer.modal + 1;
const providers = artworkSources.filter(({ id }) => sourceSupports(id, "hero"));

export function CurtainBackdropPicker({ game, current, apply, onClose }: Props) {
  const preferred = useStore((s) => s.settings?.aster?.artworkSources?.hero);
  const hasSteamGridDbKey = useStore((s) => !!s.settings?.steamgriddbKey?.trim());
  const [provider, setProvider] = useState<ArtworkProvider>(() => {
    const source = providers.find(({ id }) => id === preferredArtworkSource(preferred))?.id ?? "steamgriddb";
    return source === "steamgriddb" && !hasSteamGridDbKey ? "launchbox" : source;
  });
  const [draft, setDraft] = useState(game.name);
  const [request, setRequest] = useState(() => ({ title: game.name, sequence: 0 }));
  const [status, setStatus] = useState("");
  const [pending, setPending] = useState(false);
  const saving = useRef(false);
  const [focus, setFocus] = useState<Focus>("search");
  const [tile, setTile] = useState(0);
  const [sourceIndex, setSourceIndex] = useState<number>();
  const [typing, setTyping] = useState(false);
  const [browse, setBrowse] = useState(false);
  const [credentials, setCredentials] = useState(false);
  const [preview, setPreview] = useState<Tile>();
  const [loadedSize, setLoadedSize] = useState<Record<string, ArtworkSize>>({});
  const titleId = useId();
  const sourceListId = useId();
  const field = useRef<HTMLInputElement>(null);
  const grid = useRef<HTMLDivElement>(null);
  const tileButtons = useRef(new Map<string, HTMLButtonElement>());
  const columns = useGridColumns(grid, sourceIndex === undefined && !browse);
  const pickerContent = useScreenEntry<HTMLElement>(browse || credentials || preview ? null : sourceIndex === undefined ? "gallery" : "sources");
  const steamNeedsKey = provider === "steamgriddb" && !hasSteamGridDbKey;
  const galleryKey = steamNeedsKey ? null : JSON.stringify([game.id, provider, request.title, request.sequence]);
  const { gallery, more, setSentinel } = useArtworkPages(galleryKey, grid, async (cursor) => {
    if (provider !== "steamgriddb") return artworkProviderChoices(provider, "hero", request.title, language(), undefined, cursor,
      game.emulationAssociationPlatform ?? game.emulationPlatform ?? (game.kind === "app" ? undefined : "windows"));
    return api.artChoices(game.id, "hero", false, undefined, request.title, undefined, cursor);
  });
  const sourceAction = steamNeedsKey || gallery?.connected === false ? "SteamGridDB API" : null;
  const results = gallery?.options;
  const searching = !sourceAction && (!gallery || (gallery.loading && !gallery.options.length));
  const searchError = gallery?.error;
  const noArtwork = !!gallery && !gallery.next && !gallery.options.length;

  const sourceName = providers.find(({ id }) => id === provider)?.label ?? "SteamGridDB";
  const tiles: Tile[] = [
    { id: "local", label: t("Local image file"), images: [], source: undefined },
    { id: "original", label: t("Store art"), images: game.art.hero, source: null },
    ...(current ? [{ id: "current", label: t("Your image"), images: [current], source: current }] : []),
    ...(results ?? []).map((item, n) => ({
      id: `${provider}:${item.url}`, label: t("Background") + " " + (n + 1),
      images: artworkPreviewSources(item, provider === "steamgriddb"),
      source: item.url, choice: item,
      size: item.width && item.height ? { width: item.width, height: item.height } : undefined,
    })),
  ];
  const recordSize = (item: Tile, source: string, natural: ArtworkSize, cropped: boolean) => {
    const size = !cropped && item.choice && source !== toSrc(item.choice.url) && item.size ? item.size : natural;
    setLoadedSize((previous) => previous[item.id]?.width === size.width && previous[item.id]?.height === size.height
      ? previous : { ...previous, [item.id]: size });
  };
  const previewImage = preview && {
    sources: preview.choice ? [preview.choice.url] : preview.images,
    source: preview.choice ? preview.choice.sourceLabel ?? sourceName : undefined,
    dimensions: loadedSize[preview.id] ?? preview.size, hero: true,
    notes: preview.choice?.notes,
    author: preview.choice && provider === "steamgriddb" ? artworkAuthor(preview.choice.author?.name) : undefined,
  } satisfies ArtworkPreviewImage | undefined;
  const closePreview = () => {
    const id = preview?.id;
    setPreview(undefined);
    if (id) requestAnimationFrame(() => tileButtons.current.get(id)?.focus({ preventScroll: true }));
  };
  useScrollFocus(grid, focus === "gallery" ? tile : null);

  const search = (text: string, refresh = false) => {
    setTyping(false);
    const title = [...text.trim()].slice(0, 160).join("");
    if (!title || (!refresh && title === request.title && !searchError)) return;
    setDraft(title);
    setStatus("");
    setTile(0);
    setLoadedSize({});
    setRequest((previous) => ({ title, sequence: previous.sequence + 1 }));
  };
  const openSources = () => setSourceIndex(providers.findIndex(({ id }) => id === provider));
  const changeSource = (next: ArtworkProvider) => {
    setSourceIndex(undefined);
    setFocus("provider");
    if (next === provider) return;
    setStatus("");
    setTile(0);
    setLoadedSize({});
    setProvider(next);
  };

  async function activate(source: string | null | undefined) {
    if (source === undefined) return setBrowse(true);
    if (source === current || (!current && source === null)) return onClose();
    if (saving.current) return;
    saving.current = true;
    setPending(true);
    setStatus("");
    try { await apply(source); }
    catch (error) { setStatus(errorText(error)); }
    finally { saving.current = false; setPending(false); }
  }

  useInput((button) => {
    if (pending) return "silent";
    if (sourceIndex !== undefined) {
      if (button === "b") return setSourceIndex(undefined);
      if (button === "a") return changeSource(providers[sourceIndex].id);
      if (button === "up" || button === "down") {
        const next = sourceIndex + (button === "up" ? -1 : 1);
        return providers[next] ? setSourceIndex(next) : "edge";
      }
      return "silent";
    }
    if (button === "b") return onClose();
    if (button === "y") return openSources();
    if (button === "x" && sourceAction) return setCredentials(true);
    if (button === "menu" && focus === "gallery") return tiles[tile]?.images.length ? setPreview(tiles[tile]) : "edge";
    if (button === "a") {
      if (focus === "search") return setTyping(true);
      if (focus === "provider") return openSources();
      if (tiles[tile]) return void activate(tiles[tile].source);
      return "edge";
    }
    if (focus !== "gallery") {
      if (button === "left" || button === "right") {
        field.current?.blur();
        return setFocus(button === "left" ? "search" : "provider");
      }
      if (button === "down") {
        field.current?.blur();
        return setFocus("gallery");
      }
      return "edge";
    }
    if (button === "up" && tile < columns) return setFocus("search");
    const next = button === "down" ? Math.min(tiles.length - 1, tile + columns)
      : button === "up" ? tile - columns
      : button === "left" && tile % columns ? tile - 1
      : button === "right" && tile % columns < columns - 1 ? tile + 1 : tile;
    if (tiles[next] && tile !== next) return setTile(next);
    if ((button === "down" || button === "right") && gallery?.next) { more(); return "silent"; }
    return "edge";
  }, priority, !typing && !browse && !preview && !credentials);
  useHints([["a", focus === "search" && sourceIndex === undefined ? "Edit" : "Select"], ["y", "Source"],
    ...(focus === "gallery" && sourceIndex === undefined && tiles[tile]?.images.length ? [["menu", "Artwork preview"] as Hint] : []),
    ...(sourceAction && sourceIndex === undefined ? [["x", sourceAction] as Hint] : []),
    ["b", "Back"]], priority, !typing && !browse && !preview && !credentials);

  return <>
    {!browse && <motion.div className="curtain-backdrop-overlay aster-screen-enter" {...backdropDismiss(onClose)} inert={!!preview || credentials} initial={false} animate={{ opacity: 1 }}>
      <section ref={pickerContent} className="curtain-backdrop-popin" role="dialog" aria-modal="true" aria-labelledby={titleId}>
        <header><h2 id={titleId}>{t("Background artwork")}</h2></header>
        <div className="curtain-backdrop-search">
          <AsterSearchField ref={field} aria-label={t("Search artwork")} placeholder={t("Search artwork")} value={draft} maxLength={160}
            focused={focus === "search" && !typing && sourceIndex === undefined} disabled={pending}
            onFocus={() => setFocus("search")} onChange={(event) => setDraft(event.target.value)}
            submit={() => search(draft)} submitLabel={t("Search")} />
          <SetupAction compact focused={focus === "provider" && sourceIndex === undefined} disabled={pending}
            className="curtain-backdrop-source" aria-label={`${t("Source")}: ${sourceName}`}
            aria-expanded={sourceIndex !== undefined} aria-controls={sourceIndex !== undefined ? sourceListId : undefined}
            onFocus={() => setFocus("provider")} onClick={openSources}>
            {sourceName}
          </SetupAction>
        </div>
        {sourceIndex !== undefined ? <div className="curtain-backdrop-provider-list" id={sourceListId} role="group" aria-label={t("Artwork sources")}>
          {providers.map(({ id, label }, n) => <SetupAction key={id} compact focused={sourceIndex === n} aria-pressed={id === provider}
            onFocus={() => setSourceIndex(n)} onClick={() => changeSource(id)}>{label}</SetupAction>)}
        </div> : <>
          {(sourceAction || pending || status || searchError || searching || noArtwork) && <div className="curtain-backdrop-status-line">
            <p className="curtain-backdrop-status" role="status">
              {pending ? <AsterLoader delay={200} /> : status || searchError || (sourceAction
                ? t("Connect SteamGridDB in Settings to pick from thousands of covers, backgrounds and logos")
                : noArtwork ? t("No artwork found") : "")}
              <AnimatePresence>{!pending && !status && searching && <AsterSearching key="searching" caption={t("Searching…")} />}</AnimatePresence>
            </p>
            {sourceAction && <SetupAction compact onClick={() => setCredentials(true)}>{t("SteamGridDB API")}</SetupAction>}
            {searchError && <SetupAction compact onClick={more}>{t("Retry")}</SetupAction>}
          </div>}
          <SetupScroll label={t("Background artwork")} viewportRef={grid} className="curtain-backdrop-grid" frameClassName="is-panel-list">
            {tiles.map((item, n) => {
              const size = loadedSize[item.id];
              const naturalShape = provider === "steamgriddb" && !!item.choice;
              const author = naturalShape ? artworkAuthor(item.choice?.author?.name) : undefined;
              return <div key={item.id} className="artpick-entry curtain-backdrop-entry">
              <button type="button" className={`setting curtain-backdrop-tile${naturalShape ? " artpick-proportional" : ""}${focus === "gallery" && tile === n ? " is-focused" : ""}`}
                style={naturalShape ? artworkProportions(16 / 9, size ?? item.size) : undefined}
                ref={(node) => { if (node) tileButtons.current.set(item.id, node); else tileButtons.current.delete(item.id); }}
                aria-label={item.label} disabled={pending} onFocus={() => { setFocus("gallery"); setTile(n); }} onClick={() => void activate(item.source)}>
                <Img srcs={item.images} lazy className={naturalShape ? "artwork-proportional-img" : undefined}
                  hero={item.choice?.url ?? true} onLoad={(source, dimensions, cropped) => recordSize(item, source, dimensions, cropped)}
                  fallback={<AsterIcon name={item.id === "local" ? "collection" : item.id === "image-link" ? "link" : "layoutWide"} />} />
                {!item.choice && <span>{item.label}</span>}
              </button>
              {!!item.images.length && <button type="button" className="artpick-preview-button" aria-label={t("Artwork preview")} disabled={pending}
                onFocus={() => { setFocus("gallery"); setTile(n); }} onClick={() => setPreview(item)}>
                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" aria-hidden="true"><path d="M8 4H4v4m12-4h4v4M4 16v4h4m12-4v4h-4" /></svg>
              </button>}
              {size && <span className="artpick-dimensions">
                <span>{artworkDimensionsLabel(size)}</span>
                {author && <span className="artpick-author">{author}</span>}
              </span>}
            </div>;
            })}
            {gallery?.next && <div ref={setSentinel} style={{ gridColumn: "1 / -1", minHeight: 1 }}>
              {gallery.loading && !!gallery.options.length && <AsterLoader variant="block" delay={200} />}
            </div>}
          </SetupScroll>
        </>}
      </section>
    </motion.div>}
    <AnimatePresence>{preview && previewImage && <ArtworkPreview key={preview.id} image={previewImage} onClose={closePreview}
      onApply={() => { closePreview(); void activate(preview.source); }} />}</AnimatePresence>
    {credentials && <div className="curtain-backdrop-credentials"><ArtworkSourcesSettings onClose={() => {
      setCredentials(false);
      search(request.title, true);
    }} /></div>}
    {typing && <InlineKeyboard search field={field} value={draft} maxLength={160} onChange={setDraft}
      onCancel={() => setTyping(false)} onConfirm={search} />}
    {browse && <FolderPicker mode="image" title={t("Pick an image")} onDone={(path) => {
      setBrowse(false);
      if (path) void activate(path);
    }} />}
  </>;
}
