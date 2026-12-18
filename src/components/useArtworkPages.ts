import { useCallback, useEffect, useRef, useState, type RefObject } from "react";
import type { ArtworkOption, ArtworkPage } from "../artworkFilters";
import { errorText } from "../i18n";

type Search = { key: string; request: (cursor?: string) => Promise<ArtworkPage>; cursor?: string; pending: boolean; done: boolean; seen: Set<string>; pages: Set<string>; options: ArtworkOption[] };
type Gallery = { key: string; options: ArtworkOption[]; loading: boolean; next: boolean; connected?: boolean; error?: string };

export function useArtworkPages(key: string | null, viewport: RefObject<HTMLDivElement | null>, request: (cursor?: string) => Promise<ArtworkPage>) {
  const [gallery, setGallery] = useState<Gallery>();
  const [sentinel, setSentinel] = useState<HTMLDivElement | null>(null);
  const session = useRef<Search | null>(null);
  const fetchPage = useRef(request);
  fetchPage.current = request;

  const more = useCallback(() => {
    const search = session.current;
    if (!search || search.pending || search.done) return;
    search.pending = true;
    setGallery({ key: search.key, options: search.options, loading: true, next: true });
    void search.request(search.cursor).then((page) => {
      if (session.current !== search) return;
      const repeated = !!page.fingerprint && search.pages.has("page:" + page.fingerprint);
      if (page.fingerprint) search.pages.add("page:" + page.fingerprint);
      const next = !repeated && page.next && !search.pages.has("next:" + page.next) ? page.next : undefined;
      if (next) search.pages.add("next:" + next);
      const additions = page.options.filter((item) => {
        const key = item.assetId ? "asset:" + item.assetId : item.url;
        const duplicate = search.seen.has(key) || search.seen.has(item.url);
        search.seen.add(key);
        search.seen.add(item.url);
        return !duplicate;
      });
      search.options = [...search.options, ...additions];
      search.cursor = next;
      search.done = !next;
      search.pending = false;
      setGallery({ key: search.key, options: search.options, loading: false, next: !search.done, connected: page.connected });
    }, (error) => {
      if (session.current !== search) return;
      search.pending = false;
      setGallery({ key: search.key, options: search.options, loading: false, next: true,
        error: errorText(error instanceof Error ? error.message : error) });
    });
  }, []);

  useEffect(() => {
    if (key === null) return;
    const search: Search = { key, request: fetchPage.current, pending: false, done: false, seen: new Set(), pages: new Set(), options: [] };
    session.current = search;
    more();
    return () => { if (session.current === search) session.current = null; };
  }, [key, more]);

  const visible = gallery?.key === key ? gallery : undefined;
  useEffect(() => {
    if (!sentinel || !viewport.current || !visible?.next || visible.loading || visible.error) return;
    const observer = new IntersectionObserver(([entry]) => { if (entry?.isIntersecting) more(); },
      { root: viewport.current, rootMargin: "0px 0px 180px" });
    observer.observe(sentinel);
    return () => observer.disconnect();
  }, [key, more, sentinel, viewport, visible]);

  return { gallery: visible, more, setSentinel };
}
