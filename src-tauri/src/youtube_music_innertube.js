(async (request) => {
  // The catalogue asked the way YouTube Music's own page asks it: one answer per list, with its
  // covers, pictures and the rest of a long list, instead of loading a whole page and reading it.
  if (location.origin !== "https://music.youtube.com") return { failed: "origin" };
  const config = window.ytcfg;
  const context = config?.get?.("INNERTUBE_CONTEXT");
  if (!context) return { failed: "context" };
  const signedIn = config.get("LOGGED_IN") === true;
  const url = new URL(request.path, location.origin);
  const path = url.pathname;
  // A list too long to wait for is finished after its first part is given, and kept here for the next time.
  const kept = (window.__asterCatalogueKept ??= new Map());
  const whole = kept.get(request.path);
  if (whole && Date.now() - whole.at < 15 * 60 * 1000) return whole.value;
  // A long list still being read: what has arrived a moment later, so the list on screen fills as it comes.
  const running = (window.__asterCatalogueRunning ??= new Map());
  const reading = running.get(request.path);
  if (reading) {
    const done = await Promise.race([reading.rest.then(() => true), new Promise((resolve) => setTimeout(() => resolve(false), 900))]);
    return done ? reading.result() : { ...reading.result(), left: 1, late: true };
  }
  const LISTS = {
    "/": "FEmusic_home", "/explore": "FEmusic_explore", "/library": "FEmusic_library_landing",
    "/library/playlists": "FEmusic_liked_playlists", "/library/songs": "FEmusic_liked_videos",
    "/library/albums": "FEmusic_liked_albums", "/library/artists": "FEmusic_library_corpus_track_artists",
  };
  const personal = path.startsWith("/library");
  if (personal && !signedIn) return { signedIn, items: [] };
  let endpoint = "browse";
  let body;
  if (path === "/search") body = (endpoint = "search", { query: url.searchParams.get("q") || "" });
  else if (LISTS[path]) body = { browseId: LISTS[path] };
  else if (path === "/playlist") { const list = url.searchParams.get("list") || ""; body = { browseId: list.startsWith("VL") ? list : "VL" + list }; }
  else if (path.startsWith("/browse/") || path.startsWith("/channel/")) body = { browseId: decodeURIComponent(path.split("/").pop()) };
  else return { failed: "path" };
  const album = /^MPRE/.test(body.browseId || "") || /^VLOLAK5uy/.test(body.browseId || "");
  const artist = /^UC/.test(body.browseId || "");
  const playlist = !album && /^VL/.test(body.browseId || "");
  // How many more parts of a list are asked for: a whole saved library, a long playlist, a few more shelves of Home.
  const more = personal || playlist ? 80 : path === "/" ? 3 : album || artist ? 0 : 1;
  /** How long the list is waited for: what has arrived by then is given, the rest follows on the next visit. */
  const WAIT = 7000;

  const headers = { "Content-Type": "application/json" };
  const secret = document.cookie.split("; ").map((part) => part.split("=")).find(([name]) => name === "SAPISID" || name === "__Secure-3PAPISID")?.[1];
  if (secret) {
    const at = Math.floor(Date.now() / 1000);
    const digest = await crypto.subtle.digest("SHA-1", new TextEncoder().encode(at + " " + secret + " " + location.origin));
    headers.Authorization = "SAPISIDHASH " + at + "_" + [...new Uint8Array(digest)].map((byte) => byte.toString(16).padStart(2, "0")).join("");
    headers["X-Origin"] = location.origin;
    headers["X-Goog-AuthUser"] = String(config.get("SESSION_INDEX") ?? 0);
  }
  const once = async (query, payload, to = endpoint) => {
    const response = await fetch("/youtubei/v1/" + to + "?prettyPrint=false" + query, {
      method: "POST", credentials: "include", headers, body: JSON.stringify({ context, ...payload }),
    });
    if (!response.ok) throw new Error("http " + response.status);
    return response.json();
  };
  // Now and then the service answers a list with nothing in it at all, and the same question asked again
  // gets the list (ytmusicapi asks again for the same reason): an answer without a list is not the answer.
  const ask = async (query, payload) => {
    for (let attempt = 0; ; attempt += 1) {
      const answer = await once(query, payload);
      if (answer?.contents || answer?.continuationContents || answer?.onResponseReceivedActions || answer?.header) return answer;
      if (attempt === 3) throw new Error("empty");
      asked += 1;
      await new Promise((resolve) => setTimeout(resolve, 200 + attempt * 250));
    }
  };
  let asked = 0;

  const items = [];
  const seen = new Map();
  let section = null, shelfId = null, description = null, background = null, portrait = null, headerArt = null;
  const text = (value) => value?.runs?.map(({ text }) => text).join("") || value?.simpleText || "";
  const thumbs = (data) => data?.musicThumbnailRenderer?.thumbnail?.thumbnails
    ?? data?.croppedSquareThumbnailRenderer?.thumbnail?.thumbnails ?? data?.thumbnail?.thumbnails ?? data?.thumbnails ?? [];
  const pathFor = (target) => {
    const videoId = target?.watchEndpoint?.videoId;
    const playlistId = target?.watchPlaylistEndpoint?.playlistId;
    const browseId = target?.browseEndpoint?.browseId;
    if (videoId) return "/watch?v=" + encodeURIComponent(videoId);
    if (playlistId) return "/playlist?list=" + encodeURIComponent(playlistId);
    // An artist of the saved library is filed under its own id: the artist's page is the same one.
    if (browseId) return "/browse/" + encodeURIComponent(browseId.replace(/^MPLA(?=UC)/, ""));
    return null;
  };
  // A music video, a user's upload or a podcast episode: the Music tab lists songs.
  const videoKind = (target) => target?.watchEndpoint?.watchEndpointMusicSupportedConfigs?.watchEndpointMusicConfig?.musicVideoType;
  const notASong = (data, links) => {
    if (data.aspectRatio === "MUSIC_TWO_ROW_ITEM_THUMBNAIL_ASPECT_RATIO_RECTANGLE_16_9") return true;
    const play = data.overlay?.musicItemThumbnailOverlayRenderer?.content?.musicPlayButtonRenderer?.playNavigationEndpoint
      ?? data.thumbnailOverlay?.musicItemThumbnailOverlayRenderer?.content?.musicPlayButtonRenderer?.playNavigationEndpoint;
    const kind = [...links, play].map(videoKind).find(Boolean);
    return !!kind && kind !== "MUSIC_VIDEO_TYPE_ATV";
  };
  const shelfOf = (data) => {
    const header = data?.header?.musicCarouselShelfBasicHeaderRenderer;
    return header?.moreContentButton?.buttonRenderer?.navigationEndpoint?.browseEndpoint?.browseId
      || header?.title?.runs?.[0]?.navigationEndpoint?.browseEndpoint?.browseId || null;
  };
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
  const add = (title, subtitle, art, target, facts, listed) => {
    if (!title || !target) return;
    const link = new URL(target, location.origin);
    let kind;
    if (link.pathname === "/watch" && link.searchParams.has("v")) kind = "track";
    else if (link.pathname === "/playlist" || /^\/browse\/VL/.test(link.pathname)) {
      const list = link.searchParams.get("list") || link.pathname.slice("/browse/VL".length);
      kind = list.startsWith("OLAK5uy") ? "album" : "playlist";
    }
    else if (/^\/browse\/MPRE/.test(link.pathname)) kind = "album";
    else if (/^\/browse\/UC/.test(link.pathname)) kind = "artist";
    else return;
    const id = kind === "track" ? link.searchParams.get("v")
      : (kind === "playlist" || kind === "album" && !/^\/browse\/MPRE/.test(link.pathname)) ? link.searchParams.get("list") || link.pathname.replace(/^\/browse\/VL/, "")
      : link.pathname.split("/").pop();
    if (!id) return;
    const key = kind + ":" + id;
    const known = { ...facts, ...(shelfId ? { shelf: shelfId } : {}) };
    const extra = Object.keys(known).length ? known : null;
    const previous = seen.get(key);
    if (previous) { previous.art ??= art; previous.more ??= extra; previous.listed ||= listed; return; }
    const item = { listed, id, section, description: null, background: null, portrait: null, title: title.trim().slice(0, 240),
      subtitle: subtitle?.trim().replace(/\s+/g, " ").slice(0, 220) || null, art, kind, more: extra, path: link.pathname + link.search };
    seen.set(key, item);
    items.push(item);
  };
  // What a person put in a playlist of theirs stays in it, whatever it is: only the lists the service
  // makes up (shelves, results, suggestions) leave the videos out.
  const card = (data, listed) => {
    const columns = data.flexColumns?.map((column) => column.musicResponsiveListItemFlexColumnRenderer?.text) ?? [];
    const title = data.title ?? columns[0];
    const runs = data.subtitle?.runs ?? columns.slice(1).flatMap((column) => column?.runs ?? []);
    const links = [data.navigationEndpoint, ...(title?.runs ?? []).map((run) => run.navigationEndpoint)].filter(Boolean);
    if (!listed && notASong(data, links)) return;
    const target = pathFor(links.find((link) => link.browseEndpoint) ?? links[0])
      || (data.playlistItemData?.videoId ? "/watch?v=" + encodeURIComponent(data.playlistItemData.videoId) : null);
    add(text(title), text(data.subtitle) || columns.slice(1).map(text).filter(Boolean).join(" · "),
      chooseArtwork(...thumbs(data.thumbnailRenderer ?? data.thumbnail)), target, factsOf(runs, data), listed);
  };
  const tokens = [];
  const CARDS = /^music(?:TwoRowItem|ResponsiveListItem|MultiRowListItem)Renderer$/;
  const SHELVES = /^(?:musicCarouselShelf|musicShelf|musicPlaylistShelf|grid|musicCardShelf)Renderer$/;
  const THROUGH = /^(?:tabs|tabRenderer|content|contents|items|secondaryContents|singleColumnBrowseResultsRenderer|twoColumnBrowseResultsRenderer|tabbedSearchResultsRenderer|sectionListRenderer|itemSectionRenderer|continuationContents|sectionListContinuation|musicShelfContinuation|musicPlaylistShelfContinuation|gridContinuation|onResponseReceivedActions|appendContinuationItemsAction|continuationItems)$/;
  const visited = new WeakSet();
  const walk = (node, group, listed = false) => {
    if (!node || typeof node !== "object" || visited.has(node)) return;
    visited.add(node);
    if (Array.isArray(node)) { for (const child of node) walk(child, group, listed); return; }
    for (const [key, data] of Object.entries(node)) {
      if (!data || typeof data !== "object") continue;
      if (key === "continuations") { const token = data[0]?.nextContinuationData?.continuation; if (token) tokens.push({ token, old: true, group, listed }); }
      else if (key === "continuationItemRenderer") { const token = data.continuationEndpoint?.continuationCommand?.token; if (token) tokens.push({ token, old: false, group, listed }); }
      else if (CARDS.test(key)) { section = group; card(data, listed); }
      else if (SHELVES.test(key)) {
        const label = text(data.header?.musicCarouselShelfBasicHeaderRenderer?.title) || text(data.header?.musicCardShelfHeaderBasicRenderer?.title) || text(data.title) || group;
        const outer = shelfId;
        shelfId = shelfOf(data) || outer;
        if (key === "musicCardShelfRenderer") { section = label; card(data, false); }
        walk({ contents: data.contents ?? data.items, continuations: data.continuations }, label, listed || key === "musicPlaylistShelfRenderer");
        shelfId = outer;
      } else if (THROUGH.test(key)) walk(data, group, listed || key === "musicPlaylistShelfContinuation");
    }
  };
  const header = (answer) => {
    const find = (node, depth) => {
      if (!node || typeof node !== "object" || depth > 9) return null;
      for (const [key, data] of Object.entries(node)) {
        if (/^music(?:Immersive|Visual|Detail|Responsive)HeaderRenderer$/.test(key)) return data;
        if (/^(?:header|contents|tabs|tabRenderer|content|sectionListRenderer|twoColumnBrowseResultsRenderer|singleColumnBrowseResultsRenderer|musicEditablePlaylistDetailHeaderRenderer|\d+)$/.test(key)) {
          const found = find(data, depth + 1);
          if (found) return found;
        }
      }
      return null;
    };
    const data = find(answer, 0);
    const backdrop = chooseArtwork(...thumbs(answer.background));
    if (!data) { background = backdrop; return; }
    // The text alone: the service's closing line of links and licence is left out.
    description = (text(data.description?.musicDescriptionShelfRenderer?.description ?? data.description) || "").split("\n")
      .filter((line) => !/wikipedia\.org|creativecommons\.org/i.test(line)).join("\n").trim().slice(0, 1600) || null;
    headerArt = chooseArtwork(...thumbs(data.thumbnail), ...thumbs(data.foregroundThumbnail));
    background = backdrop || headerArt;
    if (artist) portrait = chooseArtwork(...thumbs(data.foregroundThumbnail)) || headerArt;
  };

  // Andrea, 24 Dec: in a playlist the row of a song showed a frame of its video, not the record's cover.
  // For an official video the service gives only that frame, and no album. The same title and artist looked
  // for among the songs give the record: its cover is taken, and remembered for the next visits.
  // The same day: such a row played the video's sound (its scenes, its pauses), not the song. The row now
  // opens the song that was found, so what plays is the record.
  const covers = (window.__asterSongs ??= (() => {
    try {
      const kept = Object.entries(JSON.parse(localStorage.getItem("asterSongs") || "{}"));
      return new Map(kept.filter(([, song]) => typeof song?.art === "string" && /^[\w-]{11}$/.test(song?.id ?? "")));
    } catch { return new Map(); }
  })());
  const coverless = (window.__asterCoverless ??= new Set());
  const frame = (art) => { try { return /(^|\.)ytimg\.com$/.test(new URL(art).hostname); } catch { return false; } };
  const wantsCover = (item) => (playlist || personal) && item.kind === "track" && (!item.art || frame(item.art));
  const plain = (value) => (value || "").normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase()
    .replace(/\([^)]*\)|\[[^\]]*\]/g, " ").replace(/\b(?:feat|ft)\b\.?.*$/, " ").replace(/[^\p{L}\p{N}]+/gu, " ").trim();
  const SONGS = "EgWKAQIIAWoKEAkQBRAKEAMQBA%3D%3D";
  const coverOf = async (item) => {
    const title = plain(item.title);
    const artists = (item.more?.artist || "").split(", ").map(plain).filter(Boolean);
    if (!title) return null;
    const answer = await once("", { query: (item.title + " " + (item.more?.artist || "").replaceAll(",", " ")).slice(0, 140), params: SONGS }, "search");
    const rows = [];
    const find = (node, depth) => {
      if (!node || typeof node !== "object" || depth > 24 || rows.length >= 3) return;
      if (node.musicResponsiveListItemRenderer) { rows.push(node.musicResponsiveListItemRenderer); return; }
      for (const child of Object.values(node)) find(child, depth + 1);
    };
    find(answer?.contents, 0);
    for (const row of rows) {
      const columns = row.flexColumns?.map((column) => column.musicResponsiveListItemFlexColumnRenderer?.text) ?? [];
      if (videoKind(columns[0]?.runs?.[0]?.navigationEndpoint) !== "MUSIC_VIDEO_TYPE_ATV") continue;
      const found = plain(text(columns[0]));
      const names = columns.slice(1).flatMap((column) => column?.runs ?? [])
        .filter((run) => run?.navigationEndpoint?.browseEndpoint?.browseId?.startsWith("UC")).map((run) => plain(run.text)).filter(Boolean);
      const sameTitle = found === title || found.startsWith(title + " ") || title.startsWith(found + " ");
      const sameArtist = artists.length ? artists.some((artist) => names.some((name) => name === artist || name.includes(artist) || artist.includes(name))) : found === title;
      const id = columns[0]?.runs?.[0]?.navigationEndpoint?.watchEndpoint?.videoId;
      const art = chooseArtwork(...thumbs(row.thumbnail));
      if (sameTitle && sameArtist && art && !frame(art) && /^[\w-]{11}$/.test(id ?? "")) return { art, id };
    }
    return null;
  };
  let lookedUp = 0;
  const findCovers = async () => {
    const todo = items.filter((item) => wantsCover(item) && !covers.has(item.id) && !coverless.has(item.id));
    if (!todo.length) return;
    let next = 0, found = 0, refused = false;
    const worker = async () => {
      while (next < todo.length && !refused) {
        const item = todo[next++];
        try {
          const song = await coverOf(item);
          lookedUp += 1;
          if (song) { covers.set(item.id, song); found += 1; } else coverless.add(item.id);
        } catch (error) {
          // The service says no: it is not asked any further, the rows keep what they have.
          if (/http (?:429|403)/.test(String(error?.message))) refused = true; else coverless.add(item.id);
        }
      }
    };
    await Promise.all([worker(), worker(), worker(), worker()]);
    if (!found) return;
    try {
      while (covers.size > 6000) covers.delete(covers.keys().next().value);
      localStorage.setItem("asterSongs", JSON.stringify(Object.fromEntries(covers)));
    } catch {}
  };

  let pages = 0;
  const result = () => {
    // Under a playlist the service lists suggestions and related playlists: they are not part of it.
    const own = playlist && items.some((item) => item.listed) ? items.filter((item) => item.listed) : items;
    const shown = own.map(({ listed, ...item }) => {
      const song = wantsCover(item) ? covers.get(item.id) : null;
      return { ...item, description, background, portrait, ...(song ? { path: "/watch?v=" + song.id } : {}),
        art: song?.art || (album && item.kind === "track" && !item.art ? headerArt : item.art) };
    });
    return { signedIn, pages, left: tokens.length, again: asked, items: shown,
      frames: shown.filter((item) => item.kind === "track" && item.art && frame(item.art)).length, lookedUp };
  };
  try {
    const first = await ask("", body);
    header(first);
    walk(first, null);
  } catch (error) {
    return { failed: String(error?.message || error).slice(0, 60) };
  }
  const rest = (async () => {
    while (tokens.length && pages < more) {
      const { token, old, group, listed } = tokens.shift();
      // A playlist is its own list: what the service suggests under it is not followed.
      if (playlist && !listed) continue;
      pages += 1;
      try {
        const next = old ? await ask("&ctoken=" + encodeURIComponent(token) + "&continuation=" + encodeURIComponent(token) + "&type=next", {}) : await ask("", { continuation: token });
        const had = items.length;
        walk(next, group, listed);
        // A part that brings nothing new is the service's own suggestions, repeated: the list is over.
        if (items.length === had && path !== "/") break;
      } catch { tokens.unshift({ token, old, group, listed }); break; }
    }
  })();
  // The covers are looked for once the list is whole: the rows are on screen meanwhile.
  const all = rest.then(findCovers).catch(() => {});
  // A saved list or a playlist gives its first part at once and the rest as it is asked again; other pages wait.
  const late = await Promise.race([all.then(() => false), new Promise((resolve) => setTimeout(() => resolve(true), personal || playlist ? 350 : WAIT))]);
  if (!late) return result();
  running.set(request.path, { rest: all, result });
  void all.then(() => {
    running.delete(request.path);
    kept.set(request.path, { at: Date.now(), value: result() });
    while (kept.size > 6) kept.delete(kept.keys().next().value);
  });
  return { ...result(), left: Math.max(1, tokens.length), late: true };
})
