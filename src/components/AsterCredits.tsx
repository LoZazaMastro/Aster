import { useLayoutEffect, useRef, useState } from "react";
import { motion } from "motion/react";
import { DEFAULT_ACCENT } from "../aster";
import { api } from "../api";
import { t } from "../i18n";
import { Layer, useInput } from "../input";
import { usePanelEntry } from "../panelMotion";
import { useStore } from "../store";
import { useScrollFocus } from "../hooks";
import { AccentedAsterLogo } from "./AccentedAsterLogo";
import { SetupScroll } from "./SetupScroll";
import { SetupAction } from "./SetupAction";
import { useHints } from "./Hints";
import "./aster-credits.css";

/** One project, opened with A or a click. Names stay as their authors wrote them; only a description of ours is translated. */
type Project = { name: string; href?: string; translated?: () => string };
/** One line of the credits: its projects side by side, then who made them. */
type Credit = { projects: readonly Project[]; by?: string };
const project = (name: string, href?: string, translated?: () => string): Project => ({ name, href, translated });
const creator = "https://github.com/LoZazaMastro";
const lozaza = (name: string, repository: string): Credit => ({ projects: [project(name, `https://github.com/LoZazaMastro/${repository}`)], by: "LoZazaMastro" });

// Andrea, 17 Dec: every project is a link the pad can reach, also along its own line; no license names here
// (CREDITS.md keeps them). The installer's contents, what Aster downloads later and what it only connects to stay apart.
const groups: readonly { title: string; items: readonly Credit[] }[] = [
  { title: "Acknowledgments", items: [
    lozaza("Playhub", "Playhub"),
    { projects: [project("Mantel", "https://github.com/jarto666/mantel")], by: "jarto666" },
    { projects: [project("Gamescope", "https://github.com/ValveSoftware/gamescope")], by: "Valve" },
  ] },
  { title: "Features and assets", items: [
    lozaza("Now Playing", "Now-Playing"),
    lozaza("Stremio Plus", "Stremio-Plus"),
    lozaza("Playhub Artworks", "Playhub-Artworks"),
    lozaza("Launch Curtain", "Launch-Curtain"),
    lozaza("News", "News"),
    lozaza("Shortcuts", "Shortcuts"),
    lozaza("Playhub Metadata", "Playhub-Metadata"),
    lozaza("TrailerHero", "TrailerHero"),
    lozaza("Playhub Notifications", "Playhub-Notifications"),
    lozaza("Playhub Surround", "Playhub-Surround"),
    { projects: [project("ThemeDeck for Windows", "https://github.com/LoZazaMastro/ThemeDeck-Windows")], by: "BrenticusMaximus · LoZazaMastro" },
  ] },
  { title: "Libraries and data", items: [
    { projects: [project("HowLongToBeat", "https://howlongtobeat.com/"), project("HLTB Dataset", "https://github.com/johagan94/hltb-dataset-plugin")], by: "HowLongToBeat · johagan94" },
    { projects: [project("SDL3", "https://github.com/libsdl-org/SDL"), project("librqbit", "https://github.com/ikatson/rqbit"), project("Lofty", "https://github.com/Serial-ATA/lofty-rs")],
      by: "Sam Lantinga · Igor Katson · Serial-ATA" },
    { projects: [project("librespot", "https://github.com/librespot-org/librespot"), project("wasapi-rs", "https://github.com/HEnquist/wasapi-rs"), project("Symphonia", "https://github.com/pdeljanov/Symphonia")],
      by: "Librespot Org · Henrik Enquist · Philip Deljanov" },
    { projects: [project("Aurelia", "https://github.com/Drackrath/Aurelia"), project("launchme", "https://github.com/uxandai/launchme")], by: "Drackrath · uxandai" },
    { projects: [project("Efxlve Launcher", "https://github.com/efxlve/efxlve_launcher")], by: "efxlve · YoobieRE · Optima" },
    { projects: [project("Maxima", "https://github.com/ArmchairDevelopers/Maxima")], by: "ArmchairDevelopers · battledash · headassbtw" },
    { projects: [project("sevenz-rust2", "https://github.com/hasenbanck/sevenz-rust"), project("chd", "https://github.com/SnowflakePowered/chd-rs"), project("tauri-plugin-libmpv", "https://github.com/nini22P/tauri-plugin-libmpv")],
      by: "hasenbanck · Ronny Chan · nini22P" },
    { projects: [project("three.js", "https://threejs.org/"), project("audible-visuals", "https://github.com/soniaboller/audible-visuals"), project("Kodi", "https://github.com/xbmc/xbmc")],
      by: "three.js authors · Sonia Boller · Team Kodi" },
    { projects: [project("marked", "https://github.com/markedjs/marked"), project("Motion", "https://motion.dev/"), project("Zustand", "https://github.com/pmndrs/zustand")],
      by: "Christopher Jeffrey · Matt Perry · Paul Henschel" },
    { projects: [project("LiteDB", "https://github.com/litedb-org/LiteDB"), project("UplayLibrary", "https://github.com/JosefNemec/PlayniteExtensions"),
      project("YamlDotNet", "https://github.com/aaubry/YamlDotNet"), project("protobuf-net", "https://github.com/protobuf-net/protobuf-net")],
      by: "Mauricio David · Josef Nemec · Antoine Aubry · Marc Gravell" },
    { projects: [project("Tabler Icons", "https://tabler.io/icons"), project("QRCode Generator", "https://github.com/kazuhikoarase/qrcode-generator")], by: "Paweł Kuna · Kazuhiko Arase" },
    { projects: [project("Input Prompts", "https://kenney.nl/assets/input-prompts"), project("Simple Icons", "https://simpleicons.org/")], by: "Kenney · Simple Icons" },
    { projects: [project("Google Sans Flex", "https://fonts.google.com/specimen/Google+Sans+Flex"), project("Noto Color Emoji", "https://github.com/googlefonts/noto-emoji")], by: "Google" },
    { projects: [project("Spotifast", "https://github.com/crmne/spotifast"), project("Steamcord", "https://github.com/Necrosiak/Steamcord"), project("Achievements", "https://github.com/PSerban93/Achievements")],
      by: "Carmine Paolino · Necrosiak · JokerVerse" },
    { projects: [project("Open-Meteo", "https://open-meteo.com/"), project("PCGamingWiki", "https://www.pcgamingwiki.com/")] },
    { projects: [project("BgUtils", "https://github.com/LuanRT/BgUtils")], by: "LuanRT" },
    { projects: [project("Retroscrappy", "https://github.com/RetroboxProject/retroscrappy")], by: "RetroboxProject" },
    { projects: [project("Arc", "https://github.com/ozaimoglu/arc"), project("RomMeta", "https://github.com/divanikus/rom-meta"), project("Comet", "https://github.com/imLinguin/comet")],
      by: "Arc contributors · divanikus · imLinguin" },
    { projects: [project("Lutris", "https://github.com/lutris/lutris")], by: "Lutris team" },
    { projects: [project("Deezer", "https://www.deezer.com/"), project("TheAudioDB", "https://www.theaudiodb.com/"), project("MusicBrainz", "https://musicbrainz.org/")] },
    { projects: [project("Wikimedia Commons", "https://commons.wikimedia.org/"), project("Wikipedia", "https://www.wikipedia.org/"), project("Wikidata", "https://www.wikidata.org/")] },
  ] },
  { title: "Bundled software", items: [
    { projects: [project("FFmpeg", "https://ffmpeg.org/"), project("yt-dlp", "https://github.com/yt-dlp/yt-dlp"), project("QuickJS-NG", "https://github.com/quickjs-ng/quickjs")] },
    { projects: [project("mpv", "https://mpv.io/"), project("libmpv-wrapper", "https://github.com/nini22P/libmpv-wrapper"), project("7-Zip", "https://www.7-zip.org/")],
      by: "mpv · nini22P · Igor Pavlov" },
    { projects: [project("libvirtualgamepad", "https://github.com/Nonary/libvirtualgamepad"), project("Vibepollo", "https://github.com/Nonary/Vibepollo"),
      project("usbip-win2", "https://github.com/vadimgrn/usbip-win2"), project("VIIPER", "https://github.com/Alia5/VIIPER")],
      by: "Chase Payne · Nonary · Vadym Hrynchyshyn · Alia5" },
    { projects: [project("Cemu 2.6, Aster build", "https://github.com/cemu-project/Cemu", () => t("Cemu 2.6, Aster build"))], by: "Team Cemu" },
  ] },
  { title: "Downloadable components", items: [
    { projects: [project("Xenia Canary game patches", "https://github.com/xenia-canary/game-patches")] },
    { projects: [project("xbased", "https://github.com/crazyriddler/xbased"), project("xemu", "https://xemu.app/")], by: "crazyriddler · hakuX · xemu" },
  ] },
  { title: "Integrations", items: [
    { projects: [project("Nile", "https://github.com/imLinguin/nile")], by: "imLinguin" },
    { projects: [project("AMD ADLX", "https://gpuopen.com/adlx/"), project("WebView2", "https://developer.microsoft.com/microsoft-edge/webview2/")], by: "AMD · Microsoft" },
  ] },
  { title: "Emulation", items: [
    { projects: [project("RetroAchievements", "https://retroachievements.org/"), project("RPCS3", "https://rpcs3.net/")] },
    { projects: [project("Libretro assets", "https://github.com/libretro/retroarch-assets")], by: "Libretro" },
    { projects: [project("RetroBIOS", "https://github.com/Abdess/retrobios")], by: "Abdess" },
  ] },
] as const;

/** The pad's map: row 0 is the creator beside the logo, then one row per credit line that has links. */
const lines = groups.flatMap(({ items }) => items);
const grid: string[][] = [[creator]];
const lineRow = lines.map(({ projects }) => {
  const links = projects.flatMap(({ href }) => href ? [href] : []);
  if (!links.length) return -1;
  grid.push(links);
  return grid.length - 1;
});
type Spot = { row: number; col: number };
const same = (a: Spot, b: Spot) => a.row === b.row && a.col === b.col;

export function AsterCredits({ version, onClose }: { version: string; onClose: () => void }) {
  const animateEntry = usePanelEntry();
  const accent = useStore((state) => state.settings?.aster?.accent) ?? DEFAULT_ACCENT;
  const scroll = useRef<HTMLDivElement>(null);
  const buttons = useRef(new Map<string, HTMLButtonElement>());
  const [spot, setSpot] = useState<Spot>({ row: 0, col: 0 });
  // Where the pad was in the list when it went to the creator, and the column kept while moving up and down.
  const lastInList = useRef<Spot>({ row: 1, col: 0 });
  const column = useRef(0);
  const open = (href: string) => void api.openUrl(href).catch(() => {});
  const key = ({ row, col }: Spot) => `${row}:${col}`;
  const focus = (next: Spot) => {
    const target = buttons.current.get(key(next));
    if (!target) return "edge" as const;
    if (next.row > 0) lastInList.current = next;
    setSpot(next);
    target.focus({ preventScroll: true });
  };
  const linkProps = (at: Spot) => ({
    ref: (button: HTMLButtonElement | null) => { if (button) buttons.current.set(key(at), button); else buttons.current.delete(key(at)); },
    focused: same(spot, at),
    onFocus: () => {
      if (at.row > 0) lastInList.current = at;
      column.current = at.col;
      setSpot(at);
    },
    onClick: () => open(grid[at.row][at.col]),
  });
  useLayoutEffect(() => { buttons.current.get("0:0")?.focus({ preventScroll: true }); }, []);
  useScrollFocus(scroll, key(spot));
  useInput((action) => {
    if (action === "b") return onClose();
    if (action === "a") return open(grid[spot.row][spot.col]);
    if (action !== "left" && action !== "right" && action !== "up" && action !== "down") return "silent";
    // Narrow screens put the logo above the list, so the creator is reached going up instead of left.
    const stacked = window.matchMedia("(max-width: 680px), (orientation: portrait)").matches;
    const { row, col } = spot;
    const vertical = (to: number) => {
      if (to < 1 || to >= grid.length) return "edge" as const;
      return focus({ row: to, col: Math.min(column.current, grid[to].length - 1) });
    };
    if (row === 0) {
      if (action === "right" && !stacked || action === "down" && stacked) return focus(lastInList.current);
      return "edge";
    }
    if (action === "left") {
      if (col > 0) { column.current = col - 1; return focus({ row, col: col - 1 }); }
      return stacked ? "edge" : focus({ row: 0, col: 0 });
    }
    if (action === "right") {
      if (col + 1 >= grid[row].length) return "edge";
      column.current = col + 1;
      return focus({ row, col: col + 1 });
    }
    if (action === "up" && row === 1) return stacked ? focus({ row: 0, col: 0 }) : "edge";
    return vertical(row + (action === "up" ? -1 : 1));
  }, Layer.modal);
  useHints([["a", "Open"], ["b", "Back"]], Layer.modal);
  return <motion.section className="aster-credits" role="dialog" aria-modal="true" aria-label={t("Credits")}
    initial={animateEntry ? { opacity: 0, y: 9 } : false} animate={{ opacity: 1, y: 0 }} transition={{ duration: animateEntry ? .24 : 0 }}>
    <div className="aster-credits-brand">
      <AccentedAsterLogo className="aster-credits-logo" accent={accent} alt="" large />
      <p className="aster-credits-version">Aster{version && ` ${version}`}</p>
      <div className="aster-credits-creator">
        <SetupAction compact {...linkProps({ row: 0, col: 0 })}>LoZazaMastro</SetupAction>
        <span>{t("Development and design")}</span>
      </div>
    </div>
    <SetupScroll className="aster-credits-reading" frameClassName="is-panel-list" viewportRef={scroll} label={t("Credits")}>
      <div className="aster-credits-body">
        <h2>{t("Credits")}</h2>
        {groups.map((group) => <section key={group.title}>
          <h3>{t(group.title)}</h3>
          {group.items.map((line) => {
            const row = lineRow[lines.indexOf(line)];
            let col = 0;
            return <div key={line.projects.map(({ name }) => name).join("|")} className="aster-credit">
              <span className="aster-credit-projects">
                {line.projects.map(({ name, href, translated }, index) => <span key={name} className="aster-credit-project">
                  {index > 0 && <span className="aster-credit-dot" aria-hidden="true">·</span>}
                  {href ? <SetupAction compact {...linkProps({ row, col: col++ })}>{translated?.() ?? name}</SetupAction> : <strong>{name}</strong>}
                </span>)}
              </span>
              {line.by && <span className="aster-credit-by">{line.by}</span>}
            </div>;
          })}
        </section>)}
      </div>
    </SetupScroll>
  </motion.section>;
}
