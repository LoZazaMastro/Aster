import { useEffect, useRef, useState } from "react";
import { cinemaPosterCacheName, type CinemaItem } from "../cinemaState";
import { CINEMETA, getMeta, safeMediaUrl, stremioArtwork } from "../stremio";
import { isTauri } from "../api";
import { invoke } from "@tauri-apps/api/core";

/** Images stay addressable by title when the add-on rotates a signed poster URL. */
export function CinemaLibraryPoster({ item, profile }: { item: CinemaItem; profile: string }) {
  const holder = useRef<HTMLSpanElement>(null);
  const [visible, setVisible] = useState(false);
  const [src, setSrc] = useState("");
  const [retry, setRetry] = useState(0);
  const [status, setStatus] = useState<"loading" | "ready" | "missing">("loading");
  const loaded = useRef(false);
  const { id, type, poster, name } = item.meta;
  useEffect(() => {
    if (visible || !holder.current) return;
    const observer = new IntersectionObserver((entries) => {
      if (entries.some(entry => entry.isIntersecting)) { setVisible(true); observer.disconnect(); }
    }, { rootMargin: "700px" });
    observer.observe(holder.current);
    return () => observer.disconnect();
  }, [visible]);

  useEffect(() => {
    if (!visible) return;
    let objectUrl: string | undefined;
    const controller = new AbortController();
    let shown = false;
    const show = (value: string) => { if (!controller.signal.aborted) { shown = !!value; setSrc(value); } };
    const displayBlob = (blob: Blob) => {
      if (controller.signal.aborted) return;
      objectUrl = URL.createObjectURL(blob);
      show(objectUrl);
    };
    const load = async () => {
      const cache = await window.caches?.open(cinemaPosterCacheName(profile)).catch(() => undefined);
      // The tile's width in device pixels picks the provider's size; it is part of the key, so a poster
      // cached at an older, smaller size is fetched again at the size the tile needs.
      const pixels = Math.ceil((holder.current?.offsetWidth ?? 0) * (window.devicePixelRatio || 1));
      const size = new URL(stremioArtwork(poster, "poster", pixels) ?? "https://invalid/").pathname.match(/\/poster\/(\w+)\//)?.[1];
      const key = new URL(`/cinema-posters/${encodeURIComponent(type)}/${encodeURIComponent(id)}${size ? `?size=${size}` : ""}`, location.origin).href;
      if (!retry) {
        const cached = await cache?.match(key).catch(() => undefined);
        if (cached) { displayBlob(await cached.blob()); return; }
      } else await cache?.delete(key).catch(() => {});
      let address = stremioArtwork(poster, "poster", pixels);
      if (!address || retry) {
        const meta = await getMeta(item.addon ?? CINEMETA, { type, id, name }, true).catch(() => undefined);
        address = stremioArtwork(meta?.poster, "poster", pixels) ?? address;
      }
      if (!address || controller.signal.aborted) return;
      if (cache) {
        try {
          const response = isTauri
            ? new Response(await invoke<ArrayBuffer>("cinema_library_poster", { address }))
            : await fetch(address, { credentials: "omit", signal: controller.signal });
          if (response.ok && (isTauri || response.headers.get("content-type")?.startsWith("image/"))) {
            const blob = await response.blob();
            if (blob.size && blob.size <= 6 * 1024 * 1024 && !controller.signal.aborted) {
              displayBlob(blob);
              await cache.put(key, new Response(blob)).then(async () => {
                const keys = await cache.keys();
                await Promise.all(keys.slice(0, Math.max(0, keys.length - 160)).map(old => cache.delete(old)));
              }).catch(() => {});
              return;
            }
          }
        } catch { /* Let the provider serve the URL as a normal image. */ }
      }
      show(address);
    };
    const settle = () => { if (!controller.signal.aborted && !shown) setStatus("missing"); };
    void load().then(settle, () => { show(safeMediaUrl(poster) ?? ""); settle(); });
    const online = () => { if (!loaded.current) setRetry(value => value + 1); };
    window.addEventListener("online", online);
    return () => {
      window.removeEventListener("online", online);
      controller.abort();
      if (objectUrl) URL.revokeObjectURL(objectUrl);
    };
  }, [visible, profile, id, type, poster, name, item.addon, retry]);

  // Aster's loading wave until the poster has decoded, then a fade (cinema.css, .cinema-art).
  return <span ref={holder} className="cinema-library-art cinema-art" data-art={status}>
    {status === "missing" && <strong>{name}</strong>}
    {src && <img className={`cinema-art-image${status === "ready" ? " is-loaded" : ""}`} src={src} alt="" decoding="async" draggable={false}
      onLoad={() => { loaded.current = true; setStatus("ready"); }}
      onError={() => { loaded.current = false; setSrc(""); if (!retry) setRetry(1); else setStatus("missing"); }} />}
  </span>;
}
