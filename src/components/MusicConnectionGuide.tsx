import { t } from "../i18n";
import type { musicProviders } from "../musicProviders";
import { AsterIcon } from "./AsterIcon";
import "./music-account.css";

export type MusicConnectionProvider = keyof typeof musicProviders;

export const musicConnectionCopy = {
  spotify: {
    title: "Spotify Connect",
    intro: "Pair Aster with Spotify to control playback from another device.",
  },
  youtubeMusic: {
    title: "Connect YouTube Music",
    intro: "Sign in to YouTube Music in the Aster account window.",
  },
} as const;

export function MusicConnectionArtwork({ provider }: { provider: MusicConnectionProvider }) {
  if (provider === "spotify") return <div className="spotify-pairing-illustration" aria-hidden="true">
    <div className="spotify-pairing-phone">
      <span className="spotify-pairing-notch" />
      <AsterIcon name="spotify" />
      <span className="spotify-pairing-device"><AsterIcon name="audio" /><strong>Aster</strong><span /></span>
    </div>
  </div>;

  return <div className="youtube-signin-illustration" aria-hidden="true">
    <span className="youtube-signin-orbit" />
    <div className="youtube-signin-display">
      <div className="youtube-signin-record"><AsterIcon name="youtubeMusic" /></div>
      <span className="youtube-signin-playback"><AsterIcon name="music" /><i /></span>
    </div>
    <div className="youtube-signin-window">
      <span className="youtube-signin-toolbar"><i /><i /><i /></span>
      <span className="youtube-signin-avatar"><AsterIcon name="artist" /></span>
      <span className="youtube-signin-profile-line" />
    </div>
    <span className="youtube-signin-mark"><AsterIcon name="mark" /></span>
  </div>;
}

export function MusicConnectionSteps({ provider }: { provider: MusicConnectionProvider }) {
  if (provider !== "spotify") return null;
  return <ol className="music-connection-steps">
    <li>{t("Use Spotify on another device on the same network")}</li>
    <li>{t("In Spotify, open Devices and select Aster.")}</li>
  </ol>;
}
