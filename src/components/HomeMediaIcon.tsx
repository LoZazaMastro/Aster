import { AsterIcon } from "./AsterIcon";
import { SourceIcon } from "./Glyph";
import { SHORTCUT_PREFIX, ShortcutGlyph, useShortcutIcons } from "./ShortcutGlyph";
import gamePassLogo from "../assets/game-pass.svg";

const glyphs = import.meta.glob("../assets/shortcuts/*.svg", { eager: true, query: "?url", import: "default" }) as Record<string, string>;

const shortcuts: Record<string, string> = {
  collection: "folder", video: "streaming",
  playlist: "playlist", folderOpen: "folder-open", folderHeart: "folder-heart", folderStar: "folder-star",
  folderCode: "folder-code", folderBolt: "folder-bolt", folderSearch: "folder-search", folderShare: "folder-share",
};

export function HomeMediaIcon({ kind }: { kind: string }) {
  const custom = kind.startsWith(SHORTCUT_PREFIX);
  const catalogue = useShortcutIcons(custom);
  if (custom) {
    const icon = catalogue?.[kind.slice(SHORTCUT_PREFIX.length)];
    return icon ? <ShortcutGlyph icon={icon} /> : <AsterIcon name="collection" />;
  }
  if (kind === "xbox") return <SourceIcon source="xbox" />;
  const glyph = kind === "gamepass" ? gamePassLogo : glyphs[`../assets/shortcuts/${shortcuts[kind]}.svg`];
  return glyph ? <span className={kind === "gamepass" ? "home-media-glyph home-media-gamepass" : "home-media-glyph"} style={{ maskImage: `url(${JSON.stringify(glyph)})` }} aria-hidden="true" />
    : <AsterIcon name={kind} />;
}