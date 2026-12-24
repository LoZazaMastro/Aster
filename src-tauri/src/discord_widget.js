(action => {
  if (!["https://discord.com", "https://www.discord.com"].includes(location.origin) || !location.pathname.startsWith("/channels/")) return null;
  if (action.startsWith("inbox:")) {
    const [account, ...ids] = action.slice(6).split(",");
    try { return window.__asterDiscordCalls?.inbox?.(account, ids) ?? {}; } catch { return {}; }
  }
  const labels = {
    leave: /^(disconnect|leave (voice|call)|disconnect from voice|leave voice channel|end call|disconnetti|termina chiamata|déconnecter|raccrocher|verbindung trennen|anruf beenden|desconectar|terminar llamada|отключиться|завершить звонок)$/i,
    mic: /^(mute|unmute|mute microphone|unmute microphone|silenzia|riattiva (audio|microfono)|disattiva microfono|couper le micro|réactiver le micro|stummschalten|stummschaltung aufheben|silenciar|activar micrófono|выключить микрофон|включить микрофон)$/i,
    sound: /^(deafen|undeafen|assorda|disattiva (?:l['’])?audio|(?:ri)?attiva l['’]audio|riattiva suoni|désactiver le son|réactiver le son|taub stellen|taubschaltung aufheben|ensordecer|desensordecer|отключить звук|включить звук)$/i
  };
  const buttons = [...document.querySelectorAll("button[aria-label],[role=button][aria-label]")].filter(el => !el.matches(":disabled,[aria-disabled=true]") && el.getClientRects().length);
  // Discord speaks more languages than these labels. Where none matches, the control is found by its place:
  // the account panel holds two switches, the microphone first and the sound second, and the call panel
  // ends its row of buttons with the one that leaves.
  const panelSwitches = buttons.filter(el => el.getAttribute("role") === "switch" && el.closest('[class*="panels_"],[class*="accountPanel"]')
    && !el.closest('[class*="connection_"]'));
  const placed = {
    mic: () => panelSwitches.length === 2 ? panelSwitches[0] : undefined,
    sound: () => panelSwitches.length === 2 ? panelSwitches[1] : undefined,
    leave: () => buttons.filter(el => el.closest('[class*="voiceButtonsContainer"]')).pop(),
  };
  const button = key => buttons.find(el => labels[key].test((el.getAttribute("aria-label") || "").replace(/\s*\((?:Ctrl|Alt|Shift|⌘)[^)]*\)\s*$/i, "").trim())) || placed[key]();
  // The account panel can be hidden behind Discord settings while the RTC session stays connected.
  let inCall = Boolean(button("leave"));
  if (!inCall) {
    try { inCall = window.__asterDiscordCalls?.voiceActive?.() === true; } catch { /* Optional connection state. */ }
  }
  const controls = inCall ? Object.keys(labels).filter(key => button(key)) : [];
  // Read the toggle state from Discord's own buttons: aria-checked, or the label that offers the opposite action.
  const toggled = (key, undo) => {
    const el = button(key);
    if (!el) return false;
    for (const attr of ["aria-checked", "aria-pressed"]) {
      const flag = el.getAttribute(attr);
      if (flag === "true" || flag === "false") return flag === "true";
    }
    return undo.test((el.getAttribute("aria-label") || "").trim());
  };
  const muted = toggled("mic", /^(unmute|riattiva|réactiver|stummschaltung aufheben|activar|включить)/i);
  const deafened = toggled("sound", /^(undeafen|(?:ri)?attiva l['’]audio|riattiva suoni|réactiver le son|taubschaltung aufheben|desensordecer|включить звук)/i);
  if (action === "read-mic") return button("mic") ? muted || deafened : null;
  if (action === "read-sound") return button("sound") ? deafened : null;
  const voiceLink = document.querySelector('[class*="connection_"] a[href^="/channels/"]');
  const voiceChannel = inCall ? (voiceLink?.textContent || "").replace(/\s+/g, " ").trim().slice(0, 140) || undefined : undefined;
  if (action.startsWith("voice-confirm:")) {
    const target = action.slice("voice-confirm:".length);
    if (!/^\d{16,20}\/\d{16,20}$/.test(target)) return false;
    const [guild, channel] = target.split("/");
    try {
      const connected = window.__asterDiscordCalls?.voiceJoined?.(guild, channel);
      if (typeof connected === "boolean") return connected;
    } catch { /* Older clients only expose the current connection panel. */ }
    return !!(inCall && voiceLink?.getAttribute("href")?.replace(/\/$/, "") === "/channels/" + target);
  }
  // The friends page of Discord lists one tab at a time: Online, All, Pending, Blocked.
  const friendTabs = {
    online: /^(online|in linea|en ligne|en línea|в сети)$/i,
    all: /^(all|tutti|tous|alle|todos|все)$/i,
    pending: /^(pending|in attesa|en attente|ausstehend|pendiente|ожидание|в ожидании|ожидают)$/i,
    blocked: /^(blocked|bloccati|bloqué(?:s|e|es)?|blockiert|bloqueados?|заблокированные|заблокированы)$/i
  };
  const tabText = tab => (tab.textContent || "").replace(/\d+/g, "").trim();
  const allTabs = () => [...document.querySelectorAll('[class*="tabBar"] [role="tab"], [role="tablist"] [role="tab"]')];
  const friendTabElements = () => {
    const named = allTabs().filter(tab => Object.values(friendTabs).some(pattern => pattern.test(tabText(tab))));
    return named.length ? named : location.pathname.replace(/\/$/, "") === "/channels/@me" ? allTabs() : [];
  };
  // In a language without a pattern the order tells them: Online, All, Pending when there are requests, Add Friend.
  const friendTabKey = tab => {
    const named = Object.keys(friendTabs).find(key => friendTabs[key].test(tabText(tab)));
    if (named) return named;
    const list = allTabs();
    if (list.some(other => Object.values(friendTabs).some(pattern => pattern.test(tabText(other))))) return undefined;
    const at = list.indexOf(tab);
    return at === 0 ? "online" : at === 1 ? "all" : at === 2 && list.length >= 4 ? "pending" : undefined;
  };
  function currentFriendTab() {
    const selected = friendTabElements().find(tab => tab.getAttribute("aria-selected") === "true");
    return selected ? friendTabKey(selected) : undefined;
  }
  const messageButton = row => [...row.querySelectorAll('button[aria-label],[role="button"][aria-label]')]
    .find(el => !el.matches(':disabled,[aria-disabled="true"]') && /^(message|send message|invia (?:un )?messaggio|messaggio|envoyer un message|nachricht senden|enviar mensaje|отправить сообщение)$/i.test(el.getAttribute("aria-label").trim()))
    || friendButton(row);
  // A friend's row ends with two buttons, the message and the menu, in every language. A request's row is
  // told apart by its own classes or, without them, by the selected tab.
  const friendButton = row => {
    if (row.querySelector('[class*="actionAccept"],[class*="actionDeny"]') || !["online", "all"].includes(currentFriendTab())) return undefined;
    const found = [...row.querySelectorAll('[class*="actions"] button,[class*="actions"] [role="button"]')].filter(el => !el.matches(':disabled,[aria-disabled="true"]'));
    return found.length === 2 ? found[0] : undefined;
  };
  const personId = row => {
    const avatar = row.querySelector('img[src*="/avatars/"]')?.getAttribute("src") || "";
    return /\/avatars\/(\d{16,20})\//.exec(avatar)?.[1]
      || /^(\d{16,20})$/.exec(row.getAttribute("data-user-id") || "")?.[1]
      || /(?:^|\D)(\d{16,20})(?:\D|$)/.exec(row.getAttribute("data-list-item-id") || "")?.[1]
      || /^\/users\/(\d{16,20})\/?$/.exec(row.querySelector('a[href^="/users/"]')?.getAttribute("href") || "")?.[1];
  };
  if (action.startsWith("person:")) {
    const id=action.slice(7);
    if (!/^\d{16,20}$/.test(id)) return false;
    try {
      const channel = window.__asterDiscordCalls?.directChat?.(id);
      if (channel) return channel;
    } catch { /* The client may still be loading its private channels. */ }
    const matches = new Set();
    for (const link of document.querySelectorAll('a[href^="/channels/@me/"]')) {
      const channel = /^\/channels\/@me\/(\d{16,20})\/?$/.exec(link.getAttribute("href"))?.[1];
      const avatar = link.querySelector('img[src*="/avatars/"]')?.getAttribute("src");
      if (channel && /^https:\/\/(?:cdn\.discordapp\.com|media\.discordapp\.net)\/avatars\/(\d{16,20})\//.exec(avatar || "")?.[1] === id) matches.add(channel);
    }
    if (matches.size === 1) return [...matches][0];
    // A click may take a moment to create its DM. Do not click twice or
    // navigate away while Discord is opening the conversation.
    const pending = window.__asterPendingPeer;
    if (pending?.id === id && Date.now() - pending.at < 8000) return "waiting";
    if (location.pathname.replace(/\/$/,"")!=="/channels/@me") return "friends";
    const candidates = [...document.querySelectorAll('[class*="peopleListItem"]')];
    let row = candidates.find(el => personId(el) === id);
    if (!row) {
      let handle;
      try { handle = window.__asterDiscordCalls?.friendHandle?.(id); } catch { /* wait for a verified row */ }
      if (handle) {
        const exact = candidates.filter(el => !personId(el) &&
          el.querySelector('[class*="userTagUsername"]')?.textContent?.trim().replace(/^@/, "") === handle);
        if (exact.length === 1) row = exact[0];
      }
    }
    const control=row && messageButton(row);
    if(!control)return "list";
    window.__asterPendingPeer = {id, at: Date.now()};
    control.click();
    return "waiting";
  }
  if (action.startsWith("voice:")) {
    // Join a voice channel the same way a player would: the channel's own entry in the sidebar.
    const target = action.slice(6);
    if (!/^\d{16,20}\/\d{16,20}$/.test(target)) return false;
    const [guild, channel] = target.split("/");
    if (location.pathname.split("/")[2] !== guild) return "server";
    const sidebar = document.getElementById("channels") || document.querySelector('nav[class*="container"] ul');
    if (!sidebar) return "loading";
    const link = sidebar.querySelector('a[href="/channels/' + target + '"], a[href="/channels/' + target + '/"]')
      || sidebar.querySelector('[data-list-item-id="channels___' + channel + '"]');
    if (!link) return "loading";
    if (link.closest(':disabled, [aria-disabled="true"]')) return false;
    link.click();
    return true;
  }
  if (action.startsWith("route:")) {
    const target = action.slice(6);
    if (!/^(?:@me|\d{16,20})(?:\/\d{16,20})?$/.test(target)) return false;
    const path = "/channels/" + target;
    if (location.pathname.replace(/\/$/, "") === path) return true;
    const link = document.querySelector('a[href="' + path + '"]') || (/^\d{16,20}$/.test(target)
      && document.querySelector('[data-list-item-id="guildsnav___' + target + '"]'))
      || (target === "@me" && document.querySelector('[data-list-item-id="guildsnav___home"]'));
    if (link) { link.click(); return true; }
    // Not on screen (a server inside a closed folder, a channel of another server, the home button
    // drawn without a link): Discord's own router follows the address. Navigating the WebView instead
    // reloaded the whole page, and the reload threw away the servers read so far.
    if (window.__asterRoutedTo === path && Date.now() - (window.__asterRoutedAt || 0) < 2500) return true;
    window.__asterRoutedTo = path;
    window.__asterRoutedAt = Date.now();
    history.pushState(history.state, "", path);
    dispatchEvent(new PopStateEvent("popstate", { state: history.state }));
    return true;
  }
  if (action.startsWith("open:")) {
    const id = action.slice(5);
    if (!/^\d{16,20}$/.test(id)) return false;
    const link = document.querySelector('a[href="/channels/@me/' + id + '"]');
    if (link) { link.click(); return true; }
    if (location.pathname.split("/").slice(1, 4).join("/") === "channels/@me/" + id) return true;
    history.pushState(history.state, "", "/channels/@me/" + id);
    dispatchEvent(new PopStateEvent("popstate", { state: history.state }));
    return true;
  }
  const statusMatch = [[/(do not disturb|non disturbare|ne pas déranger|bitte nicht stören|no molestar|не беспокоить)$/i, "dnd"],
    [/(idle|inattivo|assente|inactif|abwesend|ausente|неактивен|отошёл)$/i, "idle"], [/(offline|invisible|invisibile|unsichtbar|hors ligne|desconectado|не в сети)$/i, "offline"],
    [/(online|in linea|en ligne|en línea|в сети|streaming)$/i, "online"]];
  const rowOf = id => [...document.querySelectorAll('[class*="peopleListItem"]')].find(row =>
    (row.getAttribute("data-list-item-id") || "").endsWith(id) || row.querySelector('img[src*="/avatars/' + id + '/"]'));
  const labelled = (scope, pattern) => [...scope.querySelectorAll('button[aria-label],[role="button"][aria-label]')]
    .find(el => pattern.test((el.getAttribute("aria-label") || "").trim()));
  const press = element => { for (const type of ["pointerover", "mouseover", "mouseenter", "mousemove", "focus"]) element.dispatchEvent(new MouseEvent(type, { bubbles: true })); };
  if (action.startsWith("friends:")) {
    const key = action.slice(8), want = friendTabs[key];
    if (location.pathname.replace(/\/$/, "") !== "/channels/@me" || !want) return false;
    const tab = friendTabElements().find(el => friendTabKey(el) === key);
    if (!tab) return false;
    if (tab.getAttribute("aria-selected") !== "true") tab.click();
    return true;
  }
  if (action.startsWith("friend-accept:") || action.startsWith("friend-ignore:")) {
    const row = rowOf(action.slice(action.indexOf(":") + 1));
    const accepting = action.startsWith("friend-accept:");
    const control = row && (labelled(row, accepting
      ? /^(accept|accetta|accepter|annehmen|aceptar|принять)$/i
      : /^(ignore|ignora|ignorer|ignorieren|ignorar|игнорировать|cancel|annulla|annuler|abbrechen|cancelar|отмена|отменить)$/i)
      || row.querySelector(accepting ? '[class*="actionAccept"]' : '[class*="actionDeny"]'));
    if (!control) return false;
    control.click();
    return true;
  }
  if (action === "members:toggle") {
    const toggle = labelled(document, /^(show member list|hide member list|member list|mostra elenco membri|nascondi elenco membri|elenco membri|lista membri|afficher la liste des membres|masquer la liste des membres|liste des membres|mitgliederliste anzeigen|mitgliederliste ausblenden|mitgliederliste|mostrar lista de miembros|ocultar lista de miembros|lista de miembros|показать список участников|скрыть список участников|список участников)$/i)
      // The last button of a server channel's toolbar, before the search.
      || (/^\/channels\/\d/.test(location.pathname) ? [...document.querySelectorAll('[class*="toolbar_"] > [role="button"][aria-label], [class*="toolbar_"] > button[aria-label]')]
        .filter(el => el.getClientRects().length).pop() : undefined);
    if (!toggle) return false;
    toggle.click();
    return true;
  }
  // A step can run again before Discord has mounted the next popout. Open each
  // layer once. Only the account panel and its profile controls are eligible.
  if (action.startsWith("presence:") || action.startsWith("custom-status:")) {
    const custom = action.startsWith("custom-status:");
    const value = action.slice(custom ? 14 : 9);
    const panel = document.querySelector('[class*="panels_"],[class*="accountPanel"]');
    if (!panel) return false;
    const visible = el => el.getClientRects().length && !el.closest('[hidden],[aria-hidden=true]') && !el.matches(':disabled,[aria-disabled=true]');
    const clean = text => (text || "").trim().replace(/\s+/g, " ");
    const id = el => [el.id, el.getAttribute("data-list-item-id")].filter(Boolean).join(" ");
    const title = el => clean(el.getAttribute("aria-label") || el.querySelector('[class*="label_"]')?.textContent || el.textContent);
    const customLabel = /(?:stato personalizzato|custom status|statut personnalis|benutzerdefiniert.{0,4} status|estado personalizado|пользовательский статус|свой статус)/i;
    const options = [...document.querySelectorAll('[role="menuitem"],[role="menuitemradio"],[role="option"],[role="radio"],[role="button"],button,[id*="status-picker"],[id*="account-status"],[id*="custom-status"]')].filter(visible);
    const account = /\/avatars\/(\d{16,20})\//.exec(panel.querySelector(':is([class*="avatarWrapper"],[class*="accountAvatar"],[class*="avatarContainer"]) img')?.getAttribute("src") || "")?.[1];
    const step = window.__asterProfileStep;
    const now = Date.now();
    const flow = step && step.custom === custom && now - step.started < 4000 ? step : { custom, account, started: now };
    if (flow.account && flow.account !== account) { delete window.__asterProfileStep; return false; }
    const pending = () => { window.__asterProfileStep = flow; return "pending"; };
    const commit = el => { delete window.__asterProfileStep; el.click(); return true; };
    const accountMenu = el => el.closest('[id*="account-"],[id*="status-picker"],[class*="accountProfile"],[class*="userPopout"],[class*="profilePanel"]')
      || (flow.open && el.closest('[role="menu"],[role="listbox"],[role="dialog"],[class*="popout"]'));
    if (custom) {
      const dialog = [...document.querySelectorAll('[role="dialog"],dialog[open]')].find(el => visible(el)
        && (customLabel.test(el.getAttribute("aria-label") || el.querySelector('h1,h2,h3,[role="heading"]')?.textContent || "")
          || el.querySelector('[class*="customStatus"]') || (flow.edit && el.querySelector('[maxlength="128"]'))));
      if (dialog) {
        const input = dialog.querySelector('input[maxlength="128"],textarea[maxlength="128"],input[class*="customStatus"],textarea[class*="customStatus"],input[type=text],textarea');
        if (!input || !visible(input)) return pending();
        if (input.value !== value) {
          if (flow.typed) return pending();
          flow.typed = true;
          const proto = input instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
          Object.getOwnPropertyDescriptor(proto, "value").set.call(input, value);
          input.dispatchEvent(new Event("input", { bubbles: true }));
          return pending();
        }
        const buttons = [...dialog.querySelectorAll('button,[role="button"]')].filter(visible);
        const save = buttons.find(el => /^(save|salva|enregistrer|speichern|guardar|сохранить)$/i.test(title(el)))
          || buttons.find(el => el.matches('button[type="submit"]'));
        return save ? commit(save) : pending();
      }
      const item = options.find(el => !/(?:clear|remove|delete|reset)[-_ ]/i.test(id(el))
        && (/(?:^|[-_:])(?:set-|edit-)?custom-status(?:$|\s)/i.test(id(el)) || (accountMenu(el) && /^(?:set|edit|imposta|modifica|définir|modifier|festlegen|bearbeiten|benutzerdefiniert|establecer|editar|установить|изменить)/i.test(title(el)) && customLabel.test(title(el)))));
      if (item && !flow.edit) { flow.edit = true; item.click(); return pending(); }
    } else {
      const status = value === "invisible" ? "offline" : value;
      const label = statusMatch.find(([, key]) => key === status)?.[0];
      const direct = options.find(el => new RegExp("(?:status-picker|account-status|presence|status)[-_:]+" + value + "(?:$|\\s)", "i").test(id(el)));
      const item = direct || options.find(el => accountMenu(el) && !el.hasAttribute("aria-haspopup")
        && el.matches('[role="menuitemradio"],[role="radio"],[role="option"],[role="menuitem"]') && [title(el), clean(el.textContent)].some(text => label?.exec(text)?.index === 0));
      if (item) return commit(item);
      const submenu = options.find(el => /(?:^|[-_:])(?:status-picker|account-status|set-status|change-status)(?:$|\s)/i.test(id(el)))
        || options.find(el => accountMenu(el) && el.hasAttribute("aria-haspopup")
          && (statusMatch.some(([re]) => re.exec(title(el))?.index === 0)
            || /^(?:(?:set|change) status|(?:imposta|cambia) (?:lo )?stato|changer de statut|status ändern|cambiar estado|изменить статус)$/i.test(title(el))));
      if (submenu) {
        if (flow.hover == null) { flow.hover = now; press(submenu); }
        else if (!flow.clicked && now - flow.hover >= 600 && submenu.getAttribute("aria-expanded") !== "true") { flow.clicked = true; submenu.click(); }
        return pending();
      }
    }
    if (flow.open || flow.edit || flow.hover != null) return pending();
    const avatar = panel.querySelector('[class*="avatarWrapper"],[class*="accountAvatar"],[class*="avatarContainer"]');
    const trigger = avatar?.closest('button,[role=button]') || avatar?.querySelector('button,[role=button]')
      || panel.querySelector('button[aria-haspopup]:has(img),[role=button][aria-haspopup]:has(img)') || avatar;
    if (!trigger || !visible(trigger)) return false;
    flow.open = true;
    if (trigger.getAttribute("aria-expanded") !== "true") trigger.click();
    return pending();
  }
  // Scheduled events of the open server: the entry above the channels opens them in a dialog.
  if (action === "events") {
    const dialog = [...document.querySelectorAll('[role="dialog"]')].find(el => el.querySelector('[class*="eventCard"], [class*="guildEvent"]'));
    if (dialog) {
      const found = [...dialog.querySelectorAll('[class*="eventCard"], [class*="guildEvent"]')].slice(0, 20).map(card => ({
        name: (card.querySelector('h3, [class*="eventName"], [class*="title"]')?.textContent || "").trim().slice(0, 140),
        time: (card.querySelector('time, [class*="eventStatus"], [class*="date"]')?.textContent || "").trim().slice(0, 80) || undefined,
        detail: (card.querySelector('[class*="description"]')?.textContent || "").trim().slice(0, 300) || undefined,
      })).filter(event => event.name);
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", code: "Escape", keyCode: 27, bubbles: true }));
      return found;
    }
    const entry = document.querySelector('[data-list-item-id*="upcoming-events"], [data-list-item-id*="guild-events"]');
    if (!entry) return false;
    entry.click();
    return "pending";
  }
  if (action !== "status" && action !== "directory") {
    // Microphone and headphones work out of a call too, as in Discord's own panel.
    if (!controls.includes(action) && !((action === "mic" || action === "sound") && button(action))) return false;
    button(action).click();
    return true;
  }
  const participants = new Set();
  const speaking = new Set();
  if (inCall) {
    for (const tile of document.querySelectorAll('[data-selenium-video-tile],[class*="videoTile_"],[class*="tileContainer_"]')) {
      const name = displayName(tile);
      if (name) participants.add(name.slice(0, 100));
      if (participants.size >= 32) break;
    }
    const connected = document.querySelector('[class*="connection_"] a[href^="/channels/"]');
    const channelPath = connected?.getAttribute("href");
    const channel = channelPath && [...document.querySelectorAll('li a[href]')].find(link => link.getAttribute("href") === channelPath)?.closest("li");
    for (const user of channel?.querySelectorAll('[class*="voiceState_"] [class*="username"]') || []) {
      const name = displayName(user);
      if (name && participants.size < 32) participants.add(name.slice(0,100));
    }
    // Discord rings the avatar of whoever is talking; only that ring is read, nothing is guessed.
    for (const user of channel?.querySelectorAll('[class*="voiceUser"]') || []) {
      const name = displayName(user);
      if (name && (user.matches('[class*="speaking"]') || user.querySelector('[class*="avatarSpeaking"],[class*="speaking"]'))) speaking.add(name.slice(0, 100));
    }
  }
  // A row's accessible label and textContent can include a second handle, the guild
  // badge and hidden copies of the nickname. Read the name node, not the whole row.
  function displayName(row) {
    const decoration = '[class*="clanTag"],[class*="guildTag"],[class*="guildBadge"],[class*="badge" i],[class*="decorator_"],[class*="botTag"],[class*="appTag"],[class*="discriminator"],[class*="userTagUsername"],[class*="subtext" i],[class*="activity"],[class*="visuallyHidden"],[aria-hidden="true"],[hidden],svg';
    const nameText = node => {
      if (node.nodeType === 3) return node.nodeValue || "";
      if (node.nodeType !== 1 || node.matches(decoration) || node.style?.display === "none" || node.style?.visibility === "hidden") return "";
      if (node.tagName === "IMG") return node.alt || "";
      return [...node.childNodes].map(nameText).join("");
    };
    for (const selector of ['[class*="participantName"]', '[class*="overlayTitle"]', '[class*="nameAndDecorators"] [class*="name_"]', '[class*="displayName_"]', '[class*="username_"]',
      '[class*="name_"]', '[class*="overflow_"]', '[class*="nameAndDecorators"]', '[class*="username"]', '[class*="overflow"]', '[class*="nameTag"]']) {
      const node = row.matches(selector) ? row : row.querySelector(selector);
      if (!node || node.closest(decoration)) continue;
      const name = nameText(node).replace(/\s+/g, " ").trim();
      if (name) return name.slice(0, 100);
    }
    const label = row.getAttribute("aria-label") || row.querySelector('[class*="avatar"][aria-label]')?.getAttribute("aria-label") || "";
    const comma = label.lastIndexOf(",");
    const clean = comma > 0 && statusMatch.some(([pattern]) => label.slice(comma + 1).trim().search(pattern) === 0) ? label.slice(0, comma) : label;
    return clean.replace(/,\s*(?:server tag|tag del server|tag del serveur|server-tag|etiqueta del servidor|тег сервера)\b.*$/i, "").trim().slice(0, 100);
  }
  const friends = [];
  const rows = new Map();
  const ids = new Set();
  for (const link of document.querySelectorAll('a[href^="/channels/@me/"]')) {
    const id = /^\/channels\/@me\/(\d{16,20})\/?$/.exec(link.getAttribute("href") || "")?.[1];
    const name = displayName(link);
    if (!id || !name || ids.has(id)) continue;
    ids.add(id);
    rows.set(id, link);
    friends.push({id, name:name.slice(0,100), url:"https://discord.com/channels/@me/"+id});
    if (friends.length >= 100) break;
  }
  const currentId = /^\/channels\/@me\/(\d{16,20})\/?$/.exec(location.pathname)?.[1] || null;
  const selfAvatar = document.querySelector('[class*="panels_"] :is([class*="avatarWrapper"],[class*="accountAvatar"],[class*="avatarContainer"]) img, [class*="accountPanel"] img[src*="/avatars/"]');
  let accountId = /\/avatars\/(\d{16,20})\//.exec(selfAvatar?.getAttribute("src") || "")?.[1] || null;
  // Default avatars carry no user ID. Never reuse a previous account's cache.
  if (!accountId) {
    try { accountId = window.__asterDiscordCalls?.currentAccountId?.() ?? null; } catch { /* Client still loading. */ }
  }
  // The account panel: the display name, and under it a line that rolls between the presence (or the
  // custom status) and the username when hovered. Each is read from its own element: reading the
  // containers glued them together («nameOnline»), and the username ended up as the custom status.
  const panel = document.querySelector('[class*="panels_"],[class*="accountPanel"]');
  const leafText = (element, preserveSpaces = false) => {
    if (!element) return "";
    const leaves = [...element.querySelectorAll("*")].filter(node => !node.children.length && (node.textContent || "").trim());
    const text = ((leaves[0] || element).textContent || "").trim();
    return preserveSpaces ? text : text.replace(/\s+/g, " ");
  };
  const nameTag = panel?.querySelector('[class*="nameTag"]') || panel?.querySelector('[class*="panelTitleContainer"]')?.parentElement;
  const titleElement = nameTag?.querySelector('[class*="panelTitleContainer"] [class*="title"], [class*="title_"]') || nameTag?.querySelector('[class*="panelTitleContainer"]');
  const subtextBox = nameTag?.querySelector('[class*="panelSubtextContainer"], [class*="subtext"]');
  const rolledTag = subtextBox?.querySelector('[class*="hovered"]');
  const rolledNote = subtextBox?.querySelector('[class*="default"]') || [...(subtextBox?.querySelectorAll("*") || [])].find(node => !node.children.length && !rolledTag?.contains(node) && (node.textContent || "").trim())
    || (subtextBox && !subtextBox.children.length ? subtextBox : undefined);
  let accountName = leafText(titleElement).slice(0, 100) || undefined;
  const accountTag = leafText(rolledTag).replace(/^@/, "").slice(0, 60) || undefined;
  const plainStatus = value => statusMatch.some(([pattern]) => new RegExp("^" + pattern.source.replace(/^\(/, "(?:").replace(/\$$/, "") + "$", "i").test(value));
  const noteText = leafText(rolledNote, true);
  // A custom status only: the presence word is the presence, and the username is the username.
  const accountNote = noteText && !plainStatus(noteText) && noteText !== accountTag && noteText !== accountName ? noteText.slice(0, 140) : undefined;
  for (const tail of [noteText, accountTag]) if (accountName && tail && accountName.length > tail.length && accountName.endsWith(tail)) accountName = accountName.slice(0, -tail.length).trim();
  const selfSrc = selfAvatar?.getAttribute("src") || "";
  const accountAvatar = /^https:\/\/(?:cdn\.discordapp\.com|media\.discordapp\.net)\/(?:avatars|embed\/avatars)\//.test(selfSrc) ? selfSrc : undefined;
  const selfLabel = (panel?.querySelector('[class*="avatar"][aria-label]')?.getAttribute("aria-label") || "").trim();
  // The account avatar can expose just the name. Prefer the signed-in user, never a friend or a custom note.
  let accountStatus;
  try { accountStatus = window.__asterDiscordCalls?.selfStatus?.(accountId); } catch { /* Discord is starting. */ }
  accountStatus ??= statusMatch.find(([pattern]) => pattern.test(selfLabel))?.[1]
    ?? (plainStatus(noteText) ? statusMatch.find(([pattern]) => pattern.test(noteText))?.[1] : undefined);
  // While Discord's own settings are open the panel is still there, under them.
  const settingsOpen = Boolean(document.querySelector('[class*="standardSidebarView"]'));
  const state = {inCall, controls, participants:[...participants], friends, currentId, accountId, accountName, accountAvatar, accountStatus,
    accountNote, accountTag, accountNoteRead: !!noteText && noteText !== accountTag,
    settingsOpen, panelControls: ["mic", "sound"].filter(key => button(key)), muted, deafened, voiceChannel, speaking: inCall ? [...speaking] : undefined};
  const image = element => {
    const src = element.querySelector("img")?.getAttribute("src");
    return src && /^https:\/\/(?:cdn\.discordapp\.com|media\.discordapp\.net)\/(?:avatars|icons|embed\/avatars|channel-icons)\//.test(src) ? src : undefined;
  };
  // Discord names the presence after the person's name on the avatar: "name, Online".
  const presence = statusMatch;
  const statusOf = element => {
    const label = (element.querySelector('[class*="avatar"][aria-label]')?.getAttribute("aria-label") || "").trim();
    return presence.find(([pattern]) => pattern.test(label))?.[1];
  };
  // Discord rolls the subtext between several activities and duplicates it for
  // accessibility. Reading the whole container joins the game, "+1" and voice.
  function activityLine(row) {
    const text = row?.querySelector('[class*="activityText"]') ?? row?.querySelector('[class*="subText" i]');
    if (!text) return;
    const visible = node => {
      if (node.nodeType === 3) return node.nodeValue || "";
      if (node.nodeType !== 1 || node.matches('[hidden],[aria-hidden="true"],[class*="visuallyHidden"],[class*="hovered"],[class*="moreActivities"],svg')) return "";
      return [...node.childNodes].map(visible).join("");
    };
    const line = visible(text).replace(/\s+/g, " ").trim();
    return line && line.length <= 140 ? line : undefined;
  }
  let readPresence;
  try { readPresence = window.__asterDiscordCalls?.friendPresence?.(accountId); } catch { /* Discord is starting. */ }
  const active = window.__asterPlaying;
  const playing = state.friendActivity = {};
  let domGames = 0;
  function activity(id, row, contact) {
    let live;
    try { live = readPresence?.(id, !!contact); } catch { /* The row can disappear during a refresh. */ }
    const status = live?.status ?? (row ? statusOf(row) : undefined);
    const recentGame = live?.recentGame;
    if (contact && live?.id) contact.recipientId = live.id;
    const gameName = status === "offline" ? undefined : live?.gameName;
    const game = gameName ? { gameSince: live.gameSince, gamePlatform: live.gamePlatform, gameIcon: live.gameIcon } : {};
    // A verified one-to-one DM can update the last friend's presence even when
    // the online list is empty. A missing row or a matching name proves nothing.
    if (live && (gameName || recentGame || live.status)) playing[live.id] = { gameName, ...game, recentGame, status };
    if (status === "offline" || gameName || !row) return { status, gameName, ...game, recentGame };
    const detail = activityLine(row);
    const shown = /^(?:playing|sta giocando a|sta giocando|gioca a|joue à|joue|spielt|jugando a|jugando|играет в|играет)\s+(.+)$/i.exec(detail ?? "");
    if (!shown) return { status, recentGame, detail };
    // A previous game can linger in the DOM after the presence has ended: what Discord's own presence says wins.
    // When that presence could not be read at all, the line Discord itself shows under the name is the game.
    if (live?.status) return { status, recentGame };
    const title = shown[1].trim().slice(0, 120);
    if (live?.id) playing[live.id] = { gameName: title, status };
    domGames++;
    return { status, gameName: title };
  }
  for (const friend of friends) {
    const link = rows.get(friend.id);
    const row = link.closest("li") || link;
    Object.assign(friend, activity(friend.id, row, friend));
    if (action !== "directory") continue;
    friend.avatar = image(link);
    friend.bot = Boolean(row.querySelector('[class*="botTag"], [class*="appTag"]')) || undefined;
    friend.unread = Number(/\d+/.exec(row.querySelector('[class*="numberBadge"]')?.textContent || "")?.[0] || 0) || undefined;
  }
  // Recheck known friends outside virtualised rows, including a friend who
  // starts a game after their last visible row. No profile requests here.
  if (accountId && active?.account === accountId) for (const id of active.ids) if (!playing[id]) activity(id);
  try { state.presenceReport = (readPresence?.report?.() ?? "no presence reader") + ", games read from the list " + domGames; } catch { /* Numbers only, optional. */ }
  // Conversation → friend from the client's loaded DMs, drawn or not, so a pinned
  // conversation and the same friend's presence are one person.
  let owners;
  try { owners = window.__asterDiscordCalls?.dmOwners?.(accountId); } catch { /* Discord is starting. */ }
  const dmByUser = new Map();
  if (owners) {
    state.dmOwners = owners;
    for (const [channel, user] of Object.entries(owners)) dmByUser.set(user, dmByUser.has(user) ? null : channel);
    for (const friend of friends) friend.recipientId ??= owners[friend.id];
  }
  const dmFor = id => dmByUser.get(id) || undefined;
  const finishPlaying = () => {
    const players = [], others = [];
    for (const id of Object.keys(playing)) {
      (playing[id].gameName || playing[id].recentGame ? players : others).push(id);
    }
    window.__asterPlaying = { account: accountId, ids: players.concat(others).slice(0, 400) };
  };
  if (action !== "directory") { finishPlaying(); return state; }
  const title = element => (element.querySelector('[class*="nameAndDecorators"] [class*="name"],[class*="overflow"],[class*="name_"]')?.textContent?.trim()
    || element.getAttribute("aria-label")?.trim() || element.textContent?.trim() || "").slice(0,100);
  const unique = list => [...new Map(list.filter(item => item.id && item.name).map(item => [item.id, item])).values()].slice(0,200);
  // ---- Servers ----
  // Discord draws only the servers on screen, and none inside a closed folder. Each poll reads what is
  // drawn, scrolls the list a page further and, one at a time, opens a closed folder to read it and
  // closes it again on the next poll. What was read is kept in the page, so the list fills in a few polls.
  // The page's session storage keeps what was read through a reload of the page, so a reload never
  // starts again from the servers outside folders only.
  const memo = window.__asterGuilds ??= (() => {
    const fresh = { seen: new Map(), folders: new Map(), read: new Set(), opened: null, tick: 0, pass: 0, nextScan: 0, restored: false };
    try {
      const saved = JSON.parse(sessionStorage.getItem("__asterGuilds") || "null");
      if (saved && Array.isArray(saved.seen) && Array.isArray(saved.folders)) {
        for (const entry of saved.seen) if (entry && /^\d{16,20}$/.test(entry.id)) fresh.seen.set(entry.id, { ...entry, pass: 0 });
        for (const [key, folder] of saved.folders) if (typeof key === "string" && folder) fresh.folders.set(key, folder);
        fresh.restored = fresh.seen.size > 0;
      }
    } catch { /* unavailable: start empty */ }
    return fresh;
  })();
  memo.tick++;
  const absolute = (el, scroller) => el.getBoundingClientRect().top + (scroller?.scrollTop || 0) - (scroller?.getBoundingClientRect().top || 0);
  const guildNav = document.querySelector('[data-list-id="guildsnav"]');
  let guildScroller = guildNav;
  while (guildScroller && guildScroller !== document.body && !(guildScroller.scrollHeight > guildScroller.clientHeight + 8 && /auto|scroll/.test(getComputedStyle(guildScroller).overflowY))) guildScroller = guildScroller.parentElement;
  if (guildScroller === document.body) guildScroller = null;
  const mentionsIn = element => Number(/\d+/.exec(element?.querySelector('[class*="numberBadge"], [class*="mentionsBadge"]')?.textContent || "")?.[0] || 0) || undefined;
  let closeFolder = null, openFolder = null;
  for (const el of document.querySelectorAll('[data-list-item-id^="guildsnav___"]')) {
    const key = (el.getAttribute("data-list-item-id") || "").slice(12);
    const box = el.closest('[class*="listItem"]') || el.parentElement;
    if (el.hasAttribute("aria-expanded")) {
      // A folder: its name, its place, and whether it is open.
      const name = (el.getAttribute("aria-label") || "").replace(/,?\s*(folder|cartella|dossier|ordner|carpeta|папка).*$/i, "").trim().slice(0, 100);
      memo.folders.set(key, { name, pos: absolute(el, guildScroller), pass: memo.pass });
      const open = el.getAttribute("aria-expanded") === "true";
      // Closed after the servers inside are read: closing redraws the list.
      if (memo.opened === key && open && memo.tick > memo.openedAt) closeFolder = el;
      else if (!open && !memo.opened && !openFolder && !memo.read.has(key)) openFolder = { el, key };
      continue;
    }
    const id = /^\d{16,20}$/.test(key) ? key : undefined;
    if (!id) continue;
    const group = el.closest('ul[id^="folder-items-"], [role="group"][id^="folder-items-"]');
    const folder = group ? group.id.replace("folder-items-", "") : undefined;
    const pill = box?.querySelector('[class*="pill"] [class*="item"], [class*="pill"] span');
    const pillHeight = pill ? pill.getBoundingClientRect().height : 0;
    const name = (el.closest("[data-dnd-name]")?.getAttribute("data-dnd-name") || el.getAttribute("aria-label") || title(el)).trim()
      .replace(/^(?:\d+\s+\S+,\s*)+/, "").slice(0, 100);
    const previous = memo.seen.get(id);
    // Inside a folder Aster opened for a moment, the place is the folder's, so the order stays put.
    const pos = folder && memo.opened === folder ? (memo.folders.get(folder)?.pos ?? 0) + 0.01 * (previous?.slot ?? memo.seen.size)
      : absolute(el, guildScroller);
    memo.seen.set(id, { id, name, avatar: image(el) || image(box || el), mentions: mentionsIn(box), unread: pillHeight > 4 && pillHeight < 14 || undefined,
      folder, pos, slot: previous?.slot ?? memo.seen.size, pass: memo.pass });
  }
  // Servers Discord draws without a list id of their own: their drag name and the id in the icon's address.
  for (const el of guildNav ? guildNav.querySelectorAll("[data-dnd-name]") : []) {
    if (el.querySelector("[aria-expanded]") || el.closest("[aria-expanded]")) continue;
    const id = /\/icons\/(\d{16,20})\//.exec(el.querySelector("img")?.getAttribute("src") || "")?.[1]
      || /^guildsnav___(\d{16,20})$/.exec(el.querySelector('[data-list-item-id^="guildsnav___"]')?.getAttribute("data-list-item-id") || "")?.[1];
    if (!id || memo.seen.has(id)) continue;
    const box = el.closest('[class*="listItem"]') || el;
    const group = el.closest('ul[id^="folder-items-"], [role="group"][id^="folder-items-"]');
    memo.seen.set(id, { id, name: el.getAttribute("data-dnd-name").trim().slice(0, 100), avatar: image(el), mentions: mentionsIn(box),
      folder: group ? group.id.replace("folder-items-", "") : undefined, pos: absolute(el, guildScroller), slot: memo.seen.size, pass: memo.pass });
  }
  if (closeFolder) { closeFolder.click(); memo.read.add(memo.opened); memo.opened = null; }
  else if (openFolder) { openFolder.el.click(); memo.opened = openFolder.key; memo.openedAt = memo.tick; }
  // Scroll one page further; at the end the pass is complete and the list goes back to the top.
  const now = Date.now();
  // A folder Aster opened must be closed again: the list does not scroll away from it meanwhile, and
  // if it went out of the drawn part anyway, the list goes back to it.
  if (memo.opened && guildNav && !guildNav.querySelector('[data-list-item-id="guildsnav___' + memo.opened + '"]')) {
    const folder = memo.folders.get(memo.opened);
    if (guildScroller && folder && memo.tick - memo.openedAt < 6) guildScroller.scrollTop = Math.max(0, folder.pos - guildScroller.clientHeight / 3);
    else { memo.read.add(memo.opened); memo.opened = null; }
  }
  const scanning = guildScroller && now >= memo.nextScan && !memo.opened;
  if (scanning) {
    const end = guildScroller.scrollTop + guildScroller.clientHeight >= guildScroller.scrollHeight - 4;
    if (end && !memo.opened) {
      memo.pass++;
      guildScroller.scrollTop = 0;
      memo.nextScan = now + 30_000;
      // Servers left in the meantime go after two passes; those in closed folders stay while the folder does.
      prune();
      if (memo.pass % 10 === 0) memo.read.clear();
    } else if (!end) guildScroller.scrollTop += Math.max(40, guildScroller.clientHeight * 0.8);
  } else if (!guildScroller && guildNav && !memo.opened) { memo.pass++; prune(); }
  function prune() {
    // Servers left in the meantime go after a few passes; those in closed folders stay while the folder does.
    for (const [key, folder] of memo.folders) if ((folder.pass ?? 0) < memo.pass - 3) memo.folders.delete(key);
    for (const [id, entry] of memo.seen) if (entry.pass < memo.pass - 3 && !(entry.folder && memo.folders.has(entry.folder))) memo.seen.delete(id);
  }
  const guilds = [...memo.seen.values()].sort((a, b) => a.pos - b.pos).slice(0, 200)
    .map(({ pos, slot, pass, folder, ...entry }) => ({ ...entry, folder: folder ? memo.folders.get(folder)?.name || undefined : undefined }));
  // Complete once a whole pass is done with every folder read: until then the list may lack servers
  // (in a closed folder, or not drawn yet) and Aster keeps the ones it already knows.
  const guildsComplete = Boolean(guildNav) && memo.pass > 0 && !memo.opened && [...memo.folders.keys()].every(key => memo.read.has(key));
  if (guildNav && memo.tick % 3 === 0) {
    try { sessionStorage.setItem("__asterGuilds", JSON.stringify({ seen: [...memo.seen.values()], folders: [...memo.folders] })); } catch { /* full: memory only */ }
  }
  const guildId = /^\/channels\/(\d{16,20})(?:\/|$)/.exec(location.pathname)?.[1];
  const voiceLabel = /(voice|vocale|vocal|sprach|voz|голос|stage|palco|scène|bühne|escenario|трибун)/i;
  const unreadLabel = /\b(unread|non lett|non lu|ungelesen|sin leer|no leído|непрочитан)/i;
  const channelOf = el => {
    const row = el.closest("li") || el;
    const users = [...row.querySelectorAll('[class*="voiceUser"] [class*="username"],[class*="voiceUser"] [class*="usernameFont"]')]
      .map(user => displayName(user).slice(0, 60)).filter(Boolean).slice(0, 12);
    const userAvatars = users.length ? [...row.querySelectorAll('[class*="voiceUser"]')].slice(0, users.length).map(user => {
      const src = user.querySelector("img")?.getAttribute("src") || /url\(["']?([^"')]+)/.exec(user.querySelector('[style*="background-image"]')?.getAttribute("style") || "")?.[1] || "";
      return /^https:\/\/(?:cdn\.discordapp\.com|media\.discordapp\.net)\//.test(src) ? src : null;
    }) : undefined;
    const name = title(el);
    const label = (el.getAttribute("aria-label") || "").replace(name, "");
    // The accessible label names the channel type after the channel's own name, which may contain any word.
    const voice = users.length > 0 || voiceLabel.test(label);
    return { id: new RegExp("^/channels/" + guildId + "/(\\d{16,20})/?$").exec(el.getAttribute("href"))?.[1], name,
      kind: voice ? "voice" : "text", detail: voice && users.length ? users.join(", ") : undefined, users: voice ? users : undefined,
      userAvatars: voice && userAvatars?.length === users.length ? userAvatars : undefined,
      hasUnread: Boolean(el.closest('[class*="modeUnread"]') || unreadLabel.test(label)) || undefined, mentions: mentionsIn(row) };
  };
  const inList = el => !el.closest('[class*="panels_"],[class*="connection_"]');
  let channels = [];
  if (guildId) {
    // In the order of the sidebar, with the category each channel sits under.
    const sidebar = document.getElementById("channels") || document.querySelector('nav[class*="container"] ul');
    let category;
    for (const item of sidebar ? sidebar.querySelectorAll("li") : []) {
      const link = item.querySelector('a[href^="/channels/' + guildId + '/"]');
      if (link && inList(link)) { const channel = channelOf(link); if (category) channel.category = category; channels.push(channel); continue; }
      const header = item.querySelector('[aria-expanded]');
      if (header) category = (item.querySelector("h3, h2, [class*='name']")?.textContent || header.getAttribute("aria-label") || "").trim().slice(0, 100) || undefined;
    }
    if (!channels.length) channels = [...document.querySelectorAll('a[href^="/channels/' + guildId + '/"]')].filter(inList).map(channelOf);
    channels = unique(channels);
  }
  // The member list on the right of a server channel, when Discord shows it.
  const memberList = [...document.querySelectorAll('[class*="membersWrap"], aside[class*="members"]')].find(el => el.getClientRects().length);
  let memberGroup;
  const members = [];
  for (const el of memberList ? memberList.querySelectorAll('[class*="membersGroup"], [data-list-item-id^="members-"], [class*="member_"][role="listitem"]') : []) {
    if (el.matches('[class*="membersGroup"]')) { memberGroup = (el.textContent || "").trim().slice(0, 60); continue; }
    if (members.some(member => member.element === el || member.element.contains(el))) continue;
    const name = displayName(el);
    if (!name) continue;
    members.push({ element: el, id: /\/avatars\/(\d{16,20})\//.exec(image(el) || "")?.[1] || (el.getAttribute("data-list-item-id") || name), name, avatar: image(el),
      status: statusOf(el), detail: activityLine(el), group: memberGroup });
    if (members.length >= 120) break;
  }
  const friendsPage = location.pathname.replace(/\/$/, "") === "/channels/@me";
  const friendsTab = currentFriendTab();
  const people = unique([...document.querySelectorAll('[class*="peopleListItem"]')].map(el => {
    const id = personId(el);
    const incoming = labelled(el, /^(accept|accetta|accepter|annehmen|aceptar|принять)$/i) || el.querySelector('[class*="actionAccept"]');
    const name = displayName(el) || title(el);
    const summary = friendsTab === "blocked" || friendsTab === "pending" ? { status: statusOf(el) } : activity(id, el);
    // Unidentified rows are display-only and can never be used to address a DM.
    const localKey = el.getAttribute("data-list-item-id") || el.querySelector('[class*="userTagUsername"]')?.textContent?.trim() || name;
    return { id: id || "row:" + localKey, name, avatar: image(el), ...summary,
      bot: Boolean(el.querySelector('[class*="botTag"], [class*="appTag"]')) || undefined,
      messageable: Boolean(messageButton(el) && id),
      request: friendsTab === "pending" ? (incoming ? "incoming" : "outgoing") : undefined, blocked: friendsTab === "blocked" || undefined };
  }));
  const events = unique([...document.querySelectorAll('a[href^="/events/"]')].map(el => ({
    id: /^\/events\/\d{16,20}\/(\d{16,20})/.exec(el.getAttribute("href"))?.[1], name: title(el)
  })));
  for (const person of people) {
    if (person.id.startsWith("row:")) continue;
    const existing = friends.find(friend => friend.recipientId === person.id) ?? friends.find(friend => friend.avatar?.includes("/avatars/" + person.id + "/"));
    person.dm = existing?.id ?? dmFor(person.id);
  }
  // ---- Every friend, from the «All» tab ----
  // Discord draws only the rows on screen. As for the servers, each read keeps what is drawn, scrolls the
  // list a page further and starts again from the top at the end; the list is complete after one pass,
  // or as soon as it holds as many friends as Discord counts in the header.
  if (!window.__asterFriends || window.__asterFriends.account !== accountId) {
    window.__asterFriends = { account: accountId, seen: new Map(), pass: 0, complete: false };
  }
  const fmemo = window.__asterFriends;
  let friendsAll;
  if (friendsPage && friendsTab === "all") {
    const first = document.querySelector('[class*="peopleListItem"]');
    let scroller = first?.parentElement;
    while (scroller && scroller !== document.body && !(scroller.scrollHeight > scroller.clientHeight + 8 && /auto|scroll/.test(getComputedStyle(scroller).overflowY))) scroller = scroller.parentElement;
    if (scroller === document.body) scroller = null;
    const header = [...(document.querySelector('main,[role="main"]') || document).querySelectorAll('h2, h3, [class*="title"], [class*="sectionTitle"]')]
      .map(el => (el.textContent || "").trim()).find(label => /[—–-]\s*\d+$/.test(label) && label.length < 60);
    const total = header ? Number(/(\d+)$/.exec(header)[1]) : undefined;
    const prune = () => { for (const [id, entry] of fmemo.seen) if (entry.pass < fmemo.pass - 1) fmemo.seen.delete(id); };
    let roster;
    try { roster = window.__asterDiscordCalls?.friendDirectory?.(accountId); } catch { /* use the page */ }
    for (const person of people) fmemo.seen.set(person.id, { ...person, pass: fmemo.pass });
    // Keep scanning even with a complete roster: opening a first DM may still need a button off screen.
    if (scroller && first) {
      const end = scroller.scrollTop + scroller.clientHeight >= scroller.scrollHeight - 4;
      if (end) { fmemo.pass++; fmemo.complete = true; prune(); scroller.scrollTop = 0; }
      else scroller.scrollTop += Math.max(40, scroller.clientHeight * 0.8);
    } else if (first) { fmemo.pass++; fmemo.complete = true; prune(); }
    if (total !== undefined) fmemo.complete = total === 0 || fmemo.seen.size === total;
    if (roster?.length && (total === undefined ? roster.length >= people.length : total === roster.length)) {
      // Only a verified ID can attach row-specific actions or an existing DM.
      const visible = new Map(people.map(person => [person.id, person]));
      friendsAll = roster.map(person => visible.get(person.id) || { ...person, ...activity(person.id) });
      fmemo.complete = true;
    } else if (first || total === 0) {
      if (total === 0) fmemo.seen.clear();
      friendsAll = [...fmemo.seen.values()].map(({ pass, ...person }) => {
        if (person.id.startsWith("row:")) return person;
        const fresh = playing[person.id] ?? activity(person.id);
        return { ...person, status: fresh.status ?? person.status,
          gameName: fresh.gameName, gameSince: fresh.gameSince, gamePlatform: fresh.gamePlatform, gameIcon: fresh.gameIcon, recentGame: fresh.recentGame };
      });
    }
    if (friendsAll) friendsAll = friendsAll.map(person => person.dm || person.id.startsWith("row:") || !dmFor(person.id) ? person : { ...person, dm: dmFor(person.id) });
    friendsAll?.sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: "base" }));
  }
  finishPlaying();
  const eventsEntry = guildId ? document.querySelector('[data-list-item-id*="upcoming-events"], [data-list-item-id*="guild-events"]') : null;
  const events_ = eventsEntry ? { count: Number(/\d+/.exec(eventsEntry.textContent || "")?.[0] || 0) || undefined } : undefined;
  return {...state, guilds, guildsComplete, friendsAll, friendsAllComplete: friendsAll ? fmemo.complete : undefined, guildId, channels, people, guildEvents: events_, friendsPage, friendsTab: friendsPage ? friendsTab || "online" : undefined, events,
    members: members.length ? members.map(({ element, ...member }) => member) : undefined, membersShown: Boolean(memberList),
    home: location.pathname.startsWith("/channels/@me")};
})
