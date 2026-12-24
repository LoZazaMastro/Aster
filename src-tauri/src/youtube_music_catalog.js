(() => {
  if (location.origin !== "https://music.youtube.com") return null;
  const signedIn = window.ytcfg?.get?.("LOGGED_IN");
  const savedArtistsOnly = typeof collectSavedArtists !== "undefined" && collectSavedArtists;
  const personal = location.pathname.startsWith("/library");
  let section = null;
  let description = null;
  let background = null;
  let portrait = null;
  let shelfId = null;
  const response = (items) => ({ signedIn: typeof signedIn === "boolean" ? signedIn : null, items });
  if (personal && signedIn !== true) return signedIn === false ? response([]) : null;
  const visible = (element) => element.getClientRects().length > 0 && !element.closest("[hidden], [aria-hidden='true']");
  const roots = [...document.querySelectorAll("ytmusic-browse-response, ytmusic-search-page, ytmusic-two-column-browse-results-renderer")].filter(visible);
  if (!roots.length) return null;

  const items = [];
  const seen = new Map();
  const cardSelector = "ytmusic-responsive-list-item-renderer, ytmusic-two-row-item-renderer, ytmusic-navigation-button-renderer, ytmusic-multi-row-list-item-renderer";
  const cards = new Set(roots.flatMap((root) => [...root.querySelectorAll(cardSelector)].filter(visible)));
  const pathFor = (endpoint) => {
    const videoId = endpoint?.watchEndpoint?.videoId;
    const playlistId = endpoint?.watchPlaylistEndpoint?.playlistId;
    const browseId = endpoint?.browseEndpoint?.browseId;
    if (videoId) return "/watch?v=" + encodeURIComponent(videoId);
    if (playlistId) return "/playlist?list=" + encodeURIComponent(playlistId);
    if (browseId) return "/browse/" + encodeURIComponent(browseId);
    return endpoint?.commandMetadata?.webCommandMetadata?.url;
  };
  const text = (value) => value?.runs?.map(({ text }) => text).join("") || value?.simpleText || "";
  // A music video, a user's upload or a podcast episode: the Music tab lists songs.
  const videoKind = (target) => target?.watchEndpoint?.watchEndpointMusicSupportedConfigs?.watchEndpointMusicConfig?.musicVideoType;
  const notASong = (data, links) => {
    if (data?.aspectRatio === "MUSIC_TWO_ROW_ITEM_THUMBNAIL_ASPECT_RATIO_RECTANGLE_16_9") return true;
    const play = data?.overlay?.musicItemThumbnailOverlayRenderer?.content?.musicPlayButtonRenderer?.playNavigationEndpoint
      ?? data?.thumbnailOverlay?.musicItemThumbnailOverlayRenderer?.content?.musicPlayButtonRenderer?.playNavigationEndpoint;
    const kind = [...links, play].map(videoKind).find(Boolean);
    return !!kind && kind !== "MUSIC_VIDEO_TYPE_ATV";
  };
  const validLink = (href) => {
    if (!href) return null;
    try { const url = new URL(href, location.origin); return url.origin === location.origin ? url : null; }
    catch { return null; }
  };
  // The shelf's own id ("FEmusic_listen_again"…), from the page it opens.
  const shelfOf = (data) => {
    const header = data?.header?.musicCarouselShelfBasicHeaderRenderer;
    return header?.moreContentButton?.buttonRenderer?.navigationEndpoint?.browseEndpoint?.browseId
      || header?.title?.runs?.[0]?.navigationEndpoint?.browseEndpoint?.browseId || null;
  };
  // Artist, album and length as the service links them, whatever the language of the row.
  const factsOf = (runs, data) => {
    const facts = {};
    const artists = [];
    for (const run of runs ?? []) {
      const browse = run?.navigationEndpoint?.browseEndpoint;
      const id = browse?.browseId;
      if (!id || !run.text) continue;
      const type = browse.browseEndpointContextSupportedConfigs?.browseEndpointContextMusicConfig?.pageType;
      if (type === "MUSIC_PAGE_TYPE_ALBUM" || id.startsWith("MPRE")) { facts.album ??= run.text; facts.albumId ??= id; }
      else if (type === "MUSIC_PAGE_TYPE_ARTIST" || type === "MUSIC_PAGE_TYPE_USER_CHANNEL" || id.startsWith("UC")) { artists.push(run.text); facts.artistId ??= id; }
    }
    if (artists.length) facts.artist = artists.join(", ").slice(0, 220);
    const clock = [text(data?.fixedColumns?.[0]?.musicResponsiveListItemFixedColumnRenderer?.text), ...(runs ?? []).map((run) => run?.text)]
      .find((value) => /^\d{1,2}(?::\d{2}){1,2}$/.test(value ?? ""));
    if (clock) facts.duration = clock.split(":").reduce((sum, part) => sum * 60 + Number(part), 0);
    return facts;
  };
  const add = (title, subtitle, art, href, facts) => {
    const url = validLink(href);
    if (!title || !url) return;
    let kind;
    if (url.pathname === "/watch" && url.searchParams.has("v")) kind = "track";
    else if (url.pathname === "/playlist" || /^\/browse\/VL/.test(url.pathname)) {
      const list = url.searchParams.get("list") || url.pathname.slice("/browse/VL".length);
      kind = list.startsWith("OLAK5uy") ? "album" : "playlist";
    }
    else if (/^\/browse\/MPRE/.test(url.pathname)) kind = "album";
    else if (/^\/(?:channel\/|browse\/UC)/.test(url.pathname)) kind = "artist";
    else return;
    const id = kind === "track" ? url.searchParams.get("v") :
      (kind === "playlist" || kind === "album" && (url.pathname === "/playlist" || url.pathname.startsWith("/browse/VL"))) ? url.searchParams.get("list") || url.pathname.replace(/^\/browse\/VL/, "") :
      url.pathname.split("/").pop();
    const key = kind + ":" + id;
    if (!id) return;
    const known = { ...facts, ...(shelfId ? { shelf: shelfId } : {}) };
    const more = Object.keys(known).length ? known : null;
    const previous = seen.get(key);
    if (previous) {
      previous.art ??= art;
      previous.more ??= more;
      return;
    }
    const item = { id, section, description, background, portrait, title: title.trim().slice(0, 240), subtitle: subtitle?.trim().replace(/\s+/g, " ").slice(0, 220) || null,
      art, kind, more, path: url.pathname + url.search };
    seen.set(key, item);
    items.push(item);
  };

  // Read the provider's response models before lazy tiles or images mount.
  // Only traverse catalogue lists. Player overlays and navigation menus contain unrelated watch endpoints.
  const thumbs = (data) => data?.musicThumbnailRenderer?.thumbnail?.thumbnails
    ?? data?.croppedSquareThumbnailRenderer?.thumbnail?.thumbnails ?? data?.thumbnail?.thumbnails ?? data?.thumbnails ?? [];
  function modelCard(data) {
    const columns = data.flexColumns?.map(col => col.musicResponsiveListItemFlexColumnRenderer?.text) ?? [];
    const title = data.title ?? columns[0];
    const runs = data.subtitle?.runs ?? columns.slice(1).flatMap(col => col?.runs ?? []);
    if (savedArtistsOnly) {
      for (const run of runs) {
        const path = pathFor(run.navigationEndpoint);
        if (/^\/(?:channel\/|browse\/UC)/.test(path ?? "")) add(run.text,null,null,path);
      }
      return;
    }
    const links = [data.navigationEndpoint, ...(title?.runs ?? []).map(run=>run.navigationEndpoint)].filter(Boolean);
    const endpoint = links.find(link=>link.browseEndpoint) ?? links[0];
    if (notASong(data, links)) return;
    const target = pathFor(endpoint) || (data.playlistItemData?.videoId ? "/watch?v="+encodeURIComponent(data.playlistItemData.videoId) : null);
    add(text(title), text(data.subtitle) || columns.slice(1).map(text).filter(Boolean).join(" · "), chooseArtwork(...thumbs(data.thumbnailRenderer ?? data.thumbnail)), target, factsOf(runs, data));
  }
  const visited = new WeakSet();
  function walk(node, group) {
    if (!node || typeof node!=="object" || visited.has(node)) return;
    visited.add(node);
    if (Array.isArray(node)) { for (const child of node) walk(child,group); return; }
    for (const [key,data] of Object.entries(node)) {
      if (!data || typeof data!=="object") continue;
      if (/^music(?:TwoRowItem|ResponsiveListItem|MultiRowListItem)Renderer$/.test(key)) {
        section=group; modelCard(data);
      } else if (/^(?:musicCarouselShelf|musicShelf|musicPlaylistShelf|grid)Renderer$/.test(key)) {
        const label=text(data.header?.musicCarouselShelfBasicHeaderRenderer?.title) || text(data.title) || group;
        const outer = shelfId;
        shelfId = shelfOf(data) || outer;
        walk(data.contents ?? data.items,label);
        shelfId = outer;
      } else if (/^(?:tabs|tabRenderer|content|contents|items|secondaryContents|singleColumnBrowseResultsRenderer|twoColumnBrowseResultsRenderer|sectionListRenderer|musicShelfContinuation|sectionListContinuation|continuationContents)$/.test(key)) walk(data,group);
    }
  }
  for (const root of roots) {
    const header = root.querySelector("ytmusic-responsive-header-renderer, ytmusic-detail-header-renderer, ytmusic-immersive-header-renderer, ytmusic-visual-header-renderer");
    const data = header?.data;
    if (!data) continue;
    description ||= (text(data.description?.musicDescriptionShelfRenderer?.description ?? data.description) || header.querySelector(".description")?.textContent)?.trim().slice(0,1600) || null;
    const image = header.querySelector("ytmusic-thumbnail-renderer img, img");
    const backdrop = chooseArtwork(...thumbs(root.data?.background), ...thumbs(data.background), ...thumbs(data.backgroundThumbnail));
    const artist = /^\/(?:channel\/|browse\/UC)/.test(location.pathname);
    const hero = header.localName === "ytmusic-immersive-header-renderer" || header.localName === "ytmusic-visual-header-renderer";
    const headerArt = chooseArtwork(...thumbs(data.thumbnail), image?.currentSrc, image?.src);
    background ||= backdrop || (hero || !artist ? headerArt : null);
    if (artist) portrait ||= chooseArtwork(...thumbs(data.foregroundThumbnail)) || (!hero ? headerArt : null);
  }
  for (const root of roots) {
    walk(root.data,null);
    for (const shelf of root.querySelectorAll("ytmusic-carousel-shelf-renderer, ytmusic-shelf-renderer, ytmusic-playlist-shelf-renderer, ytmusic-grid-renderer")) {
      const data = shelf.data;
      if (data) walk(data.contents ?? data.items, text(data.header?.musicCarouselShelfBasicHeaderRenderer?.title) || text(data.title) || null);
    }
  }
  section=null;

  for (const card of cards) {
    const shelf = card.closest?.("ytmusic-carousel-shelf-renderer, ytmusic-shelf-renderer, ytmusic-grid-renderer");
    section = text(shelf?.data?.header?.musicCarouselShelfBasicHeaderRenderer?.title) || text(shelf?.data?.title) || shelf?.querySelector(".title, h2")?.textContent?.trim() || null;
    const data = card.data;
    shelfId = shelfOf(shelf?.data);
    const heading = data?.title?.runs ?? data?.flexColumns?.[0]?.musicResponsiveListItemFlexColumnRenderer?.text?.runs;
    const headline = card.querySelector(".title a[href], a.title[href], h2 a[href], .title-column a[href], .title");
    const link = (headline?.matches("a[href]") ? headline : null)
      ?? card.querySelector("a[href^='/watch?'], a[href^='/playlist?'], a[href^='/browse/'], a[href^='/channel/']");
    const thumbnail = card.querySelector("ytmusic-thumbnail-renderer img, img");
    const renderer = card.querySelector("ytmusic-thumbnail-renderer");
    const thumbnailData = data?.thumbnail?.musicThumbnailRenderer?.thumbnail?.thumbnails
      ?? data?.thumbnail?.croppedSquareThumbnailRenderer?.thumbnail?.thumbnails
      ?? data?.thumbnail?.thumbnails ?? renderer?.data?.thumbnail?.thumbnails;
    const art = chooseArtwork(thumbnailData?.slice().reverse() ?? [],
      thumbnail?.currentSrc, thumbnail?.src, thumbnail?.getAttribute("data-src"));
    const subtitle = card.querySelector(".subtitle, .secondary-flex-columns, .subtitle-column")?.textContent
      || text(data?.subtitle) || text(data?.flexColumns?.[1]?.musicResponsiveListItemFlexColumnRenderer?.text);
    if (savedArtistsOnly) {
      const artistRuns = [...(data?.subtitle?.runs ?? []),
        ...(data?.flexColumns?.slice(1).flatMap((column) => column.musicResponsiveListItemFlexColumnRenderer?.text?.runs ?? []) ?? [])];
      for (const run of artistRuns) {
        const path = pathFor(run.navigationEndpoint);
        if (/^\/(?:channel\/|browse\/UC)/.test(path ?? "")) add(run.text, null, null, path);
      }
      for (const anchor of card.querySelectorAll(".subtitle a[href], .secondary-flex-columns a[href], .subtitle-column a[href]")) {
        const url = validLink(anchor.href);
        if (url && /^\/(?:channel\/|browse\/UC)/.test(url.pathname)) add(anchor.textContent.trim(), null, null, url.href);
      }
      continue;
    }
    if (notASong(data, [data?.navigationEndpoint, ...(heading ?? []).map((run) => run?.navigationEndpoint)])) continue;
    const destination = pathFor([data?.navigationEndpoint, heading?.[0]?.navigationEndpoint].find(link => link?.browseEndpoint) ?? data?.navigationEndpoint ?? heading?.[0]?.navigationEndpoint)
      || (data?.playlistItemData?.videoId ? "/watch?v=" + encodeURIComponent(data.playlistItemData.videoId) : null);
    add(headline?.textContent?.trim() || text({ runs: heading }) || link?.getAttribute("aria-label") || link?.textContent?.trim(),
      subtitle, art, destination || link?.href, factsOf([...(data?.subtitle?.runs ?? []),
        ...(data?.flexColumns?.slice(1).flatMap((column) => column.musicResponsiveListItemFlexColumnRenderer?.text?.runs ?? []) ?? [])], data));
  }
  shelfId = null;
  // An early home response commonly contains just Quick Picks. Let the provider's own
  // continuation element load the next shelves inside this hidden catalogue window.
  if (location.pathname === "/" && items.length && (items.filter(item => item.kind === "playlist").length < 3 || new Set(items.map(item=>item.section)).size < 5)) {
    const next = roots.flatMap(root=>[...root.querySelectorAll("ytmusic-continuation-renderer, ytmusic-continuation-item-renderer, ytd-continuation-item-renderer")]).filter(visible).at(-1);
    const sectionList = roots.flatMap(root=>[...root.querySelectorAll("ytmusic-section-list-renderer")]).find(el=>visible(el) && el.data?.continuations?.length);
    const lastShelf = sectionList && [...sectionList.querySelectorAll("ytmusic-carousel-shelf-renderer, ytmusic-shelf-renderer")].filter(visible).at(-1);
    const target = next || lastShelf;
    if(target) {
      window.__asterHomeFirstSample ??= performance.now();
      if(performance.now()-window.__asterHomeFirstSample < 2200) { target.scrollIntoView({block:"end"}); return null; }
    }
  }
  if (background && (/^\/browse\/MPRE/.test(location.pathname) || location.search.includes("list=OLAK5uy"))) {
    for (const item of items) if (item.kind === "track" && !item.art) item.art = background;
  }
  if (items.length || savedArtistsOnly && cards.size) return response(items);

  // A placeholder or a tab shell can exist before the actual page has hydrated.
  const emptySelector = location.pathname === "/" || location.pathname === "/explore"
    ? "ytmusic-empty-state-renderer" : "ytmusic-message-renderer, ytmusic-empty-state-renderer";
  const message = roots.some((root) => [...root.querySelectorAll(emptySelector)]
    .some((element) => visible(element) && element.textContent.trim()));
  return message && !cards.size ? response([]) : null;
})()
