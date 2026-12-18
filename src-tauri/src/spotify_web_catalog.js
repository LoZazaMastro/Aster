(() => {
  if (location.origin !== "https://open.spotify.com") return null;
  // Signed out (the web player's session ended): said at once rather than waited for.
  if (document.querySelector("[data-testid=login-button]")) return {signedOut: true};
  const main = document.querySelector("main,[role=main],[data-testid=main-view-container]");
  if (!main) return null;
  const catalog = {tracks: [], albums: [], artists: [], playlists: []};
  const seen = new Set();
  const seenCards = new Map();
  const path = location.pathname.replace(/^\/intl-[^/]+/, "") || "/";
  const library = path.startsWith("/collection");
  const home = path === "/";
  const detailRoute = path.match(/^\/(album|artist|playlist)\/([a-zA-Z0-9]{22})(?:\/|$)/);
  const currentPath = location.pathname + location.search;
  if (window.__asterCatalog?.path !== currentPath) window.__asterCatalog = {path:currentPath, rows:{}, shelves:new Map()};
  const state = window.__asterCatalog;
  // Spotify serves the same image in several sizes; ask for the largest square one.
  const hq = url => url?.replace(/(\/image\/ab67616d)(?:00001e02|00004851|0000f178)/, (_,prefix) => prefix+"0000b273")
    .replace(/(\/image\/ab676161)(?:0000f178|00005174)/, (_,prefix) => prefix+"0000e5eb")
    .replace(/^(https:\/\/mosaic\.scdn\.co\/)(?:60|300)\//, "$1640/");
  const artwork = scope => {
    const image = scope?.querySelector("img");
    const candidates = [image?.srcset,image?.dataset.srcset,scope?.querySelector("picture source")?.srcset].filter(Boolean)
      .flatMap(set=>set.split(",").map(entry=>entry.trim().split(/\s+/))).filter(([url])=>url.startsWith("https://"));
    candidates.sort((a,b) => (parseFloat(b[1]) || 0) - (parseFloat(a[1]) || 0));
    const url = candidates[0]?.[0] || [image?.currentSrc,image?.src,image?.dataset.src,image?.dataset.lazySrc].find(url=>url?.startsWith("https://"));
    if (url) return hq(url);
    const background = scope?.querySelector('[style*="background-image"]')?.style.backgroundImage;
    return hq(background?.match(/url\(["']?(https:\/\/[^"')]+)["']?\)/)?.[1]);
  };
  if (library) {
    const sidebar = document.querySelector("[data-testid=your-library-x],aside,nav");
    for (const item of sidebar?.querySelectorAll('[aria-labelledby*="listrow-title-spotify:"]') || []) {
      const titleId = item.getAttribute("aria-labelledby").split(/\s+/)[0];
      const match = titleId.match(/^listrow-title-spotify:(artist|album|playlist):([a-zA-Z0-9]{22})$/);
      if (!match) continue;
      const [,kind,id] = match;
      const titleNode = document.getElementById(titleId);
      const title = titleNode?.innerText?.trim();
      const key = kind + ":" + id;
      if (!title || seen.has(key)) continue;
      seen.add(key);
      const row = item.closest('[data-encore-id=listRow],[role=listitem],li') || item;
      catalog[kind === "artist" ? "artists" : kind === "album" ? "albums" : "playlists"].push({id,kind,title,cover:artwork(row)});
    }
  }
  const entityPath = href => {
    if (!href) return "";
    const url = new URL(href,location.href);
    return url.origin===location.origin ? url.pathname.replace(/^\/intl-[^/]+/,"").replace(/\/$/,"") : "";
  };
  const entityAnchor = node => node?.matches("a[href]") ? node : node?.closest("a[href]") || node?.querySelector("a[href]");
  // The saved tracks ("Liked Songs"): a long virtualized list, read whole and in order.
  const savedList = library && window.__asterLibraryFilter === "tracks";
  state.positions ||= new Map();
  const isoDate = value => {
    if (value && typeof value === "object") value = value.isoString ?? value.iso ?? value.timestamp ?? value.date;
    if (typeof value === "number") value = value < 1e12 ? value * 1000 : value;
    if (typeof value !== "string" && typeof value !== "number") return undefined;
    const date = new Date(value);
    return Number.isNaN(date.getTime()) || date.getFullYear() < 2006 ? undefined : date.toISOString();
  };
  const addedIn = (props, depth = 0) => {
    if (!props || typeof props !== "object" || depth > 2) return undefined;
    for (const name of ["addedAt","added_at","dateAdded"]) { const date = isoDate(props[name]); if (date) return date; }
    for (const name of ["item","track","data","row","value","entity"]) { const date = addedIn(props[name],depth+1); if (date) return date; }
    return undefined;
  };
  // The save date is not printed in a fixed form (it can read "3 days ago"): it is taken from
  // the properties the web player gave the row, without leaving the row.
  const savedAt = (node, line) => {
    const key = node && Object.keys(node).find(name=>name.startsWith("__reactFiber$") || name.startsWith("__reactInternalInstance$"));
    let fiber = key && node[key];
    for (let depth = 0; fiber && depth < 40; depth++, fiber = fiber.return) {
      // Up to the components that draw the row, never beyond it (the list around it).
      if (fiber.stateNode instanceof Element && !line.contains(fiber.stateNode)) break;
      const date = addedIn(fiber.memoizedProps);
      if (date) return date;
    }
    return undefined;
  };
  for (const link of main.querySelectorAll("a[href], [data-testid=tracklist-row]")) {
    const target = link.matches("a") ? link : link.querySelector('a[href*="/track/"]');
    if (!target) continue;
    const card = link.closest("[data-testid=tracklist-row],[data-testid=card-container],[data-encore-id=card],[data-encore-id=listRow],[role=listitem],li");
    const row = card || link.parentElement?.parentElement;
    if (!row) continue;
    let primary = entityAnchor(row.querySelector('[data-testid=internal-track-link],[data-testid=title],[data-testid=card-title],[data-encore-id=cardTitle]'));
    if (!primary && card) {
      const anchors = [...row.querySelectorAll("a[href]")].filter(a=>/^\/(artist|album|playlist|track)\/[A-Za-z0-9]{22}$/.test(entityPath(a.href)));
      primary = anchors.find(a=>a.querySelector("img")) || anchors[0];
    }
    // Spotify includes linked artist credits and owners inside the same tile.
    // Only the primary entity of that tile belongs to this shelf.
    if (primary && entityPath(primary.href)!==entityPath(target.href)) continue;
    const url = new URL(target.href);
    const match = url.origin === location.origin && url.pathname.match(/^\/(?:intl-[\w-]+\/)?(album|artist|track|playlist)\/([A-Za-z\d]{22})\/?$/);
    if (!match) continue;
    const [,kind,id] = match, key = kind+":"+id;
    if (home && kind !== "track") {
      const section = target.closest("section");
      if (section && section.dataset.testid !== "home-page") {
        const shortcuts = !!section.querySelector('[data-testid=shortcut-image]');
        const title = (section.getAttribute("aria-label") || section.querySelector("h2,h3")?.textContent || "").trim();
        const id = section.querySelector('a[data-testid=see-all-link]')?.pathname || (shortcuts?"shortcuts":title);
        if (id && (title || shortcuts)) {
          if (!state.shelves.has(id)) state.shelves.set(id, {id,title,shortcuts,keys:new Set()});
          state.shelves.get(id).keys.add(key);
        }
      }
    }
    if (library && kind !== "track") continue;
    if (seen.has(key)) {
      const item = seenCards.get(key);
      if (item && !item.cover) item.cover = artwork(target) || artwork(row);
      continue;
    }
    if (detailRoute && kind === "track" && !target.closest('[data-testid=tracklist-row], [role=row]')) continue;
    const label = target.getAttribute("aria-labelledby")?.split(/\s+/).map(v=>document.getElementById(v)?.textContent?.trim()).filter(Boolean).join(" ");
    const name = (label || target.innerText?.trim() || target.getAttribute("aria-label") || row.querySelector('[data-testid=card-title], [data-encore-id="cardTitle"]')?.textContent?.trim() || row.querySelector("img[alt]")?.alt || "").split("\n")[0].trim();
    if (!name || name.length>240) continue;
    let cover = artwork(target) || artwork(row);
    // An artist page shows the artist's own photo on "Artist pick" and similar
    // cards. That portrait is not the cover of the album or playlist it links to.
    if (detailRoute?.[1] === "artist" && kind !== "artist" && /\/image\/ab676161|\/image\/ab6761670000/.test(cover || "")) cover = undefined;
    const credited = kind === "artist" ? [] : [...row.querySelectorAll('a[href*="/artist/"]')].filter(a=>entityPath(a.href)!==entityPath(target.href));
    const artist = [...new Set(credited.map(a=>a.textContent?.trim()).filter(Boolean))].join(", ");
    // The credited artists with their ids, so a playlist or album can borrow an artist's header picture.
    const credits = new Map(credited.map(a=>[entityPath(a.href).match(/^\/artist\/([A-Za-z0-9]{22})$/)?.[1],a.textContent?.trim()])
      .filter(([id,name])=>id && name));
    const creditIds = [...credits.keys()];
    const artists = kind !== "track" ? undefined : [...credits].map(([id,name])=>({id,name}));
    const clock = kind === "track" ? [...row.querySelectorAll("div,span")].map(node=>node.childElementCount ? "" : node.textContent?.trim() || "")
      .find(text=>/^\d{1,2}:\d{2}(?::\d{2})?$/.test(text)) : undefined;
    const duration = clock ? clock.split(":").reduce((total,part)=>total*60+Number(part),0) : undefined;
    seen.add(key);
    const album = kind==="track" ? row.querySelector('a[href*="/album/"]')?.textContent?.trim() : undefined;
    const entry = kind==="track" ? {uri:"spotify:track:"+id,title:name,artist,artists:artists?.length ? artists : undefined,album,cover,duration} : {id,kind,title:name,artist,cover,artistId:kind === "album" ? creditIds[0] : undefined};
    if (savedList && kind==="track") {
      // The saved tracks: the row's place in Spotify's list and, when the page holds it, the
      // date the track was saved, so the list keeps Spotify's order (newest first).
      const line = row.closest("[aria-rowindex]") || target.closest("[aria-rowindex]");
      const position = Number(line?.getAttribute("aria-rowindex"));
      if (position > 0) state.positions.set(entry.uri,position);
      const addedAt = savedAt(row, line || row);
      if (addedAt) entry.addedAt = addedAt;
    }
    seenCards.set(key,entry);
    catalog[kind==="track"?"tracks":kind==="artist"?"artists":kind==="album"?"albums":"playlists"].push(entry);
  }
  state.startedAt ||= Date.now();
  // A Library whose sidebar still shows no list after a few seconds is an empty library (a new
  // account): answered as empty rather than waited for until the reading gives up.
  const emptyLibrary = library && Date.now() - state.startedAt > (savedList ? 12000 : 6000);
  if (!seen.size && !emptyLibrary && !main.querySelector('[data-testid*="empty"],[data-encore-id=emptyState]')) return null;
  for (const [kind,items] of Object.entries(catalog)) {
    const accumulated = state.rows[kind] ||= new Map();
    for (const item of items) {
      const id = item.id || item.uri;
      const known = accumulated.get(id);
      if (!known || item.cover) accumulated.set(id,known?.addedAt && !item.addedAt ? {...item,addedAt:known.addedAt} : item);
    }
    catalog[kind] = [...accumulated.values()];
  }
  // Rows read out of order (Spotify reuses rows while scrolling) go back to their place.
  if (savedList && catalog.tracks.every(track=>state.positions.has(track.uri))) {
    catalog.tracks.sort((a,b)=>state.positions.get(a.uri)-state.positions.get(b.uri));
  }
  function scrollerOf(start) {
    let scroll = start;
    while (scroll && (scroll.scrollHeight <= scroll.clientHeight + 2 || !/(auto|scroll)/.test(getComputedStyle(scroll).overflowY))) scroll = scroll.parentElement;
    return scroll;
  }
  function advanceViewport(start, previous, fraction = .85) {
    const scroll = scrollerOf(start);
    if (!scroll) return true;
    const top = scroll.scrollTop;
    const end = top + scroll.clientHeight >= scroll.scrollHeight - 2;
    // Andrea, 17 Dec: «nella libreria sembra che non veda tutti i miei album e tutti i miei artisti».
    // The sidebar loads its next part only once its end is reached: two unchanged samples 90 ms apart
    // stopped the reading before it arrived (always 448 rows, once 120). The end counts as the end of
    // the list only after it has stayed the same for a few seconds.
    const still = end && top === previous.top && previous.height === scroll.scrollHeight;
    if (!still) previous.since = undefined; else previous.since ||= Date.now();
    const complete = still && Date.now() - previous.since >= 3000;
    previous.top = top;
    previous.height = scroll.scrollHeight;
    if (!end) scroll.scrollTop = top + Math.max(250, Math.floor(scroll.clientHeight * fraction));
    return complete;
  }
  state.main ||= {};
  const filtersOnly = library && ["all","","artists","albums","playlists"].includes(window.__asterLibraryFilter);
  // The saved tracks: the number Spotify announces for the list (its header row excluded).
  const grid = savedList && main.querySelector("[role=grid][aria-rowcount]");
  const total = grid ? Number(grid.getAttribute("aria-rowcount")) - 1 : NaN;
  let complete;
  const emptyShown = !!main.querySelector('[data-testid*="empty"],[data-encore-id=emptyState]');
  if (savedList && !grid) {
    // The list of saved tracks is not drawn yet: never answered as an empty list. Only Spotify's
    // own empty state, or a page that shows no list for long, means there are no saved tracks.
    complete = emptyShown || Date.now() - state.startedAt > 12000;
  } else if (savedList) {
    // Rows still being loaded by Spotify are waited for (a little) before scrolling past them:
    // a row scrolled past empty would never be read.
    const loadingRows = [...main.querySelectorAll("[role=row][aria-rowindex]")]
      .filter(line=>Number(line.getAttribute("aria-rowindex")) > 1 && !line.querySelector('a[href*="/track/"]'));
    if (loadingRows.length && (state.waits = (state.waits || 0) + 1) <= 25) complete = false;
    else {
      state.waits = 0;
      complete = advanceViewport(main,state.main);
      // At the end with rows missing: back to the first one missing, a few times at most.
      const scroll = complete && total > catalog.tracks.length && (state.rescans = (state.rescans || 0) + 1) <= 3 && scrollerOf(main);
      if (scroll) {
        const read = new Set(state.positions.values());
        let missing = 2;
        while (read.has(missing)) missing++;
        const sample = main.querySelector("[role=row][aria-rowindex]:not([aria-rowindex='1'])");
        const height = sample?.getBoundingClientRect().height || 56;
        const gridTop = grid.getBoundingClientRect().top - scroll.getBoundingClientRect().top + scroll.scrollTop;
        scroll.scrollTop = Math.max(0, gridTop + (missing - 2) * height - scroll.clientHeight / 3);
        state.main = {};
        complete = false;
      }
    }
  } else complete = filtersOnly || advanceViewport(main,state.main);
  // The saved tracks do not need the sidebar (the other lists come from it).
  const sidebarItem = library && !savedList && document.querySelector('[aria-labelledby*="listrow-title-spotify:"]');
  state.sidebar ||= {};
  // The lists of the Library come only from the sidebar. While it has drawn no row yet the list
  // is not read: the page waits for it (a library that is really empty is taken as such after a
  // few seconds), instead of answering with whatever the main view showed first.
  const sidebarComplete = sidebarItem ? advanceViewport(sidebarItem,state.sidebar,.55)
    : !library || savedList || Date.now() - state.startedAt > 6000;
  state.complete = complete && sidebarComplete;
  const output = {...catalog,scanned:state.complete};
  if (savedList && total >= 0) output.total = total;
  if (home) {
    const cards = new Map([...catalog.albums,...catalog.artists,...catalog.playlists].map(card=>[card.kind+":"+card.id,card]));
    output.sections = [...state.shelves.values()].map(({id,title,shortcuts,keys})=>{
      const visuals = new Set();
      const items = [...keys].map(key=>cards.get(key)).filter(card=>{
        if (!card) return false;
        if (!card.cover) return true;
        const alias = JSON.stringify([card.kind,card.title.trim().toLocaleLowerCase(),card.artist || "",card.cover]);
        if (visuals.has(alias)) return false;
        visuals.add(alias);
        return true;
      });
      return {id,title,shortcuts,items};
    }).filter(section=>section.items.length);
  }
  if (detailRoute) {
    const [,kind,id] = detailRoute;
    const title = [main.querySelector('[data-encore-id=adaptiveTitle]'),main.querySelector('[data-testid=entityTitle]'),main.querySelector('h1')]
      .map(node=>node?.textContent?.trim()).find(Boolean);
    if (title) {
      const header = main.querySelector('[data-testid=entity-header],[data-testid=artist-header]') || main.querySelector("h1")?.parentElement?.parentElement;
      const meta = document.querySelector('meta[property="og:image"]')?.content;
      const pictured = artwork(header);
      // An artist's header picture is not their portrait: the page's og:image is.
      const cover = (pictured && !/\/image\/ab676186/.test(pictured) ? pictured : undefined) || (meta?.startsWith("https://") ? hq(meta) : undefined);
      // The header picture: Spotify draws it as a background, inside the header or (artist
      // pages) in its own layer above it. An artist's portrait is never taken for it.
      const backgroundOf = node=>getComputedStyle(node).backgroundImage.match(/url\(["']?(https:\/\/[^"')]+)["']?\)/)?.[1];
      const bg = [header,...(header?.querySelectorAll('[style]') || []),
        ...(kind === "artist" ? main.querySelectorAll('[data-testid=background-image],[data-testid=artist-header-image],[style*="background-image"]') : [])]
        .filter(Boolean).map(backgroundOf).filter(url=>url && !/\/image\/ab676161/.test(url))
        .sort((a,b)=>Number(/\/image\/ab676186/.test(b))-Number(/\/image\/ab676186/.test(a)))
        .find(url=>kind !== "artist" || /\/image\/ab676186/.test(url) || !/\/image\/ab67616d/.test(url));
      // Only an author-written description is kept. Header lines such as
      // "Verified artist" or the listener counts are not a description.
      const description = kind === "artist" ? undefined : header?.querySelector('[data-testid*=description]')?.textContent?.trim() || undefined;
      const lines = (header?.innerText || "").split(/\n/).map(line=>line.trim()).filter(Boolean);
      const listeners = kind === "artist" ? lines.find(line=>line !== title && /\d/.test(line) && /[^\d\s.,'’KMB]/i.test(line) && line.length < 64) : undefined;
      const creators = [...(header?.querySelectorAll('[data-testid=creator-link],a[href*="/artist/"],a[href*="/user/"]') || [])];
      const creator = creators.find(link=>/^\/(artist|user)\//.test(entityPath(link.href)));
      const artistId = creator && entityPath(creator.href).match(/^\/artist\/([A-Za-z0-9]{22})$/)?.[1];
      output.detail = {kind,id,title,cover,background:bg,description,listeners,artistId,
        artist:kind === "artist" ? undefined : creator?.textContent?.trim() || header?.querySelector('[data-testid=creator-link]')?.textContent?.trim()};
    }
  }
  // While a long list is scanned, only its size is sent back; the rows are asked once at the end
  // (and now and then to show the progress), not on every step.
  if (window.__asterCatalogSummary) {
    const rows = [...catalog.tracks,...catalog.albums,...catalog.artists,...catalog.playlists];
    return {summary:true,scanned:output.scanned,total:output.total,entries:rows.length,art:rows.filter(row=>typeof row.cover==="string").length,
      sections:output.sections?.length || 0,detail:!!output.detail};
  }
  return output;
})()
