import type { ButtonHTMLAttributes, HTMLAttributes, ReactNode } from "react";
import { ShelfRail } from "./ShelfRail";

/*
 * The rows of a music Home, shared by the Spotify Home and the local Music Home so the two are
 * drawn by the same markup and the same styles (music-provider.css, home-shelf.css) and can
 * never drift apart: a category title over a row of tiles, each tile a cover (or a round
 * portrait) with its title and a second line under it.
 */

/** A category of a music Home: its title over a row of tiles. */
export function MusicShelfSection({ title, focusKey, onNearEnd, railClassName = "spotify-shelf", className = "", children, ...props }: {
  title: string;
  focusKey: unknown;
  onNearEnd?: () => void;
  railClassName?: string;
  children: ReactNode;
} & Omit<HTMLAttributes<HTMLElement>, "title" | "children">) {
  return <section className={"music-provider-result-group spotify-section" + (className ? " " + className : "")} aria-label={title} {...props}>
    <h2>{title}</h2>
    <ShelfRail homeLayout className={railClassName} focusKey={focusKey} onNearEnd={onNearEnd}>{children}</ShelfRail>
  </section>;
}

/** The picture of a tile: a square cover or, for an artist, a round portrait. */
export function MusicShelfArt({ portrait = false, awaiting = false, children }: { portrait?: boolean; awaiting?: boolean; children?: ReactNode }) {
  return <span className={"music-provider-item-art" + (portrait ? " spotify-portrait" : "") + (awaiting ? " is-awaiting-art" : "")} aria-hidden="true">
    {children}
    <span className="cover-gloss" /><span className="cover-shine" />
  </span>;
}

/** A tile of a music Home row. Every tile keeps its second line, so a row has one height. */
export function MusicShelfTile({ kind, focused = false, fresh = false, art, title, subtitle, className = "", ...props }: {
  kind?: string;
  focused?: boolean;
  fresh?: boolean;
  art: ReactNode;
  title: ReactNode;
  subtitle?: ReactNode;
} & Omit<ButtonHTMLAttributes<HTMLButtonElement>, "title">) {
  return <button type="button" data-music-kind={kind}
    className={"aster-row music-provider-item" + (focused ? " is-focused" : "") + (fresh ? " is-new" : "") + (className ? " " + className : "")} {...props}>
    {art}
    <strong>{title}</strong>
    <small>{subtitle || " "}</small>
  </button>;
}
