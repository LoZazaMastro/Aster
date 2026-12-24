(() => {
  if (self !== top || !["https://discord.com", "https://www.discord.com"].includes(location.origin)) return;
  // A never-visible WebView can defer file audio until a stream has played.
  // Feed silence once, with no microphone, output node or changes to Discord's player.
  if (document.hidden && typeof AudioContext === "function") {
    let context, element, timer;
    function release() {
      clearTimeout(timer);
      window.removeEventListener("pagehide", release);
      if (element) {
        element.pause();
        element.srcObject?.getTracks().forEach(track => track.stop());
        element.srcObject = null;
      }
      if (context) void context.close().catch(() => {});
      context = element = null;
    }
    try {
      context = new AudioContext();
      element = new Audio();
      element.srcObject = context.createMediaStreamDestination().stream;
      window.addEventListener("pagehide", release);
      timer = setTimeout(release, 3000);
      element.play().then(() => {
        if (!element) return;
        clearTimeout(timer);
        timer = setTimeout(release, 1000);
      }, release);
    } catch { release(); }
  }
  const path = /^\/channels\/@me\/(\d{16,20})\/?$/;
  const snowflake = value => typeof value === "string" && /^\d{16,20}$/.test(value);
  let currentRing;
  const incomingCalls = new Map();
  const recentEnds = new Map();
  const modules = new Map();
  const callModules = new WeakMap();
  const observers = new Map();
  const observerBindings = new WeakMap();
  let nextDiscovery = 0, messageRevision = 0;
  const reception = { rawMessages: 0, rawCalls: 0, messageRooms: 0, callRooms: 0 };
  let transportStage = "starting";
  const notices = [];
  const noticeIds = new Map();
  const receivedMessageIds = new Set();
  const possibleCalls = new Map();
  let wakePending = false;
  function wakeBridge() {
    if (wakePending) return;
    wakePending = true;
    queueMicrotask(() => {
      wakePending = false;
      try { window.chrome?.webview?.postMessage("aster-discord-events"); }
      catch { /* The host still checks for events periodically. */ }
    });
  }
  let runtimeProbe;
  function clientRuntimes(report = false) {
    const setTransport = stage => { if (report) transportStage = stage; };
    const shared = window.__asterRequire;
    const fallback = shared?.c ? [shared] : [];
    const chunks = window.webpackChunkdiscord_app;
    if (!Array.isArray(chunks) || typeof chunks.push !== "function") {
      if (!fallback.length) setTransport("chunk-list-missing");
      return fallback;
    }
    const loader = chunks.push;
    if (loader === Array.prototype.push) {
      if (!fallback.length) setTransport("chunk-loader-starting");
      return fallback;
    }
    const now = performance.now();
    if (runtimeProbe?.chunks === chunks && runtimeProbe.loader === loader &&
        (runtimeProbe.runtimes.length || now < runtimeProbe.retryAt)) {
      if (!runtimeProbe.runtimes.length && !fallback.length) setTransport(runtimeProbe.stage);
      return [...new Set([...runtimeProbe.runtimes, ...fallback])];
    }
    const runtimes = new Set();
    let called = false;
    let failed = false;
    const probe = [[Symbol("aster")], {}, require => {
      called = true;
      if (typeof require === "function" && require.c) runtimes.add(require);
    }];
    try {
      Reflect.apply(loader, chunks, [probe]);
    } catch { failed = true; }
    finally {
      // Chained loaders may append vendor chunks synchronously. Remove only this probe.
      const probeIndex = Array.prototype.indexOf.call(chunks, probe);
      if (probeIndex >= 0) Array.prototype.splice.call(chunks, probeIndex, 1);
    }
    const stage = failed ? "runtime-probe-failed" : called ? "runtime-cache-missing" : "runtime-callback-missing";
    runtimeProbe = { chunks, loader, runtimes: [...runtimes], retryAt: now + 2000, stage };
    if (!runtimes.size && !fallback.length) setTransport(stage);
    return [...new Set([...runtimeProbe.runtimes, ...fallback])];
  }

  function findModule(key, matches, cache = modules) {
    const runtimes = clientRuntimes();
    const cached = cache.get(key);
    if (cached && runtimes.includes(cached.runtime) &&
        exportsValue(cached.runtime.c[cached.id]?.exports, cached.name) === cached.candidate) return cached.candidate;
    const now = performance.now();
    if (cached?.retryAt > now && sameRuntimes(cached.runtimes, runtimes)) return;
    for (const runtime of runtimes) {
      for (const [id, module] of Object.entries(runtime.c)) {
        const exports = module?.exports;
        if (!exports || exports === window) continue;
        for (const name of new Set([undefined, "default", ...Object.keys(exports).slice(0, 40)])) {
          const candidate = exportsValue(exports, name);
          try {
            if (matches(candidate)) {
              cache.set(key, { candidate, runtime, id, name });
              return candidate;
            }
          } catch { /* Discord initializes some of its modules lazily. */ }
        }
      }
    }
    cache.set(key, { runtimes, retryAt: now + 1000 });
  }
  function sameRuntimes(previous, current) {
    return previous?.length === current.length && previous.every((runtime, index) => runtime === current[index]);
  }
  let dispatcherBindings;
  const fluxMethods = ["subscribe", "dispatch", "register", "unsubscribe", "addInterceptor"];
  function supportsFlux(candidate) {
    if (!candidate || candidate === window ||
        typeof candidate !== "object" && typeof candidate !== "function") return false;
    try {
      const prototype = Object.getOwnPropertyDescriptor(candidate, "constructor")?.value?.prototype;
      if (prototype === candidate) return false;
      return fluxMethods.every(name => {
        for (let owner = candidate, depth = 0; owner && depth < 6; owner = Object.getPrototypeOf(owner), depth++) {
          const method = Object.getOwnPropertyDescriptor(owner, name);
          if (method) return typeof method.value === "function";
        }
        return false;
      });
    } catch { return false; }
  }

  function exportsValue(exports, name) {
    if (name === undefined || !exports) return exports;
    try {
      const field = Object.getOwnPropertyDescriptor(exports, name);
      if (!field) return;
      if ("value" in field) return field.value;
      // Webpack/Rspack can expose an already initialized lexical binding by accessor.
      // Permit only a getter returning a bare identifier, never calls or member access.
      if (field.get && /^(?:\(\s*\)\s*=>\s*[$\w]+|function\s*\(\s*\)\s*\{\s*return\s+[$\w]+;?\s*\})$/.test(Function.prototype.toString.call(field.get))) {
        return field.get();
      }
    } catch { /* Wait for another check after circular initialization. */ }
  }

  function ownData(value, field) {
    try { return value && Object.getOwnPropertyDescriptor(value, field)?.value; }
    catch { return undefined; }
  }

  function hasProviderNotifications(dispatcher) {
    const type = "RPC_NOTIFICATION_CREATE";
    const listeners = ownData(ownData(dispatcher, "_subscriptions"), type);
    const ownListener = observerBindings.get(dispatcher)?.subscriptions.find(([name]) => name === type)?.[1];
    try {
      const size = Object.getOwnPropertyDescriptor(Set.prototype, "size").get.call(listeners);
      return size > Number(!!ownListener && Set.prototype.has.call(listeners, ownListener));
    } catch { return false; }
  }

  function hasConcreteRegistry(dispatcher) {
    const handler = ownData(dispatcher, "_actionHandlers");
    const subscriptions = ownData(dispatcher, "_subscriptions");
    if (!subscriptions || typeof subscriptions !== "object" || !Array.isArray(ownData(dispatcher, "_interceptors"))) return false;
    try {
      const mapSize = Object.getOwnPropertyDescriptor(Map.prototype, "size").get;
      mapSize.call(ownData(handler, "_nodes"));
      mapSize.call(ownData(handler, "_tokensByBand"));
      return true;
    } catch { return false; }
  }

  function findDispatchers() {
    // Both stores are registered with the dispatcher supplied to the client's FluxStore constructor.
    // This identifies the live account's event stream even when the runtime exports other dispatchers.
    const userDispatcher = ownData(clientStore("UserStore"), "_dispatcher");
    const roomDispatcher = ownData(clientStore("ChannelStore"), "_dispatcher");
    if (userDispatcher === roomDispatcher && supportsFlux(userDispatcher)) return [userDispatcher];
    try {
      const explicit = window.Vencord?.Webpack?.Common?.FluxDispatcher;
      if (supportsFlux(explicit) && hasConcreteRegistry(explicit)) return [explicit];
    } catch { /* An uninitialized common adapter falls back to the loaded client cache. */ }

    const runtimes = clientRuntimes(true);
    if (!runtimes.length) return [];
    const moduleCounts = runtimes.map(runtime => Object.keys(runtime.c).length);
    if (dispatcherBindings && sameRuntimes(dispatcherBindings.runtimes, runtimes) &&
        moduleCounts.every((count, index) => count === dispatcherBindings.moduleCounts[index]) &&
        dispatcherBindings.bindings.every(({ runtime, id, name, candidate }) =>
          exportsValue(runtime.c[id]?.exports, name) === candidate && supportsFlux(candidate))) {
      return subscriptionsFor(dispatcherBindings.bindings);
    }

    dispatcherBindings = undefined;
    const seen = new Set();
    const bindings = [];
    transportStage = moduleCounts.some(Boolean) ? "dispatcher-not-found" : "runtime-cache-empty";
    // Several client modules can export a dispatcher or re-export the same instance.
    // Observe distinct instances with the named interface and validate the events downstream.
    for (const runtime of runtimes) {
      for (const [id, module] of Object.entries(runtime.c)) {
        const exports = module?.exports;
        if (!exports || exports === window) continue;
        let names;
        try { names = Object.getOwnPropertyNames(exports).slice(0, 128); } catch { continue; }
        for (const name of [undefined, ...names]) {
          const candidate = exportsValue(exports, name);
          if (seen.has(candidate) || !supportsFlux(candidate)) continue;
          seen.add(candidate);
          bindings.push({ runtime, id, name, candidate });
        }
      }
    }
    if (bindings.length) {
      dispatcherBindings = { runtimes, bindings, moduleCounts };
      transportStage = "dispatcher-found";
    }
    return subscriptionsFor(bindings);
  }

  function subscriptionsFor(bindings) {
    const candidates = bindings.map(binding => binding.candidate);
    const concrete = candidates.filter(hasConcreteRegistry);
    const notificationDispatchers = concrete.filter(hasProviderNotifications);
    const selected = notificationDispatchers.length ? notificationDispatchers : concrete.length ? concrete : candidates;
    if (selected.length <= 6) return selected;
    transportStage = "dispatcher-ambiguous";
    return [];
  }

  function clientStore(name) {
    if (name === "UserStore" || name === "ChannelStore") {
      try {
        const exposed = window.Vencord?.Webpack?.Common?.[name];
        if (exposed) return exposed;
      } catch { /* The same account and channel shape checks run on the fallback. */ }
    }
    return findModule(name, value => value?.getName?.() === name);
  }
  const ownUser = () => clientStore("UserStore")?.getCurrentUser?.();
  function selfStatus(account) {
    const id = ownUser()?.id;
    if (!snowflake(id) || (account && id !== account)) return;
    const status = clientStore("PresenceStore")?.getStatus?.(id);
    if (status === "invisible") return "offline";
    return ["online", "idle", "dnd", "offline"].includes(status) ? status : undefined;
  }
  const clientChannel = id => clientStore("ChannelStore")?.getChannel?.(id);
  const directMessage = channel => channel?.type === 1 || channel?.type === 3;
  // The client cache uses camelCase, the wire format snake_case. Only the
  // selected profile has permission to refresh an absent or stale outbox.
  function activityTime(value) {
    if (typeof value === "number") return value < 1e11 ? value * 1000 : value;
    if (typeof value === "string" && /^\d{4}-\d{2}-\d{2}T/.test(value)) return Date.parse(value);
    return value instanceof Date ? value.getTime() : NaN;
  }
  function cachedOutbox(profile, now) {
    const fetched = profile?.lastFetched ?? profile?.last_fetched;
    if (fetched != null) {
      const age = now - activityTime(fetched);
      if (!(age >= 0 && age < 60_000)) return;
    }
    if (Array.isArray((profile?.outbox ?? profile)?.entries)) return profile;
  }
  function visibleCard(card, now) {
    const expires = card?.expires_at ?? card?.expiresAt ?? card?.expired_at ?? card?.expiredAt;
    return card && !card.hidden && !card.guild_id && !card.guildId && !card.channel_id && !card.channelId
      && (expires == null || activityTime(expires) > now);
  }
  function gameTitle(name) {
    const title = typeof name === "string" ? name.trim() : "";
    return title.length <= 120 ? title : "";
  }
  // Discord's own application icon, from the client's application cache only.
  function gameIcon(appId) {
    if (!snowflake(appId)) return;
    let icon;
    try {
      const app = clientStore("ApplicationStore")?.getApplication?.(appId);
      icon = app?.id === appId ? app.icon : undefined;
    } catch { /* The cache can be absent; the title is enough. */ }
    if (typeof icon === "string" && /^[a-f0-9]{32}$/i.test(icon)) return "https://cdn.discordapp.com/app-icons/" + appId + "/" + icon + ".png?size=64";
  }
  // Start of a live session: milliseconds or seconds, number or numeric string.
  function sessionStart(activity, now) {
    let value = activity?.timestamps?.start ?? activity?.created_at ?? activity?.createdAt;
    if (typeof value === "string" && /^\d{9,14}$/.test(value)) value = Number(value);
    const at = activityTime(value);
    return Number.isFinite(at) && at <= now + 60_000 && now - at < 7 * 86400000 ? Math.min(at, now) : undefined;
  }
  function gamePlatform(activity) {
    const platform = String(activity?.platform ?? "").toLowerCase();
    return platform === "xbox" ? "xbox" : /^ps\d?$/.test(platform) ? "playstation" : undefined;
  }
  function collectGames(entries, now, results, profileId, relationships) {
    for (const entry of entries) {
      const card = entry?.content_inventory_entry ?? entry?.contentInventoryEntry ?? entry?.content ?? entry;
      const id = card?.author_id ?? card?.authorId;
      if (!snowflake(id) || (profileId && id !== profileId) || !visibleCard(entry, now) || !visibleCard(card, now)
          || (card.author_type ?? card.authorType) !== 1 || (card.content_type ?? card.contentType) !== 1
          || (card.author_id && card.authorId && card.author_id !== card.authorId)
          || (Array.isArray(card.traits) && card.traits.some(trait => trait?.is_live || trait?.isLive))) continue;
      if (!profileId && (relationships?.isFriend?.(id) !== true || relationships.isBlocked?.(id)
          || relationships.isIgnored?.(id))) continue;
      const name = gameTitle(card.extra?.game_name ?? card.extra?.gameName);
      const ended = card.ended_at ?? card.endedAt;
      // Discord dates profile cards by their own snowflake when there is no end time.
      // Feed cards without an end time may still be live.
      const at = ended == null && profileId && snowflake(card.id)
        ? Number((BigInt(card.id) >> 22n) + 1420070400000n) : activityTime(ended);
      if (!name || !Number.isFinite(at) || at > now || now - at > 30 * 86400000) continue;
      const previous = results.get(id);
      const icon = gameIcon(card.extra?.application_id ?? card.extra?.applicationId);
      if (!previous || at > previous.at) results.set(id, icon ? { name, at, icon } : { name, at });
      else if (at === previous.at && name !== previous.name) results.set(id, { at });
    }
  }
  // An empty current profile supersedes the global feed, an unavailable one does not.
  function profileActivity(profile, id, now) {
    const outbox = profile?.outbox ?? profile;
    if (!Array.isArray(outbox?.entries)) return;
    for (const item of [profile, outbox]) {
      const owner = item.user_id ?? item.userId;
      if (!visibleCard(item, now) || (owner != null && owner !== id)) return null;
    }
    const recent = new Map();
    collectGames(outbox.entries, now, recent, id);
    const best = recent.get(id);
    return best?.name ? best : null;
  }

  function sharedGames(now, relationships) {
    const recent = new Map();
    const inventory = clientStore("ContentInventoryStore");
    if (!inventory?.getFeed) return recent;
    for (const feedId of ["global feed", "game profile feed"]) {
      const feed = inventory.getFeed(feedId);
      if (Array.isArray(feed?.entries) && visibleCard(feed, now)) collectGames(feed.entries, now, recent, undefined, relationships);
    }
    return recent;
  }
  // Only a unique account handle can recover a row without an avatar ID.
  // Legacy usernames with discriminators and display names are ambiguous.
  function friendHandle(id) {
    if (!snowflake(id) || !clientStore("RelationshipStore")?.isFriend?.(id)) return;
    const user = clientStore("UserStore")?.getUser?.(id);
    if (user?.id === id && String(user.discriminator) === "0") return user.username;
  }
  // Friend IDs come from this account's loaded relationships. Default avatars
  // are shared and may have no user ID anywhere in the visible row.
  function friendDirectory(account) {
    const users = clientStore("UserStore");
    const self = users?.getCurrentUser?.()?.id;
    if (!snowflake(self) || (account && self !== account)) return;
    const relations = clientStore("RelationshipStore");
    if (!relations?.isFriend || !users.getUser) return;
    let ids = relations.getFriendIDs?.() ?? relations.getFriendIds?.();
    if (!ids) {
      const known = relations.getRelationships?.();
      if (!known) return;
      ids = known instanceof Map ? known.keys() : Object.keys(known);
    }
    const rows = [];
    for (const id of new Set(ids)) {
      if (!snowflake(id) || id === self || !relations.isFriend(id) || relations.isBlocked?.(id)) continue;
      const user = users.getUser(id);
      if (user?.id !== id) return; // still loading, keep the page reader
      const name = (relations.getNickname?.(id) || user.globalName || user.global_name || user.username || "").trim().slice(0, 100);
      if (!name) return;
      const avatar = "https://cdn.discordapp.com/" + (user.avatar
        ? "avatars/" + id + "/" + user.avatar + ".png?size=64"
        : "embed/avatars/" + Number((BigInt(id) >> 22n) % 6n) + ".png");
      rows.push({ id, name, avatar, messageable: true });
    }
    return rows;
  }
  // Conversation → friend, for every loaded one-to-one DM. A pinned conversation
  // that Discord has not drawn still names its friend, so it is never listed twice.
  function dmOwners(account) {
    const self = ownUser()?.id;
    if (!snowflake(self) || (account && account !== self)) return;
    const channels = clientStore("ChannelStore");
    const relationships = clientStore("RelationshipStore");
    if (!channels || !relationships?.isFriend) return;
    let rooms;
    try { rooms = channels.getPrivateChannels?.() ?? channels.getMutablePrivateChannels?.(); } catch { return; }
    const owners = {};
    let count = 0;
    for (const room of rooms instanceof Map ? rooms.values() : Object.values(rooms ?? {})) {
      const list = room?.recipients ?? room?.rawRecipients;
      if (room?.type !== 1 || !snowflake(room.id) || !Array.isArray(list) || list.length !== 1) continue;
      const user = list[0]?.id ?? list[0];
      if (!snowflake(user) || user === self || relationships.isFriend(user) !== true || relationships.isBlocked?.(user)) continue;
      owners[room.id] = user;
      if (++count >= 300) break;
    }
    return owners;
  }
  // One lookup per widget read. Only a one-to-one DM identifies a player.
  // No profile request and no module or message data returned to the caller.
  function friendPresence(account) {
    const self = ownUser()?.id;
    if (!snowflake(self) || (account && account !== self)) return;
    const presence = clientStore("PresenceStore");
    const channels = clientStore("ChannelStore");
    const now = Date.now();
    const profiles = clientStore("ContentInventoryOutboxStore");
    const relationships = clientStore("RelationshipStore");
    const users = clientStore("UserStore");
    let recent;
    try { recent = sharedGames(now, relationships); } catch { /* Optional, independent of live presence. */ }
    if (!presence && !recent?.size && !profiles?.getUserOutbox) return;
    const read = new Map();
    // What this read could see, in numbers only: which of Discord's stores answered and how many friends had a
    // status, an activity, a game in progress, a recent game. No name, no title, no ID.
    const seen = { status: 0, activities: 0, games: 0, recent: 0 };
    const reader = (id, dm) => {
      if (!snowflake(id)) return;
      if (dm) {
        const channel = channels?.getChannel?.(id);
        if (channel?.type !== 1 || channel.id !== id) return;
        const list = channel.recipients ?? channel.rawRecipients;
        if (!Array.isArray(list) || list.length !== 1) return;
        id = list[0]?.id ?? list[0];
      }
      if (!snowflake(id) || id === self) return;
      if (users?.getCurrentUser?.()?.id !== self) return;
      const user = users?.getUser?.(id);
      if (user?.id !== id || user.bot || user.system || relationships?.isFriend?.(id) !== true
          || relationships.isBlocked?.(id) || relationships.isIgnored?.(id)) return;
      if (read.has(id)) return read.get(id);
      let current, activities;
      try {
        current = presence?.getStatus?.(id);
        activities = presence?.getActivities?.(id);
        if (current == null || activities == null) {
          const byUser = presence?.getState?.()?.presences;
          const cached = byUser?.get?.(id) ?? byUser?.[id];
          const owner = cached?.user?.id ?? cached?.userId ?? cached?.user_id;
          if (owner == null || owner === id) {
            current ??= cached?.status;
            activities ??= cached?.activities;
          }
        }
      } catch { /* The presence store can reload independently of the profile. */ }
      const status = current === "invisible" ? "offline"
        : ["online", "idle", "dnd", "offline"].includes(current) ? current : undefined;
      const games = status !== "offline" && Array.isArray(activities)
        ? activities.filter(a => a?.type === 0 && !a.hidden) : [];
      // Several sessions can report the same game. Distinct titles remain ambiguous.
      const titles = new Set(games.map(game => gameTitle(game.name)).filter(Boolean));
      // Two different games at once (a launcher left open and the game itself): the one started last is shown.
      const latest = () => games.filter(game => gameTitle(game.name))
        .reduce((best, game) => !best || (sessionStart(game, now) ?? 0) > (sessionStart(best, now) ?? 0) ? game : best, undefined);
      const title = titles.size === 1 ? titles.values().next().value : titles.size > 1 ? gameTitle(latest().name) : "";
      // The earliest session of that title, its platform and Discord's icon for it.
      const sessions = title ? games.filter(game => gameTitle(game.name) === title) : [];
      const starts = sessions.map(game => sessionStart(game, now)).filter(at => at !== undefined);
      const gameSince = starts.length ? Math.min(...starts) : undefined;
      const platforms = new Set(sessions.map(gamePlatform));
      const gamePlatformName = platforms.size === 1 ? platforms.values().next().value : undefined;
      const gameIconUrl = sessions.map(game => gameIcon(game.application_id ?? game.applicationId)).find(Boolean);
      let last = recent?.get(id);
      // A loaded profile can be the only source when the global feed is empty.
      // Never fetch or schedule a fetch from the widget.
      if (!title && profiles?.getUserOutbox) {
        try {
          const profile = cachedOutbox(profiles.getUserOutbox(id), now);
          const game = profileActivity(profile, id, now);
          if (game !== undefined) last = game;
        } catch { /* Optional, independent of global cards and presence. */ }
      }
      const result = { id, status, gameName: title || undefined,
        gameSince: title ? gameSince : undefined, gamePlatform: title ? gamePlatformName : undefined, gameIcon: title ? gameIconUrl : undefined,
        recentGame: !title && last?.name ? last : undefined };
      read.set(id, result);
      if (status) seen.status++;
      if (Array.isArray(activities) && activities.length) seen.activities++;
      if (result.gameName) seen.games++;
      if (result.recentGame) seen.recent++;
      return result;
    };
    reader.report = () => "stores presence/relations/users/feed/profiles " + [presence, relationships, users,
      clientStore("ContentInventoryStore"), profiles].map(store => store ? 1 : 0).join("/") + ", shared cards " + (recent ? recent.size : "unread")
      + ", friends read " + read.size + ": status " + seen.status + ", activity " + seen.activities + ", playing " + seen.games + ", recent " + seen.recent;
    return reader;
  }
  function voiceStore(name, flux) {
    if (!flux) return clientStore(name);
    let cache = callModules.get(flux);
    if (!cache) { cache = new Map(); callModules.set(flux, cache); }
    const bound = findModule(name, value => value?.getName?.() === name && ownData(value, "_dispatcher") === flux, cache);
    if (bound || clientRuntimes().length !== 1) return bound;
    const unbound = clientStore(name);
    return ownData(unbound, "_dispatcher") === undefined ? unbound : undefined;
  }
  const connectedChannel = flux => voiceStore("SelectedChannelStore", flux)?.getVoiceChannelId?.();
  function voiceConnected(channel, flux) {
    const state = voiceStore("RTCConnectionStore", flux);
    if (typeof state?.getChannelId === "function") {
      return state.getChannelId() === channel && state.getState?.() === "RTC_CONNECTED";
    }
    return rtc === "connected" || state?.getState?.() === "RTC_CONNECTED";
  }

  // Observe only the selected RTC store. A ringing DM, an invite or a second
  // peer for screen sharing cannot start the call clock.
  const clocks = new WeakMap();
  function watchClock(state) {
    if (!state?.getChannelId || !state.getState) return;
    let c = clocks.get(state);
    if (c) return c;
    c = {};
    clocks.set(state, c);
    c.change = () => {
      try {
        const channel = state.getChannelId();
        const status = state.getState();
        const connected = snowflake(channel) && status === "RTC_CONNECTED";
        if (!connected || channel !== c.channel) {
          // Only count a transition observed on this store. An already active
          // connection at subscription time has no proven start yet.
          c.since = connected && c.observed && c.listening ? Date.now() : undefined;
          c.duration = undefined;
        }
        c.channel = connected ? channel : undefined;
        c.observed = true;
      } catch { c.channel = c.since = c.duration = undefined; c.observed = false; }
    };
    c.change();
    if (typeof state.addChangeListener === "function" && typeof state.removeChangeListener === "function") {
      try { state.addChangeListener(c.change); c.listening = true; } catch { /* Optional clock. */ }
    }
    return c;
  }
  function connectedSince(channel, state) {
    const c = watchClock(state);
    if (!c) return;
    c.change();
    if (c.channel !== channel || !snowflake(channel)) return;
    if (c.since) return c.since;
    // The store does not publish units. For a call predating this view,
    // accept a duration only if two samples track monotonic elapsed time.
    const value = state.getDuration?.();
    if (!Number.isFinite(value) || value < 0) return;
    const now = performance.now(), old = c.duration;
    if (!old || value < old.value || now - old.at > 30000) {
      c.duration = { value, at: now };
      return;
    }
    const elapsed = now - old.at, delta = value - old.value;
    if (elapsed < 1000 || delta <= 0) return;
    const ms = Math.abs(delta - elapsed) <= 150 ? value :
      elapsed >= 4000 && Math.abs(delta * 1000 - elapsed) <= 1000 ? value * 1000 : undefined;
    if (ms > 0 && ms < 366 * 86400000) c.since = Date.now() - Math.round(ms);
    return c.since;
  }
  function releaseClock(flux) {
    const state = callModules.get(flux)?.get("RTCConnectionStore")?.candidate;
    const c = clocks.get(state);
    if (!c) return;
    clocks.delete(state);
    try { if (c.listening) state.removeChangeListener(c.change); } catch { /* Replaced client. */ }
  }
  function endRing(channel) {
    possibleCalls.delete(channel);
    const previous = incomingCalls.get(channel);
    if (!previous) return;
    recentEnds.set(channel, { user: previous.user, expires: performance.now() + 2000 });
    if (currentRing?.handle === previous.handle) currentRing = undefined;
    incomingCalls.delete(channel);
    wakeBridge();
  }
  function observeClient() {
    if (performance.now() < nextDiscovery) return;
    nextDiscovery = performance.now() + 2000;
    const selected = findDispatchers();
    for (const [flux, clear] of observers) {
      if (selected.includes(flux)) continue;
      observers.delete(flux);
      clear();
    }
    for (const flux of selected) if (!observers.has(flux)) subscribeClient(flux);
    if (observers.size) transportStage = "subscribed";
    else if (selected.length) transportStage = "dispatcher-subscribe-failed";
  }
  function bindClient(flux) {
    const verifiedElsewhere = channel => {
      const owner = incomingCalls.get(channel)?.flux;
      return owner && owner !== flux && observers.has(owner);
    };
    const ring = event => {
      reception.rawCalls++;
      const channel = event.channelId ?? event.channel_id;
      if (!snowflake(channel) || verifiedElsewhere(channel)) return;
      const ringing = Array.isArray(event.ringing) ? event.ringing.filter(snowflake).slice(0, 24) : undefined;
      const previous = possibleCalls.get(channel);
      if (previous?.flux && previous.flux !== flux && previous.ringing && !ringing?.includes(ownUser()?.id)) return;
      if (ringing || !previous?.flux) possibleCalls.set(channel, { ringing, flux, expires: performance.now() + 5000 });
      reconcileCalls();
    };
    const ended = event => {
      const channel = event.channelId ?? event.channel_id;
      if (!snowflake(channel) || verifiedElsewhere(channel)) return;
      const possibleOwner = possibleCalls.get(channel)?.flux;
      if (!incomingCalls.has(channel) && possibleOwner && possibleOwner !== flux) return;
      endRing(channel);
    };
    const message = event => {
      reception.rawMessages++;
      const author = event.message?.author?.id;
      const self = ownUser()?.id;
      if (snowflake(author) && snowflake(self) && author !== self) {
        const id = event.message.id;
        if (snowflake(id) && !receivedMessageIds.has(id)) {
          receivedMessageIds.add(id);
          if (receivedMessageIds.size > 64) receivedMessageIds.delete(receivedMessageIds.values().next().value);
          messageRevision++;
        }
        captureNotification(event, false);
      }
    };
    const logout = () => {
      releaseClock(flux);
      if (observers.size > 1 && snowflake(ownUser()?.id)) {
        // A transport closing is not proof that the shared account signs out.
        for (const [channel, call] of incomingCalls) if (call.flux === flux) endRing(channel);
        for (const [channel, candidate] of possibleCalls) if (candidate.flux === flux) possibleCalls.delete(channel);
        if (pending?.flux === flux) pending = undefined;
        return;
      }
      for (const channel of incomingCalls.keys()) endRing(channel);
      currentRing = undefined;
      pending = undefined;
      possibleCalls.clear();
      noticeIds.clear();
      receivedMessageIds.clear();
      notices.length = 0;
      messageRevision = 0;
    };
    const notification = event => captureNotification(event, true, flux);
    const voiceSelection = event => {
      if (snowflake(event.channelId)) queueMicrotask(() => {
        try { if (observers.has(flux)) watchClock(voiceStore("RTCConnectionStore", flux)); } catch { /* Optional clock. */ }
      });
      if (pending?.op === "call-accept" && pending.flux === flux && pending.channel === event.channelId) {
        reportAnswer("selection-observed");
      }
    };
    const listeners = new Map([["CALL_CREATE", ring], ["CALL_UPDATE", ring], ["CALL_DELETE", ended],
      ["VOICE_CHANNEL_SELECT", voiceSelection],
      ["MESSAGE_CREATE", message], ["RPC_NOTIFICATION_CREATE", notification], ["LOGOUT", logout], ["CONNECTION_CLOSED", logout]]);
    const subscriptions = [...listeners].map(([type, listener]) => [type, event => {
      if (observers.get(flux) !== clear) return;
      try { listener(event); } catch { /* Optional display cannot interrupt Discord. */ }
    }]);
    const clear = () => {
      releaseClock(flux);
      for (const [type, callback] of subscriptions) {
        try { flux.unsubscribe(type, callback); } catch { /* A replaced observer is inactive. */ }
      }
    };
    return { subscriptions, clear };
  }

  function subscribeClient(flux) {
    let binding = observerBindings.get(flux);
    if (!binding) {
      binding = bindClient(flux);
      observerBindings.set(flux, binding);
    }
    try {
      for (const [type, callback] of binding.subscriptions) flux.subscribe(type, callback);
      observers.set(flux, binding.clear);
    } catch {
      binding.clear();
      dispatcherBindings = undefined;
    }
  }

  function reconcileCalls() {
    const self = ownUser();
    if (!snowflake(self?.id)) return;
    for (const [channel, candidate] of possibleCalls) {
      if (performance.now() >= candidate.expires) { possibleCalls.delete(channel); continue; }
      const ringing = candidate.ringing ?? clientStore("CallStore")?.getCall?.(channel)?.ringing;
      if (!Array.isArray(ringing)) continue;
      if (!ringing.includes(self.id)) {
        if (candidate.ringing) endRing(channel);
        continue;
      }
      const room = clientChannel(channel);
      if (!directMessage(room)) continue;
      possibleCalls.delete(channel);
      if (incomingCalls.has(channel)) continue;
      reception.callRooms++;
      const other = (room.rawRecipients ?? room.recipients ?? []).find(user => (user?.id ?? user) !== self.id);
      const user = typeof other === "string" ? clientStore("UserStore")?.getUser?.(other) : other;
      const name = room.name || user?.globalName || user?.global_name || user?.username;
      const image = snowflake(user?.id) && /^[a-zA-Z0-9_]{1,128}$/.test(user?.avatar ?? "")
        ? "https://cdn.discordapp.com/avatars/" + user.id + "/" + user.avatar + ".png?size=64" : undefined;
      const peer = user?.id;
      const sameRing = currentRing && (currentRing.dm === channel || snowflake(peer) && currentRing.user === peer);
      recentEnds.delete(channel);
      incomingCalls.set(channel, { handle: sameRing ? currentRing.handle : "ring-" + crypto.randomUUID(),
        conversation: channel, user: peer, name, avatar: image, fromClient: true, flux: candidate.flux });
      wakeBridge();
    }
  }

  function textPreview(value, limit) {
    return typeof value === "string" ? value.replace(/[\u0000-\u001f\u007f]+/g, " ").trim().slice(0, limit) : "";
  }

  function captureNotification(event, provider, flux) {
    const message = event.message;
    const channel = event.channelId ?? event.channel_id ?? message?.channel_id ?? message?.channelId;
    const account = ownUser()?.id;
    const author = message?.author;
    if (!snowflake(channel) || !snowflake(account) || !snowflake(message?.id)
        || !snowflake(author?.id) || author.id === account) return;
    const room = clientChannel(channel);
    const dm = directMessage(room);
    const guild = message.guild_id ?? message.guildId ?? room?.guild_id ?? room?.guildId;
    if (!dm && !snowflake(guild)) return;
    if (!provider && dm) reception.messageRooms++;
    if (message.type === 3 && dm) {
      if (provider && !incomingCalls.has(channel) && !possibleCalls.has(channel)) {
        possibleCalls.set(channel, { flux, expires: performance.now() + 5000 });
        reconcileCalls();
      }
      return;
    }
    if (!provider && message.type !== undefined && ![0, 19, 20, 23].includes(message.type)) return;
    if (!provider) {
      const presence = clientStore("PresenceStore")?.getStatus?.(account);
      // Invisible hides the player from others: it does not ask for silence.
      if (presence === "dnd") return;
      const settings = clientStore("NotificationSettingsStore") ?? clientStore("UserGuildSettingsStore");
      if (settings?.isChannelMuted?.(dm ? null : guild, channel) || (!dm && settings?.isMuted?.(guild))) return;
    }
    // Raw message text carries Discord markup. Aster shows names and plain words, and never
    // reveals a spoiler. A message with no text is described by a marker Aster translates.
    const plain = value => {
      if (typeof value !== "string") return "";
      const named = id => {
        const user = (Array.isArray(message.mentions) ? message.mentions : []).find(entry => entry?.id === id)
          ?? clientStore("UserStore")?.getUser?.(id);
        return user?.globalName || user?.global_name || user?.username;
      };
      return value
        .replace(/\|\|[\s\S]+?\|\|/g, "▮▮▮")
        .replace(/```[\s\S]*?```/g, " ")
        .replace(/<@!?(\d{16,20})>/g, (_, id) => "@" + (named(id) || "…"))
        .replace(/<@&\d{16,20}>/g, "@…")
        .replace(/<#(\d{16,20})>/g, (_, id) => "#" + (clientChannel(id)?.name || "…"))
        .replace(/<a?:([a-zA-Z0-9_]{1,64}):\d{16,20}>/g, ":$1:")
        .replace(/<t:\d+(?::[a-zA-Z])?>/g, "")
        .replace(/<(https?:\/\/[^>\s]+)>/g, "$1")
        .replace(/(\*\*\*|\*\*|__|~~|`)/g, "")
        .replace(/^\s*(?:>>>|>|#{1,3}|-#)\s+/gm, "")
        .replace(/\s+/g, " ").trim();
    };
    const empty = (Array.isArray(message.sticker_items) && message.sticker_items.length) || (Array.isArray(message.stickerItems) && message.stickerItems.length)
      ? "[[aster:sticker]]"
      : message.attachments?.length ? "[[aster:attachment]]"
      : message.poll ? "[[aster:poll]]" : "";
    const author_name = event.title || author.globalName || author.global_name || author.username;
    const place = !dm && !event.title && typeof room?.name === "string" && room.name ? " · #" + room.name : "";
    const title = textPreview(author_name, 100 - Math.min(place.length, 40)) + place.slice(0, 40);
    const body = textPreview(event.body || plain(message.content) || plain(message.embeds?.[0]?.description) || empty, 300);
    if (!title || !body) return;
    const previous = noticeIds.get(message.id);
    // Discord's own notification, when available, supplies the text it intended to show.
    if (previous?.provider || (previous && !provider)) return;
    const avatar = /^[a-zA-Z0-9_]{1,128}$/.test(author.avatar ?? "")
      ? "https://cdn.discordapp.com/avatars/" + author.id + "/" + author.avatar + ".png?size=64" : undefined;
    const mentioned = !!message.mentioned || !!message.mention_everyone ||
      (Array.isArray(message.mentions) && message.mentions.some(user => (user?.id ?? user) === account));
    const notice = { id: message.id, channel, dm, mentioned, title, body, avatar };
    if (previous) {
      const index = notices.indexOf(previous.notice);
      if (index < 0) return;
      notices[index] = notice;
    } else notices.push(notice);
    noticeIds.set(message.id, { provider, notice });
    if (notices.length > 32) notices.shift();
    if (noticeIds.size > 64) noticeIds.delete(noticeIds.keys().next().value);
    wakeBridge();
  }
  const inputs = [
    /^(?:accept(?: (?:voice )?call)?|answer(?: call)?|join (?:voice )?call|accetta(?: (?:la )?chiamata(?: vocale)?)?|rispondi(?: alla chiamata)?|accepter(?: l’appel)?|annehmen|aceptar(?: llamada)?|принять(?: звонок)?)$/i,
    /^(?:decline(?: call)?|reject(?: call)?|ignore(?: call)?|rifiuta(?: (?:la )?chiamata)?|ignora(?: chiamata)?|refuser(?: l’appel)?|ablehnen|rechazar(?: llamada)?|отклонить(?: звонок)?)$/i,
  ];
  const start = /^(?:start (?:a )?voice call|voice call|avvia (?:una )?chiamata vocale|chiamata vocale|démarrer (?:un )?appel vocal|appel vocal|sprachanruf starten|iniciar (?:una )?llamada de voz|начать голосовой звонок)$/i;
  const leave = /^(?:disconnect(?: from voice)?|leave (?:voice(?: channel)?|call)|end call|disconnetti|termina chiamata|déconnecter|raccrocher|verbindung trennen|anruf beenden|desconectar|terminar llamada|отключиться|завершить звонок)$/i;
  function button(scope, labels) {
    return Array.from(scope.querySelectorAll('button,[role="button"]')).find(el => {
      if (!el.getClientRects().length || el.matches(':disabled,[aria-disabled="true"]')) return false;
      const labelledBy = el.getAttribute("aria-labelledby")?.split(/\s+/).map(id => document.getElementById(id)?.textContent).join(" ");
      const label = (el.getAttribute("aria-label") || labelledBy || el.getAttribute("title") || el.textContent || "").trim();
      return labels.test(label.replace(/\s*\((?:Ctrl|Alt|Shift|⌘)[^)]*\)\s*$/i, "").trim());
    });
  }
  function caller(box) {
    const pictures = [...box.querySelectorAll('img[src*="/avatars/"]')];
    const image = pictures.find(picture => picture.getClientRects().length);
    const nameElement = box.querySelector('[data-username],[class*="username" i],[class*="displayName" i]');
    const heading = box.querySelector('h1,h2,h3,[role="heading"]')?.textContent?.trim();
    const called = heading?.match(/^(.+?)\s+(?:is calling(?: you)?|ti sta chiamando|vous appelle|ruft dich an|te está llamando|звонит вам)[.!…]*$/iu)?.[1];
    const alt = image?.alt?.trim();
    const name = (nameElement?.getAttribute("data-username") || nameElement?.textContent || called
      || (alt && !/^(?:avatar|immagine del profilo|profile picture)$/i.test(alt) ? alt : "")).trim().slice(0, 100);
    const avatar = image?.currentSrc || image?.getAttribute("src") || "";
    return { name: name || undefined, avatar: avatar.length <= 640 ? avatar || undefined : undefined };
  }
  function avatarUserId(avatar) {
    if (!avatar) return undefined;
    try {
      const url = new URL(avatar);
      if (url.protocol === "https:" && !url.username && !url.password && !url.port &&
          ["cdn.discordapp.com", "media.discordapp.net"].includes(url.hostname)) {
        return /^\/avatars\/(\d{16,20})\//.exec(url.pathname)?.[1];
      }
    } catch { /* An unknown avatar cannot identify a caller. */ }
    return undefined;
  }
  function incoming() {
    observeClient();
    reconcileCalls();
    return incomingCalls.values().next().value ?? domIncoming();
  }

  function domIncoming() {
    const now = performance.now();
    for (const [channel, ended] of recentEnds) if (now >= ended.expires) recentEnds.delete(channel);
    // Match both audio actions on the same call surface. An «Accept» button in a friend request is unrelated.
    for (const box of document.querySelectorAll('[role="dialog"],[role="alertdialog"],[class*="incomingCall" i],[class*="callPopout" i]')) {
      const explicit = /incoming.?call|call.?popout/i.test(box.className) || /call|chiamata|appel|anruf|llamada|звон/i.test(
        [box.getAttribute("aria-label"), box.querySelector('h1,h2,h3,[role="heading"]')?.textContent,
          ...Array.from(box.querySelectorAll('button[aria-label],[role="button"][aria-label]'), el => el.getAttribute("aria-label"))].join(" "));
      if (!explicit) continue;
      // Other languages: the two buttons by the classes Discord gives them, never by their order.
      const styled = pattern => [...box.querySelectorAll('button,[role="button"]')].find(el => el.getClientRects().length && pattern.test(String(el.getAttribute("class"))));
      const accept = button(box, inputs[0]) || styled(/accept|join|colorGreen|positive/i), decline = button(box, inputs[1]) || styled(/decline|reject|deny|colorRed|critical/i);
      if (!accept || !decline || accept === decline) continue;
      const dm = Array.from(box.querySelectorAll('a[href]')).map(link => {
        try { const url = new URL(link.href, location.href); return url.origin === location.origin ? path.exec(url.pathname)?.[1] : undefined; } catch { return undefined; }
      }).find(Boolean);
      const { name, avatar } = caller(box);
      const user = avatarUserId(avatar);
      if (Array.from(recentEnds).some(([channel, ended]) => dm ? channel === dm : user && ended.user === user)) continue;
      const sameCaller = user && user === currentRing?.user || dm && dm === currentRing?.dm;
      const changedCaller = currentRing && (
        user && currentRing.user && user !== currentRing.user ||
        dm && currentRing.dm && dm !== currentRing.dm ||
        !sameCaller && name && currentRing.name && name !== currentRing.name
      );
      // The response handle belongs to this ring. A DM link or avatar can arrive after it starts.
      if (!currentRing || changedCaller || currentRing.box !== box && !sameCaller) {
        currentRing = { handle: "ring-" + crypto.randomUUID() };
      }
      currentRing.box = box;
      if (dm) currentRing.dm = dm;
      if (user) currentRing.user = user;
      if (name) currentRing.name = name;
      if (avatar) currentRing.avatar = avatar;
      return { handle: currentRing.handle, conversation: currentRing.dm, user: currentRing.user, accept, decline,
        name: currentRing.name, avatar: currentRing.avatar };
    }
    currentRing = undefined;
  }

  let mic = "idle", rtc = "idle";
  // Observe only the outcome of requests Discord already made. No mic request, track data or device ID is acquired here.
  const devices = navigator.mediaDevices;
  if (typeof devices?.getUserMedia === "function") try {
    const original = devices.getUserMedia.bind(devices);
    devices.getUserMedia = function(constraints) {
      const promise = original(constraints);
      if (constraints?.audio) {
        mic = "requested";
        promise.then(stream => { mic = stream.getAudioTracks().length ? "available" : "missing"; },
          error => { mic = ({NotAllowedError:"denied",NotFoundError:"missing",NotReadableError:"busy"})[error?.name] || "error"; });
      }
      return promise;
    };
  } catch { mic = "unobserved"; }
  if (typeof window.RTCPeerConnection === "function") try {
    const byState = new Map();
    window.RTCPeerConnection = new Proxy(window.RTCPeerConnection, { construct(target, args, receiver) {
      const peer = Reflect.construct(target, args, receiver);
      // Only counters survive beyond this peer. The observer retains no RTCPeerConnection or audio track.
      let previous;
      const sync = () => {
        if (previous) byState.set(previous, Math.max(0, (byState.get(previous) || 0) - 1));
        previous = peer.connectionState;
        if (previous !== "closed") byState.set(previous, (byState.get(previous) || 0) + 1);
        rtc = ["connected","connecting","failed","disconnected","new"].find(value => byState.get(value) > 0) || "closed";
      };
      peer.addEventListener("connectionstatechange", sync); sync();
      return peer;
    }});
  } catch { rtc = "unobserved"; }

  const active = () => {
    if (button(document, leave)) return true;
    const channel = connectedChannel();
    return snowflake(channel) && !!voiceConnected(channel);
  };
  let answerStage;
  function reportAnswer(stage) {
    answerStage = stage;
    wakeBridge();
  }

  function answerCall(ring, request, exactControl) {
    const flux = ring.flux;
    const selection = voiceStore("SelectedChannelStore", flux);
    const selected = selection?.getVoiceChannelId?.();
    if (selected === ring.conversation) return "pending";
    if (selected) return "busy";
    mic = "idle"; rtc = "idle";
    if (exactControl) {
      reportAnswer("client-control");
      exactControl.click();
      return "pending";
    }
    if (!observers.has(flux) || !selection) {
      reportAnswer("dispatcher-missing");
      return "unavailable";
    }
    const media = voiceStore("MediaEngineStore", flux);
    if (media?.isSupported?.() === false) {
      reportAnswer("media-unsupported");
      return "unavailable";
    }
    media?.getMediaEngine?.()?.interact?.();
    reportAnswer("selection-requested");
    // Join the existing DM through the dispatcher that delivered it, as in Playhub-Discord.
    const result = flux.dispatch({ type: "VOICE_CHANNEL_SELECT", channelId: ring.conversation, guildId: null,
      currentVoiceChannelId: selected, video: false, stream: false, lockVoiceStateForResume: false, bypassIdleUpdate: false });
    Promise.resolve(result).catch(() => { request.failed = true; });
    return "pending";
  }

  let pending, answeredVoice;
  function step(op, handle) {
    if (pending && (pending.op !== op || pending.handle !== handle)) return "busy";
    if (!pending) {
      if (op === "call-start") {
        if (incoming() || active()) return "busy";
        const actions = directMessage(clientChannel(handle)) &&
          findModule("start-call", value => typeof value?.startCall === "function");
        if (actions) {
          mic = "idle"; rtc = "idle";
          const request = pending = { op, handle, channel: handle, clicked: true, since: Date.now() };
          try { Promise.resolve(actions.startCall(handle)).catch(() => { request.failed = true; }); }
          catch { pending = undefined; return "unavailable"; }
        } else if (path.exec(location.pathname)?.[1] !== handle) {
          const link = document.querySelector('a[href="/channels/@me/' + handle + '"]');
          if (!link) return "notfound";
          link.click();
        }
      } else {
        const ring = incoming();
        if (ring?.handle !== handle) return "lost";
        if (ring.fromClient) {
          const declining = op === "call-decline";
          const request = { op, handle, channel: ring.conversation, flux: ring.flux, caller: ring.name, clicked: true, since: Date.now() };
          if (!declining) {
            const fallback = domIncoming();
            const exact = fallback && (fallback.conversation ? fallback.conversation === ring.conversation : fallback.user && fallback.user === ring.user);
            pending = request;
            try {
              const status = answerCall(ring, request, exact ? fallback.accept : undefined);
              if (status !== "pending") { pending = undefined; return status; }
            } catch { pending = undefined; return "unavailable"; }
          } else {
            const actions = findModule("stop-ringing", value => ["call", "ring", "stopRinging"].every(name => typeof value?.[name] === "function"));
            const fallback = !actions && domIncoming();
            if (!actions && (!fallback || (fallback.conversation ? fallback.conversation !== ring.conversation : !fallback.user || fallback.user !== ring.user)))
              return "unavailable";
            pending = request;
            request.waitForDecline = !!actions;
            try {
              if (!actions) fallback.decline.click();
              else Promise.resolve(actions.stopRinging(ring.conversation)).then(() => {
                if (pending !== request) return;
                request.declined = true;
                if (incomingCalls.get(request.channel)?.handle === handle) endRing(request.channel);
              }).catch(() => { request.failed = true; });
            } catch { pending = undefined; return "unavailable"; }
          }
        } else if (op === "call-accept") {
          mic = "idle"; rtc = "idle";
          ring.accept.click();
        } else ring.decline.click();
      }
      pending ??= { op, handle, channel: op === "call-start" ? handle : undefined,
        clicked: op !== "call-start", since: Date.now() };
    }
    let result = "pending";
    if (op === "call-start" && !pending.clicked && path.exec(location.pathname)?.[1] === handle) {
      const control = button(document.querySelector('header,[role="banner"]') || document, start) || button(document, start);
      if (control) { mic = "idle"; rtc = "idle"; control.click(); pending.clicked = true; }
    }
    if (op === "call-decline" && (pending.waitForDecline ? pending.declined : incoming()?.handle !== handle)) result = "done";
    if (op !== "call-decline" && pending.clicked) {
      if (["denied","missing","busy","error"].includes(mic)) result = "mic-" + mic;
      else if (rtc === "failed") result = "rtc-failed";
      else {
        const connected = pending.channel ? connectedChannel(pending.flux) === pending.channel &&
          voiceConnected(pending.channel, pending.flux) : active() || rtc === "connected";
        if (connected) {
          // A leave button may appear before getUserMedia rejects. Give permission/device errors time to surface.
          pending.voiceSince ??= Date.now();
          if (mic === "available" && rtc === "connected" || Date.now() - pending.voiceSince >= 900 && mic !== "requested")
            result = "done";
        } else {
          pending.voiceSince = undefined;
        }
      }
    }
    if (pending.failed) result = "unavailable";
    if (result === "pending" && Date.now() - pending.since > 7500) result = "timeout";
    if (result === "done" && op === "call-accept" && pending.flux && snowflake(pending.channel)) {
      answeredVoice = { channelId: pending.channel, caller: pending.caller, flux: pending.flux };
    }
    if (result !== "pending") pending = undefined;
    return result;
  }
  Object.defineProperty(window, "__asterDiscordCalls", {value: {
    connectedSince,
    voiceActive() {
      const channel = connectedChannel();
      return snowflake(channel) && voiceConnected(channel);
    },
    // A selected channel alone can be connecting or can still be the old call.
    // Unknown means the client does not expose a matching RTC snapshot.
    voiceJoined(guild, channel) {
      if (!snowflake(guild) || !snowflake(channel)) return false;
      const room = clientChannel(channel);
      if (room && (room.id !== channel || (room.guildId ?? room.guild_id) !== guild || ![2, 13].includes(room.type))) return false;
      const rtc = voiceStore("RTCConnectionStore");
      if (typeof rtc?.getState !== "function") return;
      const current = typeof rtc.getChannelId === "function" ? rtc.getChannelId() : connectedChannel();
      if (current !== channel || rtc.getState() !== "RTC_CONNECTED") return false;
      return room ? true : undefined;
    },
    selfStatus,
    friendPresence,
    dmOwners,
    cachedOutbox,
    profileActivity,
    currentAccountId() { const id = ownUser()?.id; return snowflake(id) ? id : undefined; },
    friendHandle,
    friendDirectory,
    // Read only already-loaded DM excerpts while the inbox is open. No channel change or read receipt.
    inbox(account, ids) {
      if (!snowflake(account) || ownUser()?.id !== account || !Array.isArray(ids)) return;
      const messages = clientStore("MessageStore");
      if (!messages) return;
      const lines = {};
      for (const id of ids.slice(0, 40)) {
        if (!snowflake(id)) continue;
        const room = clientChannel(id);
        if (room?.id !== id || ![1, 3].includes(room.type)) continue;
        const last = room.lastMessageId ?? room.last_message_id;
        const msg = (last && messages.getMessage?.(id, last)) ?? messages.getLastMessage?.(id);
        if (!snowflake(msg?.id) || (last && msg.id !== last) || (msg.channel_id ?? msg.channelId) !== id) continue;
        if (msg.deleted) { lines[id] = { id: msg.id, deleted: true }; continue; }
        const text = textPreview(msg.content, 180) || (msg.attachments?.length ? "[[aster:attachment]]" : "");
        if (text) lines[id] = { id: msg.id, text, author: "" };
      }
      return lines;
    },
    // A user ID and a channel ID are different. Verify the sole recipient even
    // when the client's direct index returns a candidate for this exact user.
    directChat(user) {
      if (!snowflake(user) || user === ownUser()?.id) return;
      const channels = clientStore("ChannelStore");
      if (!channels) return;
      const match = room => {
        const recipients = room?.recipients ?? room?.rawRecipients;
        return room?.type === 1 && snowflake(room.id) && Array.isArray(recipients) && recipients.length === 1
          && (recipients[0]?.id ?? recipients[0]) === user;
      };
      const indexed = channels.getDMFromUserId?.(user);
      const direct = typeof indexed === "string" ? channels.getChannel?.(indexed) : indexed;
      if (match(direct)) return direct.id;
      const rooms = channels.getPrivateChannels?.();
      const found = (rooms instanceof Map ? [...rooms.values()] : Object.values(rooms ?? {})).filter(match);
      if (found.length === 1) return found[0].id;
    },
    answeredVoice() {
      if (!answeredVoice) return undefined;
      const { channelId, caller, flux } = answeredVoice;
      if (connectedChannel(flux) !== channelId) {
        answeredVoice = undefined;
        return undefined;
      }
      return { channelId, caller, connected: voiceConnected(channelId, flux), engine: voiceStore("MediaEngineStore", flux),
        connection: voiceStore("RTCConnectionStore", flux), states: voiceStore("VoiceStateStore", flux) };
    },
    status(acknowledged) {
      if (pending && Date.now()-pending.since > 8500) pending = undefined;
      const call = incoming();
      const last = typeof acknowledged === "string" ? notices.findIndex(notice => notice.id === acknowledged) : -1;
      if (last >= 0) notices.splice(0, last + 1);
      return { ring: call?.handle || null, conversation: call?.conversation, caller: call?.name, avatar: call?.avatar, mic, rtc, messageRevision, answerStage,
        reception: { ...reception, subscribed: observers.size > 0, accountReady: snowflake(ownUser()?.id), transportStage },
        messages: notices.slice(0, 6), busy: !!pending || active() || rtc === "connecting" || rtc === "connected" };
    },
    step
  }});
})();
