import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { invoke } from "../asterApi";
import { t } from "../i18n";
import { clearProviderCatalogCache } from "../providerCatalogCache";
import { spotifyConnectStatus, spotifyProfileStatus } from "../spotifyConnect";
import { AccountCard } from "./AccountCard";
import { AsterIcon } from "./AsterIcon";

import { setMusicLink } from "../serviceLinks";

export function SpotifyProfileAccount({ playback = false, onClose, onLinked, onUnlinked }: {
  playback?: boolean;
  onClose: () => void;
  onLinked: () => void;
  onUnlinked?: () => void;
}) {
  const [status, setStatus] = useState<Awaited<ReturnType<typeof spotifyProfileStatus>>>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<boolean | "port">(false);
  const authorizing = useRef(false);
  const callbacks = useRef({ onLinked, onUnlinked });
  callbacks.current = { onLinked, onUnlinked };
  useEffect(() => {
    let live = true;
    let timer: number;
    async function poll() {
      try {
        const account = await spotifyProfileStatus();
        const result = playback ? { ...account, linked: (await spotifyConnectStatus())?.state === "connected" } : account;
        if (!live) return;
        setStatus(result);
        setError(false);
        if (result.linked && authorizing.current) { authorizing.current = false; callbacks.current.onLinked(); return; }
        if (!result.pending && authorizing.current) { setError(true); authorizing.current = false; }
        if (result.pending) timer = window.setTimeout(poll, 800);
      } catch {
        if (!live) return;
        setError(true);
        timer = window.setTimeout(poll, 1800);
      }
    }
    if (!busy) void poll();
    return () => { live = false; window.clearTimeout(timer); };
  }, [busy, playback]);
  async function authorize() {
    setBusy(true); setError(false);
    try {
      clearProviderCatalogCache("spotify");
      await invoke("spotify_profile_link", { clientId: "", playback });
      authorizing.current = true;
    } catch (reason) { setError(reason === "spotify-port-busy" ? "port" : true); }
    finally { setBusy(false); }
  }
  async function disconnect() {
    setBusy(true);
    try {
      await invoke("spotify_profile_unlink");
      setMusicLink("spotifyProfile", false);
      clearProviderCatalogCache("spotify");
      callbacks.current.onUnlinked?.();
    } catch { setError(true); }
    finally { setBusy(false); }
  }
  const actions = status?.linked && playback ? [] : status?.linked
    ? [{ id: "unlink", icon: "signout" as const, label: t("Disconnect Spotify library"), run: () => void disconnect() }]
    : status && (playback || status.configured) && !status.pending
      ? [{ id: "login", icon: "signin" as const, label: t("Authorize in Spotify"), run: () => void authorize() }]
      : [];
  return createPortal(<AccountCard title={t(playback ? "Authorize Spotify playback" : "Spotify library")} connected={status?.linked}
    artwork={<AsterIcon name="spotify" />} onClose={onClose} actions={actions} busy={busy} compact
    status={t(!status ? "Checking connection…" : status.linked ? "Connected" : status.pending
      ? "Complete authorization in your browser." : playback || status.configured ? "Not connected" : "Spotify library access is not configured for this build.")}
    feedback={error ? t(error === "port" ? "Another program is using the connection Spotify needs. Close it and try again"
      : "Could not connect your Spotify library.") : undefined} />, document.querySelector(".app") ?? document.body);
}
