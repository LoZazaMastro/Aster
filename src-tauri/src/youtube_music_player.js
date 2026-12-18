(() => {
  const video = document.querySelector("video");
  const bar = document.querySelector("ytmusic-player-bar");
  if (!video || !bar || !video.currentSrc) return null;
  const previous = bar.querySelector(".previous-button, #previous-button");
  const next = bar.querySelector(".next-button, #next-button");
  const shuffle = bar.querySelector(".shuffle, #shuffle, #shuffle-button");
  const repeat = bar.querySelector(".repeat, #repeat, #repeat-button");
  const shuffleState = () => {
    const state = shuffle?.getAttribute("aria-pressed") ?? shuffle?.getAttribute("aria-checked");
    return state === "true" ? true : state === "false" ? false : null;
  };
  const repeatState = () => {
    // The rendered repeat icon can distinguish all three modes even when the localized
    // button label describes its next action instead of its current state.
    const icon = repeat?.querySelector("yt-icon")?.getAttribute("icon") ?? "";
    const state = repeat?.getAttribute("data-repeat-mode");
    if (state === "off" || state === "all" || state === "one") return state;
    if (/repeat[-_:]one/i.test(icon)) return "one";
    if (/repeat[-_:]off/i.test(icon)) return "off";
    if (/repeat/i.test(icon) && repeat?.getAttribute("aria-pressed") === "true") return "all";
    if (/repeat/i.test(icon) && repeat?.getAttribute("aria-pressed") === "false") return "off";
    return null;
  };

  if (typeof change.volume === "number") video.volume = Math.min(1, Math.max(0, change.volume));
  if (change.action === "toggle") {
    if (video.paused) void video.play().catch(() => {});
    else video.pause();
  } else if (change.action === "pause") video.pause();
  else if (change.action === "play" && video.paused && !video.ended) void video.play().catch(() => {});
  else if (change.action === "previous") previous?.click();
  else if (change.action === "next") next?.click();
  if (typeof change.shuffle === "boolean" && shuffleState() !== null && shuffleState() !== change.shuffle) shuffle.click();
  const currentRepeat = repeatState();
  if (change.repeat && currentRepeat !== null && currentRepeat !== change.repeat) repeat.click();

  const metadata = navigator.mediaSession?.metadata;
  const title = (metadata?.title || bar.querySelector(".title")?.textContent?.trim() || "").slice(0, 240);
  if (!title) return null;
  const thumbnail = bar.querySelector("ytmusic-thumbnail-renderer img, .thumbnail img, img");
  const cover = chooseArtwork(metadata?.artwork?.slice().reverse() ?? [],
    thumbnail?.currentSrc, thumbnail?.src, thumbnail?.getAttribute("data-src"));
  return {
    title, artist: (metadata?.artist || "").slice(0, 220), album: metadata?.album?.slice(0, 220) || null, cover,
    playing: !video.paused && !video.ended, elapsed: video.currentTime || 0,
    duration: Number.isFinite(video.duration) ? video.duration : 0, volume: video.volume,
    shuffle: shuffleState() ?? false, repeat: repeatState() ?? "off",
    canShuffle: shuffleState() !== null, canRepeat: repeatState() !== null
  };
})()
