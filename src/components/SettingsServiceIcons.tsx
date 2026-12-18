import { siAmd } from "simple-icons";
import gamePass from "../assets/game-pass.svg";
import retroAchievements from "../assets/retroachievements-gray.webp";
import rpcs3 from "../assets/rpcs3.svg";
import type { Source } from "../types";
import { AsterIcon } from "./AsterIcon";
import { SourceIcon } from "./Glyph";

const stores = new Set<string>(["steam", "xbox", "epic", "gog", "amazon", "ubisoft", "ea", "battlenet", "itch"] satisfies Source[]);
const media = new Set(["stremio", "spotify", "youtubeMusic", "discord"]);
const masks: Readonly<Record<string, string>> = {
  gamepass: gamePass,
  "cover-game-pass": gamePass,
  "retro-achievements": retroAchievements,
};

export function hasSettingsServiceIcon(service: string) {
  return stores.has(service) || media.has(service) || Object.hasOwn(masks, service) || service === "rpcs3-trophies" || service === "amd";
}

export function SettingsServiceIcon({ service, className }: { service: string; className?: string }) {
  if (!hasSettingsServiceIcon(service)) return null;
  const mask = masks[service];
  return <span className={className} data-settings-brand={service} aria-hidden="true"
    style={{ display: "block", width: "100%", aspectRatio: 1 }}>
    {stores.has(service) ? <SourceIcon source={service as Source} />
      : media.has(service) ? <AsterIcon name={service} />
        : mask ? <span style={{ display: "block", width: "100%", height: "100%", background: "currentColor",
          maskImage: `url(${JSON.stringify(mask)})`, maskRepeat: "no-repeat", maskSize: "contain", maskPosition: "center" }} />
          : service === "amd" ? <svg viewBox="0 0 24 24" fill="currentColor"><path d={siAmd.path} /></svg>
            : <img src={rpcs3} alt="" style={{ display: "block", width: "100%", height: "100%", objectFit: "contain" }} />}
  </span>;
}
