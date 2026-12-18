import { useLayoutEffect, useRef, type ReactNode, type RefObject } from "react";
import { Img } from "./Img";

/** Full-page image behind a music page. `cover` blurs an album/playlist cover when no real background exists. */
export function ArtistBackdrop({ sources, viewport, variant = "artist" }: { sources: (string | null | undefined)[]; viewport: RefObject<HTMLDivElement | null>; variant?: "artist" | "background" | "cover" }) {
  const layer = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const scroll = viewport.current;
    const image = layer.current;
    if (!scroll || !image) return;
    const update = () => { image.style.translate = `0 -${scroll.scrollTop}px`; };
    update();
    scroll.addEventListener("scroll", update, { passive: true });
    return () => scroll.removeEventListener("scroll", update);
  }, [viewport]);
  return <div className="music-bp-collection-backdrop" data-collection={variant === "artist" ? "artist" : "remote"} data-backdrop={variant} aria-hidden="true">
    <div className="music-bp-artist-background" ref={layer}><Img srcs={sources.filter((src): src is string => !!src)} /></div>
  </div>;
}

export function ArtistHeader({ title, hasImage, children }: { title: string; hasImage: boolean; children: ReactNode }) {
  return <header className={`music-bp-collection music-bp-artist${hasImage ? " has-portrait" : ""}`}>
    <div className="music-bp-collection-copy"><h2>{title}</h2>{children}</div>
  </header>;
}
