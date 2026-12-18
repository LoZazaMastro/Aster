(() => {
  const providers = new Set(["https://www.youtube-nocookie.com", "https://www.youtube.com",
    "https://www.instagram.com", "https://platform.twitter.com", "https://syndication.twitter.com",
    "https://www.tiktok.com", "https://player.vimeo.com", "https://www.facebook.com"]);
  const origins = Array.from(location.ancestorOrigins ?? []);
  const app = new Set(["http://tauri.localhost", "https://tauri.localhost", "tauri://localhost", "http://localhost:1420"]);
  if (!providers.has(location.origin) || !origins.length || !app.has(origins.at(-1)) ||
      origins.slice(0, -1).some(origin => !providers.has(origin))) return;
  const youtube = location.origin === "https://www.youtube-nocookie.com" || location.origin === "https://www.youtube.com";

  const children = new Map();
  let pendingYouTubePlay;
  let last = false;
  const cancelYouTubePlay = () => {
    pendingYouTubePlay?.();
    pendingYouTubePlay = undefined;
  };
  const startYouTube = () => {
    const activate = () => {
      const play = [...document.querySelectorAll(".ytmCuedOverlayPlayButton, .ytp-large-play-button")].find(button =>
        button instanceof HTMLButtonElement && !button.disabled && button.getAttribute("aria-disabled") !== "true" &&
        button.getClientRects().length && getComputedStyle(button).visibility === "visible");
      if (!play) return false;
      cancelYouTubePlay();
      play.click();
      return true;
    };
    if (pendingYouTubePlay || activate()) return;
    const observer = new MutationObserver(() => {
      if (document.querySelector("video")?.currentSrc) cancelYouTubePlay();
      else activate();
    });
    const timer = setTimeout(cancelYouTubePlay, 5_000);
    pendingYouTubePlay = () => { observer.disconnect(); clearTimeout(timer); };
    observer.observe(document, { childList: true, subtree: true, attributes: true,
      attributeFilter: ["class", "hidden", "style", "disabled", "aria-disabled"] });
  };
  const childOrigin = frame => {
    try { return new URL(frame.src, location.href).origin; } catch { return ""; }
  };
  const sendState = playing => {
    if (last === playing) return;
    last = playing;
    parent.postMessage({type:"aster-news-media-state",playing},origins[0]);
  };
  const update = () => {
    for (const [frame,origin] of children) {
      if (!frame.isConnected || childOrigin(frame)!==origin) children.delete(frame);
    }
    const playing = [...document.querySelectorAll("video,audio")].some(media =>
      !media.paused && !media.ended && !media.error && media.readyState >= 2);
    sendState(playing || children.size>0);
  };
  for (const type of ["playing","pause","ended","emptied","volumechange","error"]) document.addEventListener(type,update,true);
  window.addEventListener("pagehide",() => {cancelYouTubePlay();children.clear();sendState(false);});
  const observer = new MutationObserver(records => {
    if (last && records.some(record => record.type === "attributes" || record.removedNodes.length)) update();
  });
  observer.observe(document,{childList:true,subtree:true,attributes:true,attributeFilter:["src"]});
  document.addEventListener("load",event=>{
    if(event.target instanceof HTMLIFrameElement && children.delete(event.target))update();
  },true);
  window.addEventListener("message",event=>{
    if (!providers.has(event.origin) || event.data?.type !== "aster-news-media-state" || typeof event.data.playing !== "boolean") return;
    const frame=[...document.querySelectorAll("iframe[src]")].find(f=>f.contentWindow===event.source && childOrigin(f)===event.origin);
    if(!frame)return;
    if(event.data.playing) children.set(frame,event.origin);
    else children.delete(frame);
    update();
  });

  window.addEventListener("message", event => {
    if (event.source !== parent || event.origin !== origins[0] ||
        event.data?.type !== "aster-news-video" || !["toggle", "pause"].includes(event.data.action)) return;
    const action = event.data.action;
    const video = [...document.querySelectorAll("video")].find(node => node.getClientRects().length);
    if (action === "pause") cancelYouTubePlay();
    // YouTube creates its video element before the player attaches a source. The initial
    // user action belongs to YouTube's play button, which starts the provider's player.
    if (youtube && action === "toggle" && !video?.currentSrc) {
      startYouTube();
      return;
    }
    if (video) {
      if (action === "pause" || !video.paused) video.pause();
      else void video.play().catch(() => {});
      return;
    }
    for (const frame of document.querySelectorAll("iframe[src]")) {
      const origin = new URL(frame.src, location.href).origin;
      if (providers.has(origin)) frame.contentWindow?.postMessage(event.data, origin);
    }
    if (action === "toggle") {
      const preview = document.querySelector(
        ".ytp-large-play-button, [data-testid='playButton'], [data-testid='videoComponent'] button, .EmbeddedMediaPlayButton");
      if (preview instanceof HTMLElement) preview.click();
    }
  });
})();
