import { useEffect, useRef, useState } from "react";
import { api, isTauri } from "../api";
import { useStore } from "../store";
import { AsterLoader } from "./AsterLoader";

const YOUTUBE = "https://www.youtube-nocookie.com";
/** YouTube draws its title and pause mark over the first seconds of playback even without controls
 *  (measured gone 4.5 s after play starts, see CinemaBackdropTrailer). */
const PLAYER_CHROME = 5000;

/** A YouTube trailer opened from a game's page (Andrea, 11 Dec): no YouTube overlay, no subtitles, the best
 *  quality YouTube offers, and Aster's music and the game's theme stop while it is open (`watching`, as for
 *  a Steam trailer). It plays hidden and muted until YouTube's own marks have gone, then starts again from
 *  the beginning with sound and fades in. */
export function YouTubeTrailerViewer({ id, title }: { id: string; title: string }) {
  const frame = useRef<HTMLIFrameElement>(null);
  const [shown, setShown] = useState(false);
  useEffect(() => {
    useStore.setState({ watching: true });
    return () => useStore.setState({ watching: false });
  }, []);
  useEffect(() => {
    setShown(false);
    const player = frame.current?.contentWindow;
    if (!player) return;
    const tell = (func: string, args: unknown[] = []) => player.postMessage(JSON.stringify({ event: "command", func, args }), YOUTUBE);
    const quiet = () => {
      tell("unloadModule", ["captions"]);
      tell("unloadModule", ["cc"]);
      tell("setOption", ["captions", "track", {}]);
      tell("setPlaybackQuality", ["highres"]);
    };
    let playingSince = 0;
    let revealed = false;
    let state = -1;
    const listen = (event: MessageEvent) => {
      if (event.origin !== YOUTUBE || event.source !== player || typeof event.data !== "string") return;
      let data;
      try { data = JSON.parse(event.data); } catch { return; }
      const info = data?.info;
      if (data?.event === "onReady") {
        tell("addEventListener", ["onStateChange"]);
        tell("mute");
        quiet();
      }
      const before = state;
      if (data?.event === "onStateChange" && typeof info === "number") state = info;
      if (typeof info?.playerState === "number") state = info.playerState;
      if (state !== before) {
        if (state === 1 && !playingSince) { playingSince = performance.now(); quiet(); }
        if (isTauri) void api.log("info", `game trailer: player state ${before} -> ${state}`);
      }
      if (!revealed && playingSince && performance.now() - playingSince > PLAYER_CHROME) {
        revealed = true;
        tell("seekTo", [0, true]);
        tell("unMute");
        tell("setVolume", [100]);
        quiet();
        setShown(true);
      }
    };
    window.addEventListener("message", listen);
    const ping = window.setInterval(() => player.postMessage(JSON.stringify({ event: "listening", id: 1, channel: "widget" }), YOUTUBE), 400);
    return () => { window.removeEventListener("message", listen); window.clearInterval(ping); };
  }, [id]);
  return <div className="viewer-youtube" data-shown={shown || undefined}>
    {!shown && <AsterLoader variant="inline" decorative />}
    <iframe ref={frame} key={id} title={title} tabIndex={-1} allow="autoplay; encrypted-media" referrerPolicy="strict-origin-when-cross-origin"
      src={`${YOUTUBE}/embed/${id}?autoplay=1&mute=1&controls=0&playsinline=1&enablejsapi=1&rel=0&iv_load_policy=3&cc_load_policy=0&disablekb=1&fs=0&vq=hd2160&origin=${encodeURIComponent(location.origin)}`} />
  </div>;
}
