import { useRef, useState, type CSSProperties } from "react";
import { siDiscord, siFirefox, siGooglechrome, siNetflix, siNvidia, siPlex, siSpotify, siTwitch, siVlcmediaplayer, siWhatsapp } from "simple-icons";
import type { Game } from "../types";
import { accentForImage } from "../util";
import { Img } from "./Img";
import "./apps-backdrop.css";

const colors: Record<string, string> = {
  spotify: "#" + siSpotify.hex,
  youtube: "#ff0033",
  "youtube music": "#ff0033",
  discord: "#" + siDiscord.hex,
  netflix: "#" + siNetflix.hex,
  twitch: "#" + siTwitch.hex,
  "microsoft edge": "#0c9acf",
  "google chrome": "#" + siGooglechrome.hex,
  firefox: "#" + siFirefox.hex,
  "geforce now": "#" + siNvidia.hex,
  "xbox cloud gaming": "#107c10",
  "vlc media player": "#" + siVlcmediaplayer.hex,
  whatsapp: "#" + siWhatsapp.hex,
  plex: "#" + siPlex.hex,
  "plex htpc": "#" + siPlex.hex,
};

const hostBrand: Record<string, string> = {
  "spotify.com": "spotify",
  "open.spotify.com": "spotify",
  "youtube.com": "youtube",
  "music.youtube.com": "youtube music",
  "discord.com": "discord",
  "discordapp.com": "discord",
  "netflix.com": "netflix",
  "twitch.tv": "twitch",
  "play.geforcenow.com": "geforce now",
  "xbox.com": "xbox cloud gaming",
  "web.whatsapp.com": "whatsapp",
};

const neutral = "#4b5870";

function tileColor(color: string | null | undefined) {
  const hex = color?.match(/^#[0-9a-f]{6}$/i)?.[0];
  if (!hex) return undefined;
  const rgb = [1, 3, 5].map((index) => parseInt(hex.slice(index, index + 2), 16));
  return Math.max(...rgb) - Math.min(...rgb) > 20 ? hex : undefined;
}

function brandColor(app: Game) {
  const name = app.name.trim().toLowerCase().replace(/\s+/g, " ");
  const host = app.site?.toLowerCase().replace(/^www\./, "");
  return colors[name] ?? (host ? colors[hostBrand[host]] : undefined) ?? tileColor(app.color);
}

const palettes = new Map<string, Promise<string | null>>();

function sampleColor(src: string) {
  const known = palettes.get(src);
  if (known) return known;
  if (palettes.size >= 100) {
    const oldest = palettes.keys().next().value;
    if (oldest) palettes.delete(oldest);
  }
  const sample = accentForImage(src).catch(() => null);
  palettes.set(src, sample);
  return sample;
}

export function AppsBackdrop({ app }: { app?: Game }) {
  const id = app?.id;
  const current = useRef(id);
  current.current = id;
  const fixed = app && brandColor(app);
  const [sample, setSample] = useState<{ id: string; color: string }>();
  const color = fixed ?? (sample?.id === id ? sample?.color : undefined) ?? neutral;

  return <div className="apps-brand-backdrop" style={{ "--apps-brand-tint": color } as CSSProperties} aria-hidden="true">
    {app && !fixed && <Img key={app.id} srcs={app.art.icon} className="apps-brand-sample" onLoad={(src) => {
      void sampleColor(src).then((picked) => {
        if (picked && current.current === app.id) setSample({ id: app.id, color: picked });
      });
    }} />}
  </div>;
}
