import { ScrollingDescription } from "./ScrollingDescription";
import { useEffect, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from "react";
import { Img } from "./Img";
import { getMusicAlbumAbout, getMusicArtistBio } from "../asterApi";
import { locale } from "../i18n";

/** The artist's description in the interface language, as on the local music artist pages.
 *  Andrea, 19 Dec: the Spotify artist page shows it too. `mbid` pins the artist when the files name one. */
export function ArtistDescription({ artist, mbid }: { artist: string; mbid?: string }) {
  const [bio, setBio] = useState<{ artist: string; language: string; mbid?: string; result: Awaited<ReturnType<typeof getMusicArtistBio>> }>();
  const language = locale();
  useEffect(() => {
    let current = true;
    void getMusicArtistBio(artist, language, mbid).then((result) => { if (current) setBio({ artist, language, mbid, result }); }, () => {});
    return () => { current = false; };
  }, [artist, language, mbid]);
  const summary = bio?.artist === artist && bio.language === language && bio.mbid === mbid ? bio.result : null;
  return <div className="music-bp-artist-bio" data-expanded={Boolean(summary?.description)}>
    <div>{summary?.description && <blockquote className="music-bp-artist-description" cite={summary.source} lang={summary.language}>
      <ScrollingDescription className="music-bp-bio-viewport" text={summary.description} />
    </blockquote>}</div>
  </div>;
}

/** A description without the service's closing line of links and licence. */
export const withoutCredits = (text: string) => text.split("\n").filter((line) => !/wikipedia\.org|creativecommons\.org/i.test(line)).join("\n").trim();

/** What the record is, under its artist: on every album page, whatever the source of the music (Andrea, 24 Dec). */
export function AlbumDescription({ album, artist }: { album: string; artist: string }) {
  const [about, setAbout] = useState<{ key: string; text: string; language: string }>();
  const language = locale();
  const key = JSON.stringify([album, artist, language]);
  useEffect(() => {
    let current = true;
    void getMusicAlbumAbout(album, artist, language).then((result) => {
      if (current && result?.description) setAbout({ key, text: result.description, language: result.language });
    }, () => {});
    return () => { current = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);
  return about?.key === key ? <p className="spotify-feature-description" lang={about.language}>{about.text}</p> : null;
}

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
