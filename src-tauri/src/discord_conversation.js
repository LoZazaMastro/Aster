(({ action, channel, guild, text, message: target, emoji }) => {
  if (!["https://discord.com", "https://www.discord.com"].includes(location.origin)
      || !/^\d{16,20}$/.test(channel)
      || (guild != null && !/^\d{16,20}$/.test(guild))
      || location.pathname.replace(/\/$/, "") !== "/channels/" + (guild ?? "@me") + "/" + channel) return null;

  const main = document.querySelector('main,[role="main"]') || document;
  const usable = element => element && !element.matches(':disabled,[aria-disabled="true"]') && element.getClientRects().length;
  const composer = [...main.querySelectorAll('[role="textbox"][contenteditable="true"][data-slate-editor="true"]')].find(usable);
  const button = (scope, label) => [...scope.querySelectorAll('button[aria-label],[role="button"][aria-label]')]
    .find(element => usable(element) && label.test(element.getAttribute("aria-label")?.replace(/\s*\((?:Ctrl|Alt|Shift|⌘)[^)]*\)\s*$/i, "").trim()));
  const leave = button(document, /^(disconnect|disconnect from voice|leave (?:voice(?: channel)?|call)|end call|disconnetti|termina chiamata|déconnecter|raccrocher|verbindung trennen|anruf beenden|desconectar|terminar llamada|отключиться|завершить звонок)$/i);
  // In a language without a pattern a direct message is still called through discord_calls.js.
  const call = leave ? undefined : button(document, /^(start (?:a )?voice call|voice call|avvia (?:una )?chiamata vocale|chiamata vocale|démarrer (?:un )?appel vocal|appel vocal|sprachanruf starten|iniciar (?:una )?llamada de voz|начать голосовой звонок)$/i);

  if (action === "send") {
    if (!composer || typeof text !== "string" || !text.trim() || text.length > 2000 || composer.textContent.trim()) return false;
    composer.focus();
    if (document.activeElement !== composer || !document.execCommand("insertText", false, text)) return false;
    const form = composer.closest("form");
    const send = form && button(form, /^(send(?: message)?|invia(?: messaggio)?|envoyer(?: le message)?|nachricht senden|enviar(?: mensaje)?|отправить(?: сообщение)?)$/i);
    if (send) { send.click(); return true; }
    const submit = new KeyboardEvent("keydown", { key: "Enter", code: "Enter", keyCode: 13, which: 13, bubbles: true, cancelable: true });
    composer.dispatchEvent(submit);
    return submit.defaultPrevented || !composer.textContent.trim();
  }
  if (action === "call") {
    if (!call) return false;
    call.click();
    return true;
  }
  // ---- Acting on one message: its toolbar appears when the pointer is over it ----
  const messageItem = id => document.getElementById("chat-messages-" + channel + "-" + id)
    || [...main.querySelectorAll('li[id^="chat-messages-"]')].find(item => item.id.endsWith("-" + id));
  const hover = element => { for (const type of ["pointerover", "pointerenter", "mouseover", "mouseenter", "mousemove"]) element.dispatchEvent(new MouseEvent(type, { bubbles: true })); };
  const toolbarButton = (item, label) => [...item.querySelectorAll('[class*="buttonContainer"] [aria-label], [role="group"] [aria-label]')]
    .find(element => label.test((element.getAttribute("aria-label") || "").trim()));
  if (action === "react") {
    const item = target && messageItem(target);
    if (!item || typeof emoji !== "string") return false;
    const [character, name] = emoji.split("|");
    // A reaction already under the message: pressing it adds or removes Aster's.
    const existing = [...item.querySelectorAll('[class*="reaction_"]')].find(reaction => {
      const image = reaction.querySelector("img");
      return image?.getAttribute("alt") === character || (name && image?.getAttribute("alt") === ":" + name + ":") || (reaction.textContent || "").includes(character);
    });
    if (existing) { (existing.querySelector('[role="button"], button') || existing).click(); return true; }
    const picker = document.querySelector('#emoji-picker-tab-panel, [class*="emojiPicker"]');
    const search = picker?.querySelector('input');
    if (search) {
      const query = name || character;
      if (search.value !== query) {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(search, query);
        search.dispatchEvent(new Event("input", { bubbles: true }));
        return "pending";
      }
      // Enter picks the first result, as it does for a player typing in the picker.
      search.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", code: "Enter", keyCode: 13, which: 13, bubbles: true }));
      return true;
    }
    hover(item);
    const add = toolbarButton(item, /^(add reaction|aggiungi reazione|ajouter une réaction|reaktion hinzufügen|añadir reacción|agregar reacción|добавить реакцию)$/i);
    if (add) add.click();
    else {
      // The quick reactions carry a picture of their emoji; the first drawn icon after them opens the picker.
      const tools = [...item.querySelectorAll('[class*="buttonContainer"] [role="button"][aria-label], [class*="buttonContainer"] button[aria-label]')];
      tools.find(tool => !tool.querySelector("img") && tool.querySelector("svg"))?.click();
    }
    return "pending";
  }
  if (action === "reply") {
    const item = target && messageItem(target);
    if (!item) return false;
    // The entry of the message's own menu has the same id in every language.
    const entry = document.getElementById("message-reply");
    if (entry) { entry.click(); return true; }
    hover(item);
    const reply = toolbarButton(item, /^(reply|rispondi|répondre|antworten|responder|ответить)$/i);
    if (!reply) {
      const box = item.querySelector('[class*="contents"]') || item;
      const rect = box.getBoundingClientRect();
      box.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2, clientX: rect.left + 20, clientY: rect.top + 10 }));
      return "pending";
    }
    reply.click();
    return true;
  }
  // The button under «someone joined»: by its words, or by the sticker drawn in it.
  const waveButton = item => [...item.querySelectorAll('button, [role="button"]')].find(button =>
    /^(wave|say hi|saluta|salut|winken|saludar|помахать)/i.test(((button.textContent || "") + " " + (button.getAttribute("aria-label") || "")).trim())
    || button.matches('[class*="welcomeCTA"]') || button.querySelector('[class*="welcomeCTA"]'));
  if (action === "wave") {
    const item = target && messageItem(target);
    const wave = item && waveButton(item);
    if (!wave) return false;
    wave.click();
    return true;
  }
  // The message's own context menu, as a right click opens it: each item has a fixed id.
  const menuItems = { "pin-message": ["message-pin", "message-unpin"], delete: ["message-delete"], "mark-unread": ["message-mark-unread"], edit: ["message-edit"] };
  if (menuItems[action]) {
    const item = target && messageItem(target);
    if (!item) return false;
    const confirm = [...document.querySelectorAll('[role="dialog"]')].map(dialog => dialog.querySelector('button[type="submit"]')).find(Boolean);
    if (confirm && (action === "delete" || action === "pin-message")) { confirm.click(); return true; }
    if (action === "edit") {
      const editor = item.querySelector('[role="textbox"][contenteditable="true"]');
      if (editor) {
        if (typeof text !== "string" || !text.trim()) return false;
        editor.focus();
        document.execCommand("selectAll", false);
        if (!document.execCommand("insertText", false, text)) return false;
        editor.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", code: "Enter", keyCode: 13, which: 13, bubbles: true, cancelable: true }));
        return true;
      }
    }
    const entry = menuItems[action].map(id => document.getElementById(id)).find(Boolean);
    if (entry) {
      entry.click();
      // Marking unread needs no confirmation; the others draw a dialog or an editor next.
      return action === "mark-unread" ? true : "pending";
    }
    const box = item.querySelector('[class*="contents"]') || item;
    const rect = box.getBoundingClientRect();
    box.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2, clientX: rect.left + 20, clientY: rect.top + 10 }));
    return "pending";
  }
  // Threads of the channel: the header's button opens their list; a thread is a channel of its own.
  if (action === "threads") {
    const list = [...document.querySelectorAll('[class*="popout" i], [role="dialog"]')].find(el => el.querySelector('a[href^="/channels/"]') && /thread|discuss|fil|hilo|ветк/i.test(el.className + " " + (el.getAttribute("aria-label") || "")));
    const toggle = button(document, /^(threads|thread|discussioni|fils|hilos|ветки)$/i);
    if (!list) { if (!toggle) return false; toggle.click(); return "pending"; }
    const found = [...list.querySelectorAll('a[href^="/channels/"]')].map(link => ({ id: /(\d{16,20})\/?$/.exec(link.getAttribute("href"))?.[1] || "",
      name: (link.querySelector('[class*="name"], h3')?.textContent || link.textContent || "").trim().slice(0, 120) })).filter(thread => thread.id && thread.name).slice(0, 30);
    toggle?.click();
    return found;
  }
  // Notifications of the channel: Discord's menu of radio items.
  if (action === "notify" || action === "notify-set") {
    const items = [...document.querySelectorAll('[role="menuitemradio"]')].filter(el => el.getClientRects().length);
    if (!items.length) {
      const bell = button(document, /^(notification settings|impostazioni notifiche|paramètres de notification|benachrichtigungseinstellungen|ajustes de notificaciones|configuración de notificaciones|настройки уведомлений)$/i);
      if (!bell) return false;
      bell.click();
      return "pending";
    }
    if (action === "notify-set") { const item = items[Number(emoji)]; if (!item) return false; item.click(); return true; }
    const found = items.map(item => ({ label: (item.textContent || "").trim().slice(0, 80), checked: item.getAttribute("aria-checked") === "true" }));
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", code: "Escape", keyCode: 27, bubbles: true }));
    return found;
  }
  if (action === "reply-cancel") {
    const bar = main.querySelector('[class*="replyBar"]');
    if (!bar) return true;
    const close = button(bar, /^(cancel reply|close|annulla risposta|chiudi|annuler la réponse|fermer|antwort abbrechen|schließen|cancelar respuesta|cerrar|отменить ответ|закрыть)$/i)
      || bar.querySelector('[role="button"], button');
    if (!close) return false;
    close.click();
    return true;
  }
  if (action === "pins") {
    const popout = document.querySelector('[class*="messagesPopout"]');
    const pins = button(document, /^(pinned messages|pins|messaggi fissati|messages épinglés|angeheftete nachrichten|mensajes fijados|закреплённые сообщения|закрепленные сообщения)$/i);
    if (!popout) { if (!pins) return false; pins.click(); return "pending"; }
    const found = [...popout.querySelectorAll('[id^="message-content-"]')].slice(0, 25).map(content => {
      const item = content.closest('[class*="messageGroupWrapper"], [class*="message_"]') || content.parentElement;
      return { id: /(\d{16,20})$/.exec(content.id)?.[1] || "", author: (item?.querySelector('[class*="username"]')?.textContent || "").trim().slice(0, 100),
        text: (content.innerText ?? content.textContent ?? "").trim().slice(0, 500), time: item?.querySelector("time[datetime]")?.getAttribute("datetime") || undefined };
    }).filter(pin => pin.id && pin.text);
    pins?.click();
    return found;
  }
  // ---- Steps through Discord's own dialogs (forward, search, profile, GIFs, add to DM) ----
  // Each call does one step and answers "pending" until the dialog is done. Selectors are Discord's
  // ids and aria labels where it has them, its class prefixes otherwise; see discord_selectors in the notes.
  const setInput = (input, value) => {
    const proto = input instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(proto, "value").set.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const typeInto = (editor, value) => { editor.focus(); document.execCommand("selectAll", false); return document.execCommand("insertText", false, value); };
  const escape = () => document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", code: "Escape", keyCode: 27, bubbles: true }));
  const dialogWith = test => [...document.querySelectorAll('[role="dialog"], [class*="popout" i]')].find(el => el.getClientRects().length && test(el));
  const submitIn = scope => [...scope.querySelectorAll('button[type="submit"]')].filter(usable).pop()
    || [...scope.querySelectorAll("button")].reverse().find(el => usable(el) && /^(send|invia|envoyer|senden|enviar|отправить|add|aggiungi|ajouter|hinzufügen|añadir|добавить|create group dm|crea dm di gruppo|créer|erstellen|crear|создать)/i.test((el.textContent || "").trim()));
  const readResults = scope => [...scope.querySelectorAll('[id^="message-content-"]')].slice(0, 25).map(content => {
    const item = content.closest('[class*="messageGroupWrapper"], [class*="message_"], li') || content.parentElement;
    return { id: /(\d{16,20})$/.exec(content.id)?.[1] || "", author: (item?.querySelector('[class*="username"]')?.textContent || "").trim().slice(0, 100),
      text: (content.innerText ?? content.textContent ?? "").trim().slice(0, 500), time: item?.querySelector("time[datetime]")?.getAttribute("datetime") || undefined,
      avatar: cdnPicture(item?.querySelector('img[class*="avatar"]')?.getAttribute("src")) };
  }).filter(found => found.id && found.text);
  function cdnPicture(src) { return /^https:\/\/(?:cdn\.discordapp\.com|media\.discordapp\.net)\//.test(src || "") ? src : undefined; }
  const state = window.__asterSteps ??= {};

  if (action === "forward") {
    // Forward: the message's menu item opens a dialog listing destinations with a search field.
    const dialog = dialogWith(el => el.querySelector("input") && (state.forwardOpened === target || /forward|inoltra|transférer|weiterleiten|reenviar|переслать/i.test(el.textContent || "")));
    if (!dialog) {
      const entry = document.getElementById("message-forward");
      if (entry) { entry.click(); state.forwardOpened = target; return "pending"; }
      const item = target && messageItem(target);
      if (!item || typeof text !== "string" || !text.trim()) return false;
      hover(item);
      const tool = toolbarButton(item, /^(forward|inoltra|transférer|weiterleiten|reenviar|переслать)$/i);
      if (tool) { tool.click(); return "pending"; }
      const box = item.querySelector('[class*="contents"]') || item;
      const rect = box.getBoundingClientRect();
      box.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2, clientX: rect.left + 20, clientY: rect.top + 10 }));
      return "pending";
    }
    const input = dialog.querySelector("input");
    if (input.value !== text) { setInput(input, text); state.forwardPicked = false; return "pending"; }
    if (!state.forwardPicked) {
      const row = dialog.querySelector('[role="checkbox"], [class*="destinationRow"], [role="listitem"], [role="option"]');
      if (!row) return "pending";
      row.click();
      state.forwardPicked = true;
      return "pending";
    }
    const send = submitIn(dialog);
    if (!send) return "pending";
    send.click();
    state.forwardPicked = false;
    state.forwardOpened = undefined;
    return true;
  }
  if (action === "search" || action === "search-close") {
    // The header's search bar: type, Enter, then read the results drawn on the right.
    const results = document.querySelector('[class*="searchResultsWrap"], [class*="searchResults_"], section[aria-label*="search" i]');
    if (action === "search-close") { if (results) escape(); const clear = button(document, /^(clear search|cancella ricerca|effacer la recherche|suche löschen|borrar búsqueda|очистить поиск)$/i); clear?.click(); return true; }
    if (results && state.searched === text) {
      if (results.querySelector('[class*="searching"], [class*="spinner"]')) return "pending";
      return readResults(results);
    }
    const bar = document.querySelector('[class*="search_"] [role="combobox"], [class*="searchBar"] [contenteditable="true"], [aria-label*="search" i][contenteditable="true"], [aria-label*="cerca" i][contenteditable="true"]');
    if (!bar || typeof text !== "string" || !text.trim()) return false;
    if ((bar.textContent || "").trim() !== text.trim()) { typeInto(bar, text.trim()); return "pending"; }
    bar.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", code: "Enter", keyCode: 13, which: 13, bubbles: true, cancelable: true }));
    state.searched = text;
    return "pending";
  }
  if (action === "profile") {
    // Direct messages: the header's «user profile» button shows Discord's profile panel on the right.
    const panel = document.querySelector('[class*="profilePanel"], aside[class*="userProfile"], [class*="userPanelOuter"]');
    if (!panel) {
      const toggle = button(document, /^(show user profile|mostra profilo utente|afficher le profil|benutzerprofil anzeigen|mostrar perfil de usuario|показать профиль пользователя)$/i);
      if (!toggle) return false;
      toggle.click();
      return "pending";
    }
    const sections = {};
    for (const heading of panel.querySelectorAll("h2, h3, [class*='title']")) {
      const label = (heading.textContent || "").trim().toLowerCase();
      const body = heading.nextElementSibling;
      if (body && label) sections[label] = (body.innerText ?? body.textContent ?? "").trim().slice(0, 600);
    }
    const find = pattern => Object.entries(sections).find(([label]) => pattern.test(label))?.[1];
    const count = pattern => [...panel.querySelectorAll("button, [role='button']")].map(el => (el.textContent || "").trim()).find(label => pattern.test(label));
    const banner = panel.querySelector('[class*="banner"]');
    return { name: (panel.querySelector('[class*="nickname"], h1, [class*="displayName"]')?.textContent || "").trim().slice(0, 100) || undefined,
      username: (panel.querySelector('[class*="userTag"], [class*="discriminator"], [class*="username"]')?.textContent || "").trim().slice(0, 60) || undefined,
      pronouns: (panel.querySelector('[class*="pronouns"]')?.textContent || "").trim().slice(0, 40) || undefined,
      about: find(/about me|su di me|à propos|über mich|acerca de mí|обо мне|bio/i),
      since: find(/member since|membro dal|membre depuis|mitglied seit|miembro desde|участник с/i),
      color: banner ? getComputedStyle(banner).backgroundColor : undefined,
      servers: count(/mutual servers|server in comune|serveurs en commun|gemeinsame server|servidores en común|общие серверы/i) ? [] : undefined };
  }
  if (action === "gifs" || action === "gif-send") {
    // The composer's GIF picker: its trending category, then the pictures in it.
    const picker = document.getElementById("gif-picker-tab-panel") || document.querySelector('[class*="gifPicker"]');
    if (!picker) {
      const open = button(main, /^(open gif picker|apri selettore gif|apri il selettore delle gif|ouvrir le sélecteur de gif|gif-auswahl öffnen|abrir selector de gif|открыть выбор gif|gif)$/i)
        // Every language keeps the word GIF, and only this button of the composer has it.
        || (composer?.closest("form") && button(composer.closest("form"), /gif/i));
      if (!open) return false;
      open.click();
      return "pending";
    }
    const results = [...picker.querySelectorAll('[class*="result"] video, [class*="result"] img, [class*="gif"] video')].filter(el => el.getClientRects().length);
    if (!results.length || !picker.querySelector('[class*="result"] video, [class*="result"] img[src*="tenor"], [class*="result"] img[src*="giphy"]')) {
      const trending = picker.querySelector('[class*="categoryFade"], [class*="category"], [class*="result"]');
      if (trending && !state.gifCategory) { trending.click(); state.gifCategory = true; }
      return "pending";
    }
    if (action === "gif-send") {
      const pick = results[Number(emoji)];
      if (!pick) return false;
      (pick.closest('[class*="result"]') || pick).click();
      state.gifCategory = false;
      return true;
    }
    const list = results.slice(0, 18).map((element, index) => ({ id: String(index), src: element.getAttribute("poster") || element.getAttribute("src") || "" }))
      .filter(gif => /^https:\/\//.test(gif.src));
    return list;
  }
  if (action === "add-to-dm") {
    // «Add friends to DM»: the header's popout lists friends with a search field and checkboxes.
    const popout = dialogWith(el => el.querySelector('input') && el.querySelector('[role="checkbox"], input[type="checkbox"]'));
    if (!popout) {
      const toggle = button(document, /^(add friends to dm|aggiungi amici al (?:dm|messaggio diretto)|ajouter des amis au mp|freunde zur dn hinzufügen|añadir amigos al md|добавить друзей в лс)$/i)
        // A direct message's toolbar always ends with «add friends» and then the profile.
        || (!guild ? [...document.querySelectorAll('[class*="toolbar_"] > [role="button"][aria-label], [class*="toolbar_"] > button[aria-label]')].filter(usable).at(-2) : undefined);
      if (!toggle) return false;
      toggle.click();
      state.addPicked = false;
      return "pending";
    }
    const input = popout.querySelector("input:not([type='checkbox'])");
    if (input && typeof text === "string" && input.value !== text) { setInput(input, text); return "pending"; }
    if (!state.addPicked) {
      const box = popout.querySelector('[role="checkbox"], input[type="checkbox"]');
      if (!box) return "pending";
      (box.closest('[role="option"], [class*="friend"], label') || box).click();
      state.addPicked = true;
      return "pending";
    }
    const add = submitIn(popout);
    if (!add) return "pending";
    add.click();
    state.addPicked = false;
    return true;
  }
  if (action === "jump") {
    // A search result or a pinned message: Discord's own «Jump» button loads the chat around it.
    const holder = document.querySelector('[class*="searchResultsWrap"], [class*="searchResults_"], [class*="messagesPopout"]');
    const content = holder && [...holder.querySelectorAll('[id^="message-content-"]')].find(el => el.id.endsWith("-" + target) || el.id.endsWith(target));
    if (!content) {
      if (state.jumpTried === target) { state.jumpTried = ""; return false; }
      const pins = button(document, /^(pinned messages|pins|messaggi fissati|messages épinglés|angeheftete nachrichten|mensajes fijados|закреплённые сообщения|закрепленные сообщения)$/i);
      if (!pins) return false;
      pins.click();
      state.jumpTried = target;
      return "pending";
    }
    const item = content.closest('[class*="messageGroupWrapper"], [class*="message_"], li') || content.parentElement;
    hover(item);
    const jump = [...item.querySelectorAll('button, [role="button"], [class*="jumpButton"]')].find(el => usable(el)
      && /^(jump|vai|salta|aller|springen|ir|перейти)/i.test((el.textContent || el.getAttribute("aria-label") || "").trim()));
    if (!jump) return "pending";
    jump.click();
    state.jumpTried = "";
    return true;
  }
  if (action === "close-panels") { escape(); return true; }
  if (action !== "read") return false;

  // Only the message list of the currently selected conversation is eligible.
  const list = main.querySelector('[data-list-id="chat-messages"],[role="log"]');
  const messages = [];
  const seen = new Set();
  // The signed-in account is read from its own avatar in the user panel, as the widget does.
  const avatarId = image => /\/avatars\/(\d{16,20})\//.exec(image?.getAttribute("src") || "")?.[1];
  const self = avatarId(document.querySelector('[class*="panels_"] [class*="avatarWrapper"] img, [class*="accountPanel"] img[src*="/avatars/"]'));
  // Pictures come only from Discord's own CDN.
  const cdn = src => /^https:\/\/(?:cdn\.discordapp\.com|media\.discordapp\.net)\//.test(src || "") ? src : undefined;
  const owners = new Map();
  const avatars = new Map();
  const writers = new Map();
  let writer = "";
  let owner;
  let face;
  for (const item of list?.querySelectorAll('li[id^="chat-messages-"],[role="listitem"]') ?? []) {
    owner = avatarId(item.querySelector('img[src*="/avatars/"]')) ?? owner;
    owners.set(item, owner);
    // The first message of a group carries the author's picture; the next ones keep it.
    const head = item.querySelector('[id^="message-username-"]');
    if (head) { face = cdn(item.querySelector('img[class*="avatar"]')?.getAttribute("src")); writer = head.textContent.trim().slice(0, 100); }
    avatars.set(item, face);
    // The next messages of a group have no name of their own: they keep the one above.
    writers.set(item, writer);
  }
  let remaining = 20_000;
  let items = [...(list?.querySelectorAll('li[id^="chat-messages-"]') ?? [])];
  if (!items.length) items = [...new Set([...(list?.querySelectorAll('[id^="message-content-"]') ?? [])].map(content => content.closest('li,[role="listitem"]')).filter(Boolean))];
  items = items.slice(-40).reverse();
  for (const message of items) {
    const content = message.querySelector('[id^="message-content-"]');
    const id = /^message-content-(\d{16,20})$/.exec(content?.id || "")?.[1] || /^chat-messages-(?:\d{16,20}-)?(\d{16,20})$/.exec(message.id)?.[1];
    if (!id || seen.has(id)) continue;
    const labelled = (message.getAttribute("aria-labelledby") || "").split(/\s+/)
      .find(name => /^message-username-\d{16,20}$/.test(name));
    const author = message.querySelector('[id^="message-username-"]') || (labelled && document.getElementById(labelled));
    // System messages (someone joined, a call started…) carry hidden text for screen readers, the time
    // twice and a wave button inside their content: only the visible sentence is kept.
    const system = !message.querySelector('[id^="message-username-"]') && Boolean(message.querySelector('[class*="systemMessage"], [class*="isSystemMessage"]')
      || message.matches('[class*="systemMessage"]') || content?.closest('[class*="systemMessage"]'));
    const visibleText = element => {
      const copy = element.cloneNode(true);
      copy.querySelectorAll('time, button, [role="button"], [class*="hiddenVisually"], [class*="timestamp"], [class*="separator"], [aria-hidden="true"]').forEach(node => node.remove());
      return system ? (copy.textContent || "").replace(/\s+/g, " ").replace(/\s+([.,!?;:])/g, "$1").trim() : (copy.innerText ?? copy.textContent ?? "").trim();
    };
    const text = content ? visibleText(content).slice(0, Math.min(2000, remaining)) : "";
    const highlight = system ? (content?.querySelector('[class*="username"], strong, a')?.textContent || "").trim().slice(0, 100) || undefined : undefined;
    const wave = system ? Boolean(waveButton(message)) : undefined;
    // Attachments and embedded pictures: at most two, never emoji, stickers or avatars.
    const accessories = document.getElementById("message-accessories-" + id);
    const images = [...new Set([...(accessories?.querySelectorAll("img[src]") ?? [])].filter(image => !image.closest('article, [class*="reaction"]')).map(image => cdn(image.getAttribute("src")))
      .filter(src => src && !/\/(?:emojis|stickers|avatars|guilds|role-icons|avatar-decoration-presets)\//.test(src)))].slice(0, 2);
    const stamp = message.querySelector("time[datetime]")?.getAttribute("datetime");
    const time = stamp && !Number.isNaN(Date.parse(stamp)) ? new Date(stamp).toISOString() : undefined;
    // Reactions: the emoji (a character, or Discord's picture for a server emoji), how many, and whether one is Aster's.
    const reactions = [...(accessories?.querySelectorAll('[class*="reaction_"]') ?? [])].slice(0, 12).map(reaction => {
      const image = reaction.querySelector("img");
      const alt = image?.getAttribute("alt") || "";
      const count = Number(/\d+/.exec(reaction.querySelector('[class*="reactionCount"]')?.textContent || reaction.textContent || "")?.[0] || 0);
      return { emoji: alt.slice(0, 40), image: /^https:\/\/(?:cdn\.discordapp\.com|media\.discordapp\.net)\/emojis\//.test(image?.getAttribute("src") || "") ? image.getAttribute("src") : undefined,
        count, me: /reactionMe|selected/.test(reaction.className) || reaction.querySelector('[aria-pressed="true"]') != null || undefined };
    }).filter(reaction => reaction.emoji && reaction.count);
    // The message this one answers.
    const context = document.getElementById("message-reply-context-" + id);
    const reply = context ? { author: (context.querySelector('[class*="username"]')?.textContent || "").trim().replace(/^@/, "").slice(0, 100),
      text: (context.querySelector('[class*="repliedTextContent"], [class*="repliedTextPreview"]')?.textContent || "").trim().slice(0, 200) } : undefined;
    // Link previews and files.
    const embeds = [...(accessories?.querySelectorAll('article[class*="embed"]') ?? [])].slice(0, 2).map(embed => {
      const link = embed.querySelector('a[href^="https://"]');
      const thumb = embed.querySelector('img[src]')?.getAttribute("src") || "";
      return { title: (embed.querySelector('[class*="embedTitle"]')?.textContent || "").trim().slice(0, 200) || undefined,
        description: (embed.querySelector('[class*="embedDescription"]')?.textContent || "").trim().slice(0, 300) || undefined,
        provider: (embed.querySelector('[class*="embedProvider"], [class*="embedAuthorName"]')?.textContent || "").trim().slice(0, 80) || undefined,
        url: link?.getAttribute("href") || undefined,
        image: /^https:\/\/(?:cdn\.discordapp\.com|media\.discordapp\.net|images-ext-\d\.discordapp\.net)\//.test(thumb) ? thumb : undefined };
    }).filter(embed => embed.title || embed.description);
    const files = [...(accessories?.querySelectorAll('a[href^="https://cdn.discordapp.com/attachments/"]') ?? [])]
      .filter(link => !link.querySelector("img")).slice(0, 3)
      .map(link => ({ name: ((link.textContent || "").trim() || link.getAttribute("href").split("/").pop().split("?")[0]).slice(0, 120), url: link.getAttribute("href") }));
    if (text || images.length || embeds.length || files.length) {
      seen.add(id);
      messages.push({ id, author: system ? "" : author?.textContent?.trim().slice(0, 100) || writers.get(message) || "", text, system: system || undefined, highlight, wave: wave || undefined, mine: Boolean(self && owners.get(message) === self),
        avatar: avatars.get(message), time, images: images.length ? images : undefined, reactions: reactions.length ? reactions : undefined,
        reply, embeds: embeds.length ? embeds : undefined, files: files.length ? files : undefined });
      remaining -= text.length;
    }
    if (remaining <= 0) break;
  }
  // "Someone is typing…", as Discord writes it under the composer.
  const typing = (main.querySelector('[class*="typing_"] [class*="text"], [class*="typingDots"] + span, [class*="typing_"]')?.textContent || "").replace(/\s+/g, " ").trim().slice(0, 140);
  const replying = (main.querySelector('[class*="replyBar"] [class*="text"], [class*="replyBar"]')?.textContent || "").trim().slice(0, 140);
  return { messages: messages.reverse(), canSend: Boolean(composer && !composer.textContent.trim()), canCall: !guild && Boolean(call),
    typing: typing || undefined, replying: replying || undefined };
})
