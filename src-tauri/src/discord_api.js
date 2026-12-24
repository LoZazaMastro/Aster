(args => {
  // Discord's own data, read by id from inside the signed-in page: the client's stores (what the gateway
  // already told it) and its REST API with the page's own session. Nothing here depends on what the hidden
  // page has drawn, so a read for one server or conversation can never return another one's content.
  // Every call starts a job and answers "pending"; Aster then polls window.__asterJobs[job] until it is done.
  if (!["https://discord.com", "https://www.discord.com"].includes(location.origin)) return { ok: false, error: "unavailable" };
  const jobs = window.__asterJobs ??= {};
  const now = Date.now();
  for (const [id, old] of Object.entries(jobs)) if (now - old.at > 60_000) delete jobs[id];
  const job = { at: now, done: false, result: null };
  jobs[args.job] = job;

  const SNOWFLAKE = /^\d{16,20}$/;
  const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
  const fail = (code, status) => { const error = new Error(code); error.code = code; error.status = status; return error; };
  const cdn = "https://cdn.discordapp.com";

  // ---- The client's modules: found once in webpack's module cache, by their shape -------------------------
  const found = window.__asterFound ??= new Map();
  function modules() {
    if (window.__asterRequire) return window.__asterRequire;
    const chunk = window.webpackChunkdiscord_app;
    if (!chunk?.push) return null;
    let require = null;
    try { chunk.push([[Symbol("aster")], {}, r => { require = r; }]); chunk.pop(); } catch { return null; }
    if (require?.c) window.__asterRequire = require;
    return require?.c ? require : null;
  }
  function find(name, test) {
    if (found.has(name)) return found.get(name);
    const require = modules();
    if (!require) return null;
    for (const module of Object.values(require.c)) {
      const exported = module?.exports;
      if (!exported || exported === window) continue;
      const candidates = [exported];
      try { if (exported.default) candidates.push(exported.default); } catch { /* a getter that throws */ }
      if (typeof exported === "object") for (const key of Object.keys(exported).slice(0, 40)) {
        try { const value = exported[key]; if (value && (typeof value === "object" || typeof value === "function")) candidates.push(value); } catch { /* ignore */ }
      }
      for (const candidate of candidates) {
        try { if (test(candidate)) { found.set(name, candidate); return candidate; } } catch { /* ignore */ }
      }
    }
    return null;
  }
  const store = name => find("store:" + name, value => typeof value?.getName === "function" && typeof value?.addChangeListener === "function" && value.getName() === name);
  const call = (target, method, ...rest) => { try { return typeof target?.[method] === "function" ? target[method](...rest) : undefined; } catch { return undefined; } };
  const http = () => find("http", value => typeof value?.get === "function" && typeof value?.post === "function" && typeof value?.patch === "function"
    && typeof value?.put === "function" && typeof value?.del === "function");
  function token() {
    const auth = find("auth", value => typeof value?.getToken === "function" && typeof value?.setToken === "function");
    const fromStore = call(auth, "getToken");
    if (typeof fromStore === "string" && fromStore) return fromStore;
    // Discord hides window.localStorage; a fresh frame of the same origin still reads it.
    try {
      const frame = document.createElement("iframe");
      frame.style.display = "none";
      document.body.appendChild(frame);
      const saved = frame.contentWindow.localStorage.getItem("token");
      frame.remove();
      return saved ? JSON.parse(saved) : null;
    } catch { return null; }
  }

  // ---- REST, through the client's own HTTP helper (its headers, its rate limits), else a plain fetch -----
  async function rest(method, url, { query, body } = {}) {
    const helper = http();
    if (helper) {
      try {
        const response = await helper[method === "DELETE" ? "del" : method.toLowerCase()]({ url, query, body, oldFormErrors: true, retries: 1 });
        return { ok: true, status: response?.status ?? 200, body: response?.body };
      } catch (error) {
        if (error && typeof error.status === "number" && error.status > 0) return { ok: false, status: error.status, body: error.body };
      }
    }
    const auth = token();
    if (!auth) throw fail("unavailable");
    const search = query ? "?" + new URLSearchParams(Object.entries(query).filter(([, value]) => value != null).map(([key, value]) => [key, String(value)])) : "";
    for (let attempt = 0; attempt < 2; attempt++) {
      const response = await fetch("/api/v9" + url + search, { method, credentials: "include",
        headers: { Authorization: auth, ...(body ? { "Content-Type": "application/json" } : {}) }, body: body ? JSON.stringify(body) : undefined });
      const text = await response.text();
      let json = null;
      try { json = text ? JSON.parse(text) : null; } catch { /* not JSON */ }
      if (response.status === 429 && attempt === 0 && Number(json?.retry_after) <= 3) { await sleep(Number(json.retry_after) * 1000 + 50); continue; }
      return { ok: response.ok, status: response.status, body: json };
    }
    return { ok: false, status: 429, body: null };
  }
  async function need(method, url, options) {
    const response = await rest(method, url, options);
    if (response.ok) return response.body;
    throw fail(response.status === 403 || response.status === 401 ? "forbidden" : response.status === 404 ? "notfound" : response.status === 429 ? "ratelimited" : "failed", response.status);
  }

  // ---- Small helpers -------------------------------------------------------------------------------------
  const me = () => call(store("UserStore"), "getCurrentUser") || window.__asterMe || null;
  const myId = () => me()?.id;
  const dateOf = id => { try { return new Date(Number((BigInt(id) >> 22n) + 1420070400000n)).toISOString(); } catch { return undefined; } };
  const avatarOf = (user, size = 64) => {
    if (!user?.id) return undefined;
    if (user.avatar) return `${cdn}/avatars/${user.id}/${user.avatar}.${String(user.avatar).startsWith("a_") ? "gif" : "png"}?size=${size}`;
    let index = 0;
    try { index = Number((BigInt(user.id) >> 22n) % 6n); } catch { /* keep 0 */ }
    return `${cdn}/embed/avatars/${index}.png`;
  };
  const memberOf = (guild, user) => guild && user ? call(store("GuildMemberStore"), "getMember", guild, user) : undefined;
  const nameOf = (user, guild, member) => {
    if (!user) return "";
    const nick = member?.nick || memberOf(guild, user.id)?.nick;
    const known = call(store("UserStore"), "getUser", user.id);
    return String(nick || user.global_name || user.globalName || known?.globalName || user.username || known?.username || "").slice(0, 100);
  };
  const userById = id => call(store("UserStore"), "getUser", id);
  const channelById = id => call(store("ChannelStore"), "getChannel", id);
  const guildById = id => call(store("GuildStore"), "getGuild", id);
  const roleList = async guild => {
    const cache = window.__asterRoles ??= new Map();
    if (cache.has(guild) && now - cache.get(guild).at < 120_000) return cache.get(guild).roles;
    let roles = call(store("GuildRoleStore"), "getRolesSnapshot", guild) || call(store("GuildRoleStore"), "getSortedRoles", guild)
      || call(store("GuildStore"), "getRoles", guild) || guildById(guild)?.roles;
    if (roles && !Array.isArray(roles)) roles = Object.values(roles);
    if (!roles?.length) {
      const response = await rest("GET", `/guilds/${guild}/roles`);
      roles = response.ok && Array.isArray(response.body) ? response.body : [];
    }
    const list = roles.map(role => ({ id: String(role.id), name: String(role.name || ""), color: role.color || role.colors?.primary_color || 0,
      position: role.position ?? 0, hoist: !!role.hoist, permissions: role.permissions }));
    cache.set(guild, { at: now, roles: list });
    return list;
  };
  const hex = color => color ? "#" + Number(color).toString(16).padStart(6, "0") : undefined;

  // Permissions, from the client's store; computed from roles and overwrites only when it is missing.
  const BIT = { view: 1024n, send: 2048n, connect: 1048576n, admin: 8n, threadSend: 274877906944n };
  function storeCan(bit, channel) {
    const permissions = store("PermissionStore");
    if (!permissions?.can) return undefined;
    try { return !!permissions.can(bit, channel); } catch { /* older clients take numbers */ }
    try { return !!permissions.can(Number(bit), channel); } catch { return undefined; }
  }
  async function computedPermissions(guild) {
    const info = await rest("GET", `/guilds/${guild}`);
    const roles = info.ok && Array.isArray(info.body?.roles) ? info.body.roles : [];
    let mine = memberOf(guild, myId())?.roles;
    if (!mine) {
      const member = await rest("GET", `/users/@me/guilds/${guild}/member`);
      mine = member.ok && Array.isArray(member.body?.roles) ? member.body.roles : [];
    }
    const owner = info.body?.owner_id && info.body.owner_id === myId();
    let base = BigInt(roles.find(role => role.id === guild)?.permissions ?? 0);
    for (const role of roles) if (mine.includes(role.id)) base |= BigInt(role.permissions ?? 0);
    const all = owner || (base & BIT.admin) === BIT.admin;
    return channel => {
      if (all) return ~0n;
      let value = base;
      const overwrites = channel.permission_overwrites || [];
      const everyone = overwrites.find(entry => entry.id === guild);
      if (everyone) value = (value & ~BigInt(everyone.deny)) | BigInt(everyone.allow);
      let allow = 0n, deny = 0n;
      for (const entry of overwrites) if (entry.type === 0 && entry.id !== guild && mine.includes(entry.id)) { allow |= BigInt(entry.allow); deny |= BigInt(entry.deny); }
      value = (value & ~deny) | allow;
      const member = overwrites.find(entry => entry.type === 1 && entry.id === myId());
      if (member) value = (value & ~BigInt(member.deny)) | BigInt(member.allow);
      return value;
    };
  }

  // ---- Messages: Discord's message objects, in the shape Aster draws -------------------------------------
  const IMAGE = /\.(png|jpe?g|gif|webp|avif|bmp)(?:$|\?)/i;
  const SYSTEM = { 1: "added", 2: "removed", 3: "call", 4: "renamed", 5: "icon", 6: "pinned", 7: "joined", 8: "boost", 9: "boost", 10: "boost", 11: "boost",
    12: "follow", 18: "thread", 24: "automod", 46: "poll" };
  function media(url, proxy) { return /^https:\/\//.test(proxy || "") ? proxy : /^https:\/\//.test(url || "") ? url : undefined; }
  function embedOf(embed) {
    const fields = (embed.fields || []).slice(0, 12).map(field => ({ name: String(field.name || "").slice(0, 256), value: String(field.value || "").slice(0, 1024), inline: !!field.inline }));
    return { provider: embed.provider?.name?.slice(0, 120), author: embed.author?.name?.slice(0, 256), title: embed.title?.slice(0, 256), url: /^https?:\/\//.test(embed.url || "") ? embed.url : undefined,
      description: embed.description?.slice(0, 2000), fields: fields.length ? fields : undefined, color: hex(embed.color),
      image: media(embed.image?.url, embed.image?.proxy_url), thumbnail: media(embed.thumbnail?.url, embed.thumbnail?.proxy_url),
      footer: embed.footer?.text?.slice(0, 256), video: embed.type === "video" || undefined };
  }
  function componentsOf(list, out) {
    for (const component of list || []) {
      if (!component) continue;
      if (component.type === 2 && component.style === 5 && /^https?:\/\//.test(component.url || "")) out.links.push({ label: String(component.label || component.emoji?.name || component.url).slice(0, 80), url: component.url });
      else if (component.type === 10 && component.content) out.blocks.push(String(component.content).slice(0, 2000));
      else if (component.type === 12) for (const item of component.items || []) { const src = media(item.media?.url, item.media?.proxy_url); if (src) out.images.push(src); }
      if (component.components) componentsOf(component.components, out);
      if (component.accessory) componentsOf([component.accessory], out);
    }
  }
  function messageOf(message, guild, roles) {
    const source = !message.content && message.message_snapshots?.[0]?.message ? message.message_snapshots[0].message : message;
    const forwarded = source !== message || undefined;
    const author = message.author || {};
    const system = SYSTEM[message.type];
    const images = [], files = [], embeds = [], links = [], blocks = [];
    for (const file of source.attachments || []) {
      const image = /^image\//.test(file.content_type || "") || (!file.content_type && IMAGE.test(file.filename || ""));
      if (image && media(file.url, file.proxy_url)) images.push(media(file.url, file.proxy_url));
      else files.push({ name: String(file.filename || "file").slice(0, 120), url: file.url, size: file.size, video: /^video\//.test(file.content_type || "") || undefined });
    }
    let text = String(source.content || "");
    for (const embed of source.embeds || []) {
      if (embed.type === "image" || embed.type === "gifv") {
        const src = media(embed.thumbnail?.url || embed.image?.url, embed.thumbnail?.proxy_url || embed.image?.proxy_url);
        if (src) images.push(src);
        // A message that is only the picture's link shows the picture, as Discord does.
        if (embed.url && text.trim() === embed.url) text = "";
        continue;
      }
      if (embeds.length < 4) embeds.push(embedOf(embed));
    }
    const parts = { links, blocks, images };
    componentsOf(source.components, parts);
    if (blocks.length) text = [text, ...blocks].filter(Boolean).join("\n");
    const users = {}, rolesUsed = {}, channels = {};
    for (const user of message.mentions || []) users[user.id] = nameOf(user, guild, user.member);
    for (const id of text.match(/<@!?(\d{16,20})>/g)?.map(found => found.replace(/\D/g, "")) || []) if (!users[id]) { const known = userById(id); if (known) users[id] = nameOf(known, guild); }
    for (const id of new Set([...(message.mention_roles || []), ...(text.match(/<@&(\d{16,20})>/g)?.map(found => found.replace(/\D/g, "")) || [])])) {
      const role = roles?.find(entry => entry.id === id);
      if (role) rolesUsed[id] = { name: role.name, color: hex(role.color) };
    }
    for (const id of text.match(/<#(\d{16,20})>/g)?.map(found => found.replace(/\D/g, "")) || []) {
      const channel = channelById(id) || message.mention_channels?.find(entry => entry.id === id) || window.__asterChannelNames?.get(id);
      if (channel?.name) channels[id] = String(channel.name).slice(0, 100);
    }
    const reference = message.referenced_message;
    const reply = message.type === 19 || reference ? reference
      ? { author: nameOf(reference.author, guild, reference.member), text: String(reference.content || "").slice(0, 200), id: reference.id, attachment: !reference.content && !!reference.attachments?.length || undefined }
      : { author: "", text: "", deleted: true } : undefined;
    const reactions = (message.reactions || []).slice(0, 20).map(reaction => {
      const emoji = reaction.emoji || {};
      return { emoji: emoji.id ? ":" + emoji.name + ":" : String(emoji.name || ""), key: emoji.id ? emoji.name + ":" + emoji.id : String(emoji.name || ""),
        image: emoji.id ? `${cdn}/emojis/${emoji.id}.${emoji.animated ? "gif" : "webp"}?size=48` : undefined,
        count: reaction.count_details ? (reaction.count_details.normal || 0) + (reaction.count_details.burst || 0) : reaction.count || 0, me: !!(reaction.me || reaction.me_burst) || undefined };
    }).filter(reaction => reaction.emoji && reaction.count);
    const stickers = (message.sticker_items || []).filter(sticker => sticker.format_type !== 3).map(sticker => ({ name: sticker.name,
      image: `https://media.discordapp.net/stickers/${sticker.id}.${sticker.format_type === 4 ? "gif" : "png"}?size=160` }));
    const mine = !!author.id && author.id === myId();
    return { id: message.id, author: system ? "" : nameOf(author, guild, message.member), authorId: author.id, avatar: avatarOf(author), mine: mine || undefined,
      bot: !!author.bot || undefined, time: message.timestamp || dateOf(message.id), edited: message.edited_timestamp || undefined,
      text: text.slice(0, 4000), system: system || undefined, highlight: system ? nameOf(message.mentions?.[0] || author, guild) || undefined : undefined,
      wave: message.type === 7 || undefined, forwarded,
      images: images.length ? [...new Set(images)].slice(0, 6) : undefined, files: files.length ? files.slice(0, 6) : undefined,
      embeds: embeds.length ? embeds : undefined, links: links.length ? links.slice(0, 10) : undefined, stickers: stickers.length ? stickers : undefined,
      reactions: reactions.length ? reactions : undefined, reply, pinned: !!message.pinned || undefined,
      refs: Object.keys(users).length || Object.keys(rolesUsed).length || Object.keys(channels).length ? { users, roles: rolesUsed, channels } : undefined };
  }

  // ---- Channels of a server, as Discord's sidebar lists them ----------------------------------------------
  const TEXT = new Set([0, 5, 15, 16]), VOICE = new Set([2, 13]);
  const KIND = { 0: "text", 5: "announcement", 15: "forum", 16: "media", 2: "voice", 13: "stage" };
  const byPosition = (a, b) => (a.position ?? 0) - (b.position ?? 0) || (BigInt(a.id) < BigInt(b.id) ? -1 : 1);
  function voiceUsers(guild, channel, states = store("VoiceStateStore")) {
    let list = call(states, "getVoiceStatesForChannel", channel);
    const values = rows => typeof rows?.values === "function" ? [...rows.values()] : Object.values(rows || {});
    if (list && !Array.isArray(list)) list = values(list);
    if (!list?.length) {
      const all = call(states, "getVoiceStates", guild);
      list = values(all).filter(state => (state?.channelId ?? state?.channel_id) === channel);
    }
    const speaking = store("SpeakingStore");
    const seen = new Set();
    return list.filter(state => {
      const id = state?.userId ?? state?.user_id;
      if (!SNOWFLAKE.test(id) || seen.has(id) || (state.channelId ?? state.channel_id ?? channel) !== channel) return false;
      seen.add(id);
      return true;
    }).slice(0, 50).map(state => {
      const id = state.userId ?? state.user_id;
      const user = userById(id) || state.member?.user || { id };
      return { id, name: nameOf(user, guild) || id, avatar: avatarOf(user, 48),
        muted: !!(state.selfMute ?? state.self_mute) || !!state.mute || undefined, deafened: !!(state.selfDeaf ?? state.self_deaf) || !!state.deaf || undefined,
        video: !!(state.selfVideo ?? state.self_video) || undefined, streaming: !!(state.selfStream ?? state.self_stream) || undefined,
        speaking: !!call(speaking, "isSpeaking", id) || undefined };
    });
  }
  async function guildChannels(guild) {
    const channels = store("ChannelStore");
    let all = [];
    const mutable = call(channels, "getMutableGuildChannelsForGuild", guild);
    if (mutable) all = Object.values(mutable);
    if (!all.length) {
      const grouped = call(store("GuildChannelStore"), "getChannels", guild);
      for (const value of Object.values(grouped || {})) if (Array.isArray(value)) for (const entry of value) if (entry?.channel) all.push(entry.channel);
    }
    all = [...new Map(all.filter(channel => channel?.id).map(channel => [channel.id, channel])).values()];
    let can = channel => storeCan(BIT.view, channel);
    let canConnect = channel => storeCan(BIT.connect, channel);
    if (!all.length || can(all[0]) === undefined) {
      if (!all.length) all = await need("GET", `/guilds/${guild}/channels`);
      const permissions = await computedPermissions(guild);
      can = channel => (permissions(channel) & BIT.view) === BIT.view;
      canConnect = channel => (permissions(channel) & BIT.connect) === BIT.connect;
    }
    const names = window.__asterChannelNames ??= new Map();
    for (const channel of all) if (channel?.id && channel.name) names.set(channel.id, { name: channel.name });
    const read = store("ReadStateStore");
    const visible = all.filter(channel => (TEXT.has(channel.type) || VOICE.has(channel.type) || channel.type === 4) && can(channel));
    const categories = visible.filter(channel => channel.type === 4).sort(byPosition);
    const under = parent => {
      const children = visible.filter(channel => channel.type !== 4 && (channel.parent_id ?? channel.parentId ?? null) === parent);
      return [...children.filter(channel => TEXT.has(channel.type)).sort(byPosition), ...children.filter(channel => VOICE.has(channel.type)).sort(byPosition)];
    };
    const entry = (channel, category) => {
      const voice = VOICE.has(channel.type);
      const users = voice ? voiceUsers(guild, channel.id) : undefined;
      const limit = channel.user_limit ?? channel.userLimit ?? 0;
      return { id: channel.id, name: String(channel.name || "").slice(0, 100), kind: KIND[channel.type] || "text", category: category?.name?.slice(0, 100), categoryId: category?.id,
        hasUnread: !voice && !!call(read, "hasUnread", channel.id) || undefined, mentions: call(read, "getMentionCount", channel.id) || undefined,
        users: users?.map(user => user.name), userAvatars: users?.map(user => user.avatar ?? null), voiceUsers: users?.length ? users : undefined,
        locked: voice && canConnect(channel) === false || undefined, limit: voice && limit ? limit : undefined,
        topic: channel.topic ? String(channel.topic).slice(0, 300) : undefined, nsfw: !!channel.nsfw || undefined };
    };
    const list = under(null).map(channel => entry(channel));
    for (const category of categories) {
      const children = under(category.id);
      // An empty category is not drawn, as in Discord's sidebar for a member who sees none of its channels.
      for (const channel of children) list.push(entry(channel, category));
    }
    return list;
  }

  async function guildsList() {
    const sorted = store("SortedGuildStore");
    const guilds = store("GuildStore");
    const read = store("GuildReadStateStore") || store("ReadStateStore");
    const folders = call(sorted, "getGuildFolders");
    const make = (id, folder) => {
      const guild = call(guilds, "getGuild", id);
      if (!guild) return null;
      return { id, name: String(guild.name || "").slice(0, 100), avatar: guild.icon ? `${cdn}/icons/${id}/${guild.icon}.${String(guild.icon).startsWith("a_") ? "gif" : "png"}?size=96` : undefined,
        folder, mentions: call(read, "getMentionCount", id) || undefined, hasUnread: !!call(read, "hasUnread", id) || undefined };
    };
    // The answer says how far its order can be trusted (src/discordGuildOrder.ts keeps one order for every list):
    // `sorted` only when the store's order is the player's own, that is once the client is connected and has
    // their settings (folders and positions come with them); `order` names every server, also those the client
    // has not loaded yet, so a list that lacks some (`partial`) neither drops them nor moves the others.
    const settled = call(store("GatewayConnectionStore"), "isConnected") !== false && call(store("UserSettingsProtoStore"), "hasLoaded", 1) !== false;
    const answer = (list, order, named) => ({ guilds: list, order, folders: named, sorted: settled, partial: list.length < order.length });
    if (Array.isArray(folders) && folders.length) {
      const list = [], order = [];
      for (const folder of folders) {
        const ids = (folder.guildIds || folder.guild_ids || []).filter(id => SNOWFLAKE.test(String(id))).map(String);
        const name = folder.folderId != null && ids.length > 1 ? String(folder.folderName || folder.folder_name || "").slice(0, 100) || "​" : undefined;
        for (const id of ids) { order.push(id); const entry = make(id, name); if (entry) list.push(entry); }
      }
      if (list.length) return answer(list, order, true);
    }
    const flat = call(sorted, "getFlattenedGuildIds");
    if (Array.isArray(flat) && flat.length) {
      const order = flat.filter(id => SNOWFLAKE.test(String(id))).map(String);
      const list = order.map(id => make(id)).filter(Boolean);
      // Discord's order, without the folders: the interface keeps the folders it knew.
      if (list.length) return answer(list, order, false);
    }
    const body = await need("GET", "/users/@me/guilds");
    // Every server, but not in the player's order: the interface keeps the last order it was given.
    return { sorted: false, partial: false, guilds: (body || []).map(guild => ({ id: guild.id, name: String(guild.name || "").slice(0, 100),
      avatar: guild.icon ? `${cdn}/icons/${guild.id}/${guild.icon}.png?size=96` : undefined })) };
  }

  // ---- The member list on the right of a channel ----------------------------------------------------------
  function activityOf(id) {
    const activities = call(store("PresenceStore"), "getActivities", id) || [];
    const activity = activities.find(entry => entry && entry.type !== 4) || activities.find(entry => entry?.type === 4);
    if (!activity) return undefined;
    return { type: activity.type, name: String(activity.type === 4 ? activity.state || activity.name || "" : activity.name || "").slice(0, 120) };
  }
  async function memberList(guild, channel) {
    const presence = store("PresenceStore");
    const roles = await roleList(guild);
    const listStore = store("ChannelMemberStore");
    const person = (id, group) => {
      const user = userById(id);
      if (!user) return null;
      const member = memberOf(guild, id);
      const top = roles.filter(role => member?.roles?.includes(role.id) && role.color).sort((a, b) => b.position - a.position)[0];
      return { id, name: nameOf(user, guild, member), avatar: avatarOf(user, 48), status: call(presence, "getStatus", id) || "offline", bot: !!user.bot || undefined,
        activity: activityOf(id), color: hex(top?.color), group };
    };
    const groupName = id => id === "online" ? undefined : id === "offline" ? undefined : roles.find(role => role.id === id)?.name;
    const fromList = () => {
      const props = call(listStore, "getProps", guild, channel);
      const rows = props?.rows || [];
      const out = [], groups = [];
      let group;
      for (const row of rows) {
        if (!row) continue;
        if (row.type === "GROUP" || (row.count != null && !row.userId && !row.user)) {
          group = String(row.id ?? row.groupId ?? "");
          groups.push({ id: group, name: groupName(group), count: row.count ?? 0 });
          continue;
        }
        const id = row.userId ?? row.user?.id ?? row.member?.userId;
        const entry = id && person(id, group);
        if (entry) out.push(entry);
        if (out.length >= 300) break;
      }
      return out.length ? { groups, members: out } : null;
    };
    let list = fromList();
    if (!list) {
      // Discord fills the list when the channel is subscribed; ask for its first page and wait a moment.
      const subscriptions = find("subscriptions", value => typeof value?.subscribeChannel === "function");
      call(subscriptions, "subscribeChannel", guild, channel, [[0, 99]]);
      for (let wait = 0; wait < 10 && !list; wait++) { await sleep(200); list = fromList(); }
    }
    if (list) return { ...list, partial: false };
    // Without a list: the members the client already knows (seen in chat, in voice, online), online first.
    const known = call(store("GuildMemberStore"), "getMembers", guild) || [];
    const people = known.slice(0, 300).map(member => person(member.userId ?? member.user?.id)).filter(Boolean);
    const online = people.filter(entry => entry.status !== "offline"), offline = people.filter(entry => entry.status === "offline");
    for (const entry of online) entry.group = "online";
    for (const entry of offline) entry.group = "offline";
    const groups = [online.length && { id: "online", count: online.length }, offline.length && { id: "offline", count: offline.length }].filter(Boolean);
    return { groups, members: [...online, ...offline], partial: true };
  }

  // ---- Voice --------------------------------------------------------------------------------------------
  const voiceActions = () => find("voice-actions", value => typeof value?.selectVoiceChannel === "function" && typeof value?.disconnect === "function");
  const audioActions = () => find("audio-actions", value => typeof value?.toggleSelfMute === "function" && typeof value?.toggleSelfDeaf === "function");
  // Discord's own voice engine, never an OS device, the browser's audio
  // session, a ringtone or an arbitrary audio element.
  function audioLevel(engine, actions, input) {
    const key = input ? "inputVolume" : "outputVolume";
    if (typeof actions?.[input ? "setInputVolume" : "setOutputVolume"] !== "function") return;
    const value = call(engine, input ? "getInputVolume" : "getOutputVolume")
      ?? call(engine, "getSettings")?.[key] ?? call(engine, "getState")?.settingsByContext?.default?.[key];
    if (Number.isFinite(value) && value >= 0 && value <= 100) return Math.round(value);
  }
  function voiceRecipientNames(recipients, selfId) {
    return (recipients ?? []).map(recipient => typeof recipient === "string" ? userById(recipient) : recipient)
      .filter(user => user?.id && user.id !== selfId).map(user => nameOf(user, null)).filter(Boolean).join(", ");
  }
  function voiceState() {
    // An accepted DM is owned by the dispatcher that delivered it, even with multiple client runtimes.
    const answered = call(window.__asterDiscordCalls, "answeredVoice");
    const selected = store("SelectedChannelStore");
    const engine = answered?.engine ?? store("MediaEngineStore");
    const channelId = answered?.channelId ?? call(selected, "getVoiceChannelId");
    const channel = channelId ? channelById(channelId) : null;
    const guild = channel?.guild_id ?? channel?.guildId ?? null;
    const rtc = answered?.connection ?? store("RTCConnectionStore");
    const rtcMatches = typeof rtc?.getChannelId !== "function" || call(rtc, "getChannelId") === channelId;
    const self = me();
    const channelName = channel?.name || answered?.caller || (!guild && (
      voiceRecipientNames(channel?.rawRecipients, self?.id) || voiceRecipientNames(channel?.recipients, self?.id)
    ));
    const connecting = answered ? !answered.connected : !!channelId && (!rtcMatches || call(rtc, "getState") !== "RTC_CONNECTED");
    const connected = !!channelId && !connecting && rtcMatches;
    const actions = connected && engine && engine === store("MediaEngineStore") && call(engine, "isEnabled") !== false
      ? audioActions() : undefined;
    return { available: !!(answered || selected), channelId: channelId || null, guildId: guild, channelName: channelName ? String(channelName).slice(0, 100) : undefined,
      guildName: guild ? guildById(guild)?.name?.slice(0, 100) : undefined,
      connecting, connectedSince: connected ? call(window.__asterDiscordCalls, "connectedSince", channelId, rtc) : undefined,
      inputVolume: audioLevel(engine, actions, true), outputVolume: audioLevel(engine, actions, false),
      muted: selfAudio(engine, "isSelfMute", "mute"), deafened: selfAudio(engine, "isSelfDeaf", "deaf"),
      users: channelId ? voiceUsers(guild, channelId, answered?.states) : [],
      // The player's own account, from the client's user record: the page's panel does not always draw a picture Aster can read.
      self: self?.id ? { id: String(self.id), avatar: avatarOf(self, 128) } : undefined };
  }
  // In a browser the client turns its audio on only at the first call (or the first press of the microphone
  // key), and until then it answers «muted» whatever the player chose. The choice itself is in the settings
  // it saved, and is what it applies once the audio is on: that is the state to show meanwhile.
  function selfAudio(engine, ask, key) {
    const live = call(engine, ask) ?? call(engine, key === "mute" ? "isMute" : "isDeaf");
    if (call(engine, "isEnabled") !== false && typeof live === "boolean") return live;
    const saved = call(engine, "getSettings")?.[key];
    const context = call(engine, "getState")?.settingsByContext?.default?.[key];
    if (typeof saved === "boolean") return saved;
    if (typeof context === "boolean") return context;
    return typeof live === "boolean" ? live : undefined;
  }

  // An author can only come from the selected guild message. Never accept a recipient id.
  function authorRelationship(id, user, self) {
    if (id === self) return "self";
    if (user.bot || user.system) return "bot";
    const relationships = store("RelationshipStore");
    if (call(relationships, "isBlocked", id) || call(relationships, "isIgnored", id)) return "blocked";
    if (call(relationships, "isFriend", id)) return "friend";
    const type = call(relationships, "getRelationshipType", id);
    return Number.isInteger(type) ? (["none", "friend", "blocked", "incoming", "pending"][type] ?? "unknown") : "unknown";
  }
  async function messageAuthor(guild, channel, message, request, chat) {
    const currentId = () => call(store("UserStore"), "getCurrentUser")?.id;
    const self = currentId();
    if (!SNOWFLAKE.test(self)) throw fail("unavailable");
    const selection = [self, guild, channel, message].join("/");
    const shown = window.__asterAuthor;
    if (request && (!shown || shown.selection !== selection)) throw fail("forbidden");
    if (!request) window.__asterAuthor = { selection };
    const pending = window.__asterAuthor;
    const active = () => currentId() === self && window.__asterAuthor === pending;
    const read = async url => (await http()?.get({ url, retries: 0 }))?.body;
    const room = channelById(channel) ?? await read("/channels/" + channel);
    if (!active() || room?.id !== channel || (room.guild_id ?? room.guildId) !== guild
        || storeCan(BIT.view, room) === false) throw fail("forbidden");
    const entry = call(store("MessageStore"), "getMessage", channel, message)
      ?? await read("/channels/" + channel + "/messages/" + message);
    const id = entry?.author?.id;
    if (!active() || entry?.id !== message || (entry.channel_id ?? entry.channelId) !== channel
        || (entry.guild_id ?? entry.guildId ?? guild) !== guild || entry.deleted || entry.webhook_id || entry.webhookId
        || typeof id !== "string" || !SNOWFLAKE.test(id)) throw fail("notfound");
    const user = userById(id) ?? entry.author;
    if (user.id !== id) throw fail("notfound");
    const relation = () => authorRelationship(id, user, self);
    if (request) {
      // Only a previously displayed, eligible author can receive one explicit request.
      if (shown.id !== id) throw fail("forbidden");
      const status = relation();
      if (chat) {
        if (!["none", "friend", "pending", "incoming"].includes(status)) throw fail("forbidden");
        const current = window.__asterDiscordCalls?.directChat?.(id);
        if (current && SNOWFLAKE.test(current)) return { channel: current };
        // Only on explicit Message. Create a one-to-one channel, never send a message.
        const dm = (await http()?.post({ url: "/users/@me/channels", body: { recipients: [id] }, retries: 0 }))?.body;
        if (!active() || dm?.type !== 1 || !SNOWFLAKE.test(dm.id) || dm.recipients?.length !== 1 || dm.recipients[0]?.id !== id) throw fail("unavailable");
        return { channel: dm.id };
      }
      if (status === "friend" || status === "pending") return { relationship: status };
      if (!shown.allowed || status !== "none") throw fail("forbidden");
      const actions = find("author-actions", obj => typeof obj?.addRelationship === "function"
        && typeof obj?.removeRelationship === "function");
      if (!actions) throw fail("unavailable");
      const attempts = window.__asterAuthorAttempts ??= new Map();
      for (const [key, at] of attempts) if (now - at > 30_000) attempts.delete(key);
      const key = self + "/" + id;
      if (attempts.has(key)) throw fail("pending");
      attempts.set(key, now);
      shown.allowed = false;
      // Never replay a possibly sent action. A resolved promise alone does not confirm delivery.
      let failed = false;
      try {
        Promise.resolve(actions.addRelationship({ userId: id, context: { location: "User Profile" } }))
          .catch(() => { failed = true; });
      } catch { throw fail("failed"); }
      for (let i = 0; i < 32 && active(); i++) {
        const relationship = relation();
        if (relationship === "pending" || relationship === "friend") return { relationship };
        if (failed || relationship !== "none") break;
        await sleep(100);
      }
      throw fail("failed");
    }
    const saved = call(store("UserProfileStore"), "getUserProfile", id);
    let extra = saved?.userId === id || saved?.user_id === id ? saved : undefined;
    if (!extra) {
      try {
        const profile = await read("/users/" + id + "/profile");
        if (profile?.user?.id === id) extra = profile.user_profile;
      } catch { /* Optional, the confirmed message author is still available. */ }
    }
    if (!active()) throw fail("lost");
    const presence = store("PresenceStore");
    const status = call(presence, "getStatus", id);
    const activities = call(presence, "getActivities", id);
    const custom = Array.isArray(activities) ? activities.find(activity => activity?.type === 4)?.state : undefined;
    const short = (value, limit) => typeof value === "string" ? value.trim().slice(0, limit) || undefined : undefined;
    const banner = extra?.banner ?? user.banner;
    const color = extra?.accent_color ?? extra?.accentColor ?? user.accent_color ?? user.accentColor;
    const relationship = relation();
    pending.id = id;
    pending.allowed = relationship === "none";
    return { id, name: nameOf(user, guild, entry.member), username: short(user.username, 100) || "", avatar: avatarOf(user, 128),
      banner: typeof banner === "string" && /^(?:a_)?[a-f0-9]{32}$/i.test(banner) ? cdn + "/banners/" + id + "/" + banner + ".png?size=512" : undefined,
      color: Number.isInteger(color) && color >= 0 && color <= 0xffffff ? "#" + color.toString(16).padStart(6, "0") : undefined,
      status: ["online", "idle", "dnd", "offline"].includes(status) ? status : undefined, customStatus: short(custom, 128),
      about: short(extra?.bio ?? user.bio, 400), relationship };
  }

  // Only for the selected friend. The profile's Activity tab uses a different source
  // from global cards. Use the same signed-in client and never save the response.
  async function friendActivity(id) {
    const current = () => call(store("UserStore"), "getCurrentUser")?.id;
    const self = current();
    const eligible = () => {
      const relationships = store("RelationshipStore");
      const user = userById(id);
      return SNOWFLAKE.test(self) && self !== id && current() === self && user?.id === id && !user.bot && !user.system
        && call(relationships, "isFriend", id) === true && !call(relationships, "isBlocked", id)
        && !call(relationships, "isIgnored", id);
    };
    if (!eligible()) throw fail("forbidden");
    const snapshot = () => {
      try { return window.__asterDiscordCalls?.friendPresence?.(self)?.(id); }
      catch { return undefined; }
    };
    let live = snapshot();
    let recentGame = live?.recentGame;
    let recentGameCleared = false;
    if (!live?.gameName) {
      const inventory = store("ContentInventoryOutboxStore");
      let profile = call(window.__asterDiscordCalls, "cachedOutbox", call(inventory, "getUserOutbox", id), Date.now());
      if (!profile && !call(inventory, "isFetchingUserOutbox", id)) {
        let denied = false;
        try {
          const reply = await http()?.get({ url: "/content-inventory/users/" + id + "/outbox", retries: 0 });
          if (reply?.status === 200) profile = reply.body;
          else denied = [401, 403, 404].includes(reply?.status);
        } catch (error) {
          denied = [401, 403, 404].includes(error?.status ?? error?.response?.status);
        }
        if (!eligible()) throw fail("forbidden");
        live = snapshot();
        // Never revive an old feed card after Discord refuses profile access.
        recentGame = denied ? undefined : live?.recentGame;
        recentGameCleared = denied;
      }
      const game = call(window.__asterDiscordCalls, "profileActivity", profile, id, Date.now());
      if (game !== undefined) {
        recentGame = game ?? undefined;
        recentGameCleared = game === null;
      }
    }
    if (!eligible()) throw fail("forbidden");
    const status = live?.status;
    const gameName = status === "offline" ? undefined : live?.gameName;
    const game = gameName ? { gameSince: live.gameSince, gamePlatform: live.gamePlatform, gameIcon: live.gameIcon } : {};
    return { accountId: self, personId: id, gameName, ...game, recentGame: gameName ? undefined : recentGame,
      recentGameCleared: !gameName && recentGameCleared || undefined, status };
  }

  async function run({ op, guild, channel, message, text, value }) {
    if (!SNOWFLAKE.test(channel || "0000000000000000") || (guild && !SNOWFLAKE.test(guild)) || (message && !SNOWFLAKE.test(message))) throw fail("invalid");
    if (op === "friend-activity") {
      if (typeof channel !== "string" || !SNOWFLAKE.test(channel) || guild != null || message != null || text != null || value != null) throw fail("invalid");
      return friendActivity(channel);
    }
    if (op === "author-profile" || op === "author-friend" || op === "author-dm") {
      if (![guild, channel, message].every(id => typeof id === "string" && SNOWFLAKE.test(id))
          || text != null || value != null) throw fail("invalid");
      return messageAuthor(guild, channel, message, op !== "author-profile", op === "author-dm");
    }
    if (op === "voice-input-volume" || op === "voice-output-volume") {
      if (!channel || typeof value !== "string" || !/^(?:100|[1-9]?[0-9])$/.test(value)) throw fail("invalid");
      const input = op === "voice-input-volume", field = input ? "inputVolume" : "outputVolume";
      const before = voiceState(), requested = Number(value);
      if (!before.self?.id || before.channelId !== channel || before.connecting || before[field] == null) throw fail("unavailable");
      if (before[field] === requested) return before;
      try {
        await audioActions()[input ? "setInputVolume" : "setOutputVolume"](requested);
        for (let i = 0; i < 8; i++) {
          if (i) await sleep(60);
          const current = voiceState();
          if (current.channelId !== channel || current.self?.id !== before.self.id || current.connecting) break;
          if (current[field] === requested) return current;
        }
      } catch { /* One attempt only. Never retry a write through another surface. */ }
      throw fail("failed");
    }
    if (!myId()) {
      const self = await rest("GET", "/users/@me");
      if (self.ok && self.body?.id) window.__asterMe = self.body;
    }
    switch (op) {
      case "guilds": return guildsList();
      case "channels": return { guild, channels: await guildChannels(guild) };
      case "messages": {
        const query = { limit: 50 };
        if (message) query[value === "around" ? "around" : "before"] = message;
        const [list, roles] = await Promise.all([need("GET", `/channels/${channel}/messages`, { query }), guild ? roleList(guild) : []]);
        const record = channelById(channel);
        const canSend = guild ? storeCan(record && [10, 11, 12].includes(record.type) ? BIT.threadSend : BIT.send, record) !== false : true;
        const typists = Object.keys(call(store("TypingStore"), "getTypingUsers", channel) || {}).filter(id => id !== myId())
          .map(id => nameOf(userById(id) || { id }, guild)).filter(Boolean).slice(0, 3);
        return { guild: guild || null, channel, messages: (list || []).map(entry => messageOf(entry, guild, roles)).reverse(), canSend, canCall: !guild,
          typingUsers: typists.length ? typists : undefined, more: (list || []).length >= 50 };
      }
      case "send": {
        const body = { content: text, nonce: String(BigInt(Date.now() - 1420070400000) << 22n), tts: false, flags: 0 };
        if (message) body.message_reference = { message_id: message, channel_id: channel, guild_id: guild || undefined, fail_if_not_exists: false };
        const sent = await need("POST", `/channels/${channel}/messages`, { body });
        return messageOf(sent, guild, guild ? await roleList(guild) : []);
      }
      case "edit": return messageOf(await need("PATCH", `/channels/${channel}/messages/${message}`, { body: { content: text } }), guild, []);
      case "delete": await need("DELETE", `/channels/${channel}/messages/${message}`); return true;
      case "react": case "unreact": {
        const path = `/channels/${channel}/messages/${message}/reactions/${encodeURIComponent(value)}/@me`;
        await need(op === "react" ? "PUT" : "DELETE", path, op === "react" ? { query: { location: "Message", type: 0 } } : { query: { location: "Message", burst: false } });
        return true;
      }
      case "pin": case "unpin": {
        const modern = await rest(op === "pin" ? "PUT" : "DELETE", `/channels/${channel}/messages/pins/${message}`);
        if (!modern.ok) await need(op === "pin" ? "PUT" : "DELETE", `/channels/${channel}/pins/${message}`);
        return true;
      }
      case "unread": {
        // Acknowledging the message just before this one marks it, and what follows, as unread.
        await need("POST", `/channels/${channel}/messages/${(BigInt(message) - 1n).toString()}/ack`, { body: { manual: true, mention_count: 0 } });
        return true;
      }
      case "pins": {
        const roles = guild ? await roleList(guild) : [];
        const modern = await rest("GET", `/channels/${channel}/messages/pins`, { query: { limit: 50 } });
        const list = modern.ok && Array.isArray(modern.body?.items) ? modern.body.items.map(item => item.message).filter(Boolean)
          : await need("GET", `/channels/${channel}/pins`);
        return (list || []).map(entry => messageOf(entry, guild, roles));
      }
      case "threads": {
        const out = new Map();
        const add = (thread, archived) => { if (thread?.id && !out.has(thread.id)) out.set(thread.id, { id: thread.id, name: String(thread.name || "").slice(0, 120),
          archived: !!(archived || thread.thread_metadata?.archived || thread.threadMetadata?.archived) || undefined,
          count: thread.message_count ?? thread.messageCount, at: thread.thread_metadata?.archive_timestamp ?? undefined }); };
        const active = call(store("ActiveThreadsStore"), "getThreadsForParent", guild, channel);
        for (const thread of Object.values(active || {})) add(thread, false);
        const search = await rest("GET", `/channels/${channel}/threads/search`, { query: { archived: false, sort_by: "last_message_time", sort_order: "desc", limit: 25, offset: 0 } });
        if (search.ok) for (const thread of search.body?.threads || []) add(thread, false);
        const archived = await rest("GET", `/channels/${channel}/threads/archived/public`, { query: { limit: 25 } });
        if (archived.ok) for (const thread of archived.body?.threads || []) add(thread, true);
        if (!out.size && !search.ok && !archived.ok && !active) throw fail(search.status === 403 || archived.status === 403 ? "forbidden" : "failed", search.status);
        return [...out.values()];
      }
      case "notify": {
        const settings = store("UserGuildSettingsStore");
        if (!settings) return { level: null, muted: false, guildLevel: null };
        const level = call(settings, "getChannelMessageNotifications", guild, channel);
        return { level: typeof level === "number" ? level : null, muted: !!call(settings, "isChannelMuted", guild, channel),
          guildLevel: call(settings, "getMessageNotifications", guild) ?? null };
      }
      case "notify-set": {
        const override = value === "mute" ? { muted: true, mute_config: { selected_time_window: -1, end_time: null } }
          : value === "unmute" ? { muted: false } : { message_notifications: Number(value) };
        await need("PATCH", `/users/@me/guilds/${guild}/settings`, { body: { channel_overrides: { [channel]: override } } });
        return true;
      }
      case "search": {
        const url = guild ? `/guilds/${guild}/messages/search` : `/channels/${channel}/messages/search`;
        const query = guild ? { content: text, channel_id: channel } : { content: text };
        for (let attempt = 0; attempt < 3; attempt++) {
          const response = await rest("GET", url, { query });
          // 202: Discord is still indexing this place; it says when to ask again.
          if (response.status === 202) { await sleep(Math.min(3000, Math.max(500, Number(response.body?.retry_after || 1) * 1000))); continue; }
          if (!response.ok) throw fail(response.status === 403 ? "forbidden" : "failed", response.status);
          const roles = guild ? await roleList(guild) : [];
          const hits = (response.body?.messages || []).map(group => Array.isArray(group) ? group.find(entry => entry.hit) || group[0] : group).filter(Boolean);
          return { total: response.body?.total_results ?? hits.length, messages: hits.slice(0, 25).map(entry => messageOf(entry, guild, roles)) };
        }
        throw fail("indexing");
      }
      case "members": return memberList(guild, channel);
      case "events": {
        const list = await need("GET", `/guilds/${guild}/scheduled-events`, { query: { with_user_count: true } });
        return (list || []).filter(event => event.status === 1 || event.status === 2).sort((a, b) => Date.parse(a.scheduled_start_time) - Date.parse(b.scheduled_start_time))
          .slice(0, 20).map(event => ({ id: event.id, name: String(event.name || "").slice(0, 140), time: event.scheduled_start_time, live: event.status === 2 || undefined,
            detail: event.description ? String(event.description).slice(0, 400) : undefined, count: event.user_count }));
      }
      case "profile": {
        let record = channelById(channel);
        let recipient = record?.recipients?.[0] ?? record?.rawRecipients?.[0]?.id;
        if (!recipient) { const dm = await need("GET", `/channels/${channel}`); recipient = dm?.recipients?.[0]?.id; }
        if (!recipient || !SNOWFLAKE.test(String(recipient))) throw fail("notfound");
        const profile = await need("GET", `/users/${recipient}/profile`, { query: { with_mutual_guilds: true, with_mutual_friends: true } });
        const user = profile?.user || {};
        return { name: user.global_name || user.username, username: user.username, pronouns: profile?.user_profile?.pronouns || undefined,
          about: profile?.user_profile?.bio || user.bio || undefined, since: dateOf(user.id || recipient),
          color: hex(profile?.user_profile?.accent_color ?? user.accent_color) || undefined,
          servers: (profile?.mutual_guilds || []).map(entry => guildById(entry.id)?.name).filter(Boolean).slice(0, 30),
          friends: (profile?.mutual_friends || []).map(entry => entry.global_name || entry.username).filter(Boolean).slice(0, 30),
          activity: activityOf(recipient) };
      }
      case "voice": return voiceState();
      case "voice-join": {
        const room = channelById(channel);
        if (room && (room.id !== channel || (room.guild_id ?? room.guildId) !== guild || !VOICE.has(room.type)
            || storeCan(BIT.connect, room) === false)) throw fail("forbidden");
        // Some client builds export select and disconnect separately.
        const actions = voiceActions() ?? find("voice-select", value => typeof value?.selectVoiceChannel === "function");
        if (!actions || typeof store("SelectedChannelStore")?.getVoiceChannelId !== "function") throw fail("unavailable");
        try {
          // A delayed or rejected selection must not trigger a fallback click.
          let rejected = false;
          Promise.resolve(actions.selectVoiceChannel(channel)).catch(() => { rejected = true; });
          for (let wait = 0; wait < 25; wait++) {
            await sleep(200);
            const current = voiceState();
            if (current.channelId === channel && current.connecting === false) return current;
            if (rejected) break;
          }
          return voiceState();
        } catch { throw fail("failed"); }
      }
      case "voice-leave": {
        const actions = voiceActions();
        if (!actions || !store("SelectedChannelStore")) throw fail("unavailable");
        actions.disconnect();
        for (let wait = 0; wait < 10; wait++) {
          await sleep(200);
          const current = voiceState();
          if (!current.channelId) return current;
        }
        return voiceState();
      }
      case "voice-mute": case "voice-deaf": {
        const actions = audioActions();
        const engine = store("MediaEngineStore");
        const bound = call(window.__asterDiscordCalls, "answeredVoice")?.engine;
        const mic = op === "voice-mute", field = mic ? "muted" : "deafened";
        const before = voiceState();
        if (!actions || !engine || (bound && bound !== engine) || typeof before[field] !== "boolean") throw fail("unavailable");
        const want = mic ? !(before.muted || before.deafened) : !before.deafened;
        const same = state => state.channelId === before.channelId && state.self?.id === before.self?.id;
        const confirmed = state => state[field] === want && (!mic || want || !state.deafened);
        // Wake a dormant engine *before* toggling. The first interaction can
        // itself change the setting. Do not blindly toggle twice or report a
        // stale pre-change read as success.
        try {
          if (call(engine, "isEnabled") === false) {
            await call(engine, "getMediaEngine")?.interact?.();
            for (let i = 0; i < 8 && call(engine, "isEnabled") === false; i++) await sleep(60);
            const awake = voiceState();
            if (!same(awake)) throw fail("failed");
            if (confirmed(awake)) return awake;
          }
          if (mic) await actions.toggleSelfMute(); else await actions.toggleSelfDeaf();
          for (let i = 0; i < 14; i++) {
            await sleep(75);
            const current = voiceState();
            if (!same(current)) break;
            if (confirmed(current)) return current;
          }
        } catch { /* Never fall through to a second click on a late acknowledgement. */ }
        throw fail("failed");
      }
      default: throw fail("invalid");
    }
  }

  Promise.resolve().then(() => run(args)).then(data => ({ ok: true, data }),
    error => ({ ok: false, error: error?.code || "failed", status: error?.status }))
    .then(result => { job.result = result; job.done = true; });
  return "pending";
})
