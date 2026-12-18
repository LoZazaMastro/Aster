// Injected by Aster into every frame (see lib.rs, plugin «news-player»). It does nothing until the news reader
// asks a publisher's own video player (IGN, Sky, Rai, Corriere, JW Player, Brightcove, Dailymotion…) to start:
// most of them wait for a click on the player before they play, so the frame clicks its own middle, the way
// Aster's other webview scripts drive a page (discord_widget.js), and reports playback so Aster lowers its music.
(() => {
  if (window.top === window || window.__asterNewsPlayer) return;
  window.__asterNewsPlayer = true;
  const asterOrigins = ["tauri://localhost", "http://tauri.localhost", "https://tauri.localhost", "http://localhost:5188"];
  const playerHost = /(?:^|\.)(?:jwplayer\.com|jwplatform\.com|jwpcdn\.com|brightcove\.net|brightcove\.com|dailymotion\.com|ign\.com|ignimgs\.com|sky\.it|rai\.it|rainews\.it|raiplay\.it|corriere\.it|gazzetta\.it|repubblica\.it|mediaset\.it|vimeo\.com|kaltura\.com|eurosport\.it|eurosport\.com|everyeye\.it|tomshw\.it|spaziogames\.it|multiplayer\.it)$/i;
  let armed = false;
  let volume = 1;

  const report = (playing) => {
    if (armed) window.parent.postMessage({ type: "aster-news-media-state", playing }, "*");
  };
  const videos = () => Array.from(document.querySelectorAll("video"))
    .filter((video) => video.getBoundingClientRect().width * video.getBoundingClientRect().height > 0)
    .sort((a, b) => b.clientWidth * b.clientHeight - a.clientWidth * a.clientHeight);
  const watch = (video) => {
    if (video.__asterWatched) return;
    video.__asterWatched = true;
    video.addEventListener("play", () => { video.muted = false; video.volume = volume; report(true); });
    video.addEventListener("playing", () => report(true));
    video.addEventListener("pause", () => report(false));
    video.addEventListener("ended", () => report(false));
  };
  const click = (target, x, y) => {
    const options = { bubbles: true, cancelable: true, composed: true, clientX: x, clientY: y, button: 0, view: window };
    for (const type of ["pointerover", "pointerenter", "mouseover", "mousemove", "pointerdown", "mousedown", "pointerup", "mouseup"]) {
      target.dispatchEvent(type.startsWith("pointer") ? new PointerEvent(type, { ...options, pointerType: "mouse", isPrimary: true }) : new MouseEvent(type, options));
    }
    // A click with the coordinates of the middle: some players check where the click landed.
    target.dispatchEvent(new MouseEvent("click", options));
  };
  const start = () => {
    armed = true;
    videos().forEach(watch);
    const video = videos()[0];
    if (video && !video.paused) return;
    // A visible play button of a known player first, then the middle of the frame.
    const button = document.querySelector(".jw-display-icon-display, .jw-icon-display, .vjs-big-play-button, .bc-player-default_default .vjs-big-play-button, .np_ButtonPlay, .play-button, .playButton, [aria-label='Play'], [aria-label='Riproduci'], [title='Play'], .dmp_StartView, .ytp-large-play-button");
    const x = Math.round(window.innerWidth / 2);
    const y = Math.round(window.innerHeight / 2);
    const target = button ?? document.elementFromPoint(x, y);
    if (target instanceof HTMLIFrameElement) {
      // The player lives one frame deeper (IGN's embed page wraps a JW Player frame): pass the request on.
      target.contentWindow?.postMessage({ type: "aster-news-player", action: "start", volume, relay: true }, "*");
    } else if (target) click(target, x, y);
    if (video) {
      video.muted = false;
      video.volume = volume;
      void video.play().catch(() => {});
    }
  };
  const toggle = (action) => {
    const video = videos()[0];
    if (!video) {
      document.querySelectorAll("iframe").forEach((frame) => frame.contentWindow?.postMessage({ type: "aster-news-player", action, relay: true }, "*"));
      return;
    }
    if (action === "pause" || !video.paused) video.pause();
    else void video.play().catch(() => {});
  };

  window.addEventListener("message", (event) => {
    const data = event.data;
    if (!data || typeof data !== "object") return;
    // Playback reports of a nested player frame go up to Aster under this frame's origin.
    if (data.type === "aster-news-media-state" && armed && event.source !== window.parent) {
      report(!!data.playing);
      return;
    }
    if (data.type !== "aster-news-player" || event.source !== window.parent) return;
    // Aster's reader may ask any player frame; a relayed request is honoured only by a video player host, so no
    // page can use this script to click inside some other site's frame.
    if (!asterOrigins.includes(event.origin) && !(data.relay && playerHost.test(location.hostname))) return;
    if (typeof data.volume === "number" && data.volume >= 0 && data.volume <= 1) volume = data.volume;
    if (data.action === "start") start();
    else if (data.action === "toggle" || data.action === "pause") { armed = true; toggle(data.action); }
  });
  new MutationObserver(() => { if (armed) videos().forEach(watch); })
    .observe(document, { childList: true, subtree: true });
})();
