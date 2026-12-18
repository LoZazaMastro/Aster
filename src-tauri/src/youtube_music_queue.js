(() => {
  const queue = document.querySelector("ytmusic-player-queue");
  if (!queue) return null;
  const rows = [...queue.querySelectorAll("ytmusic-player-queue-item")].slice(0, 80);
  const occurrence = new Map();
  const items = rows.flatMap((element) => {
    const item = element.data?.playlistPanelVideoRenderer ?? element.data;
    const title = (element.querySelector(".song-title, #song-title")?.textContent || item?.title?.runs?.[0]?.text || "").trim();
    const link = element.querySelector("a[href^='/watch?']");
    const fromLink = link?.href ? new URL(link.href, location.origin).searchParams.get("v") : null;
    const video = item?.videoId ?? item?.navigationEndpoint?.watchEndpoint?.videoId ?? fromLink;
    if (!title || typeof video !== "string" || !/^[0-9A-Za-z_-]{11}$/.test(video)) return [];
    const position = (occurrence.get(video) ?? 0) + 1;
    occurrence.set(video, position);
    const id = String(item?.playlistSetVideoId ?? item?.setVideoId ?? (video + ":" + position)).slice(0, 220);
    const uri = "/watch?v=" + video;
    const artist = element.querySelector(".byline, #byline")?.textContent?.trim()?.slice(0, 220) ?? null;
    const thumbnail = element.querySelector("img");
    const art = chooseArtwork(item?.thumbnail?.thumbnails?.slice().reverse() ?? [],
      thumbnail?.currentSrc, thumbnail?.src, thumbnail?.getAttribute("data-src"));
    const selected = element.hasAttribute("selected") || element.getAttribute("aria-selected") === "true" || item?.selected === true;
    return [{ element, selected, entry: { id, uri, title: title.slice(0, 240), artist, art, canRemove: false } }];
  });
  if (change) {
    const chosen = items.find(({entry}) => entry.id === change.id && entry.uri === change.uri);
    if (!chosen || change.action !== "jump") return { unavailable: true };
    chosen.element.querySelector(".song-title, #song-title, .song-info")?.click();
  }
  const active = items.findIndex(({selected}) => selected);
  return { current: items[active]?.entry ?? null, next: items.slice(active + 1).filter(({selected}) => !selected).map(({entry}) => entry) };
})()
