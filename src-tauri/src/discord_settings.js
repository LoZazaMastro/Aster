(action => {
  // Discord's user settings, worked from Aster. The page is opened in the hidden Discord WebView and its
  // own controls are read and pressed, so what Aster shows is what Discord has. Each call does one step;
  // "pending" asks Aster to call again once Discord has drawn what was opened.
  if (!["https://discord.com", "https://www.discord.com"].includes(location.origin) || !location.pathname.startsWith("/channels/")) return null;
  const [, verb, ...rest] = action.split(":");
  const visible = element => element && element.getClientRects().length > 0;
  const layer = () => document.querySelector('[class*="standardSidebarView"]');
  const text = element => (element?.textContent || "").replace(/\s+/g, " ").trim();
  const sections = {
    account: /^(my account|il mio account|mon compte|mein account|mein konto|mi cuenta|моя учётная запись|моя учетная запись)$/i,
    profiles: /^(profiles|profili|profils|profile|perfiles|профили)$/i,
    privacy: /^(privacy & safety|data & privacy|content & social|privacy e sicurezza|dati e privacy|contenuti e social|confidentialité & sécurité|données & confidentialité|privatsphäre & sicherheit|daten & privatsphäre|privacidad y seguridad|datos y privacidad|конфиденциальность и безопасность|данные и конфиденциальность)$/i,
    voice: /^(voice & video|voce e video|voix & vidéo|sprache & video|voz y vídeo|voz y video|голос и видео)$/i,
    notifications: /^(notifications|notifiche|benachrichtigungen|notificaciones|уведомления)$/i,
    appearance: /^(appearance|aspetto|apparence|darstellung|apariencia|внешний вид)$/i,
    text: /^(chat|text & images|testo e immagini|texte et images|text & bilder|texto e imágenes|текст и изображения)$/i,
    accessibility: /^(accessibility|accessibilità|accessibilité|barrierefreiheit|accesibilidad|специальные возможности)$/i,
    language: /^(language|lingua|langue|sprache|idioma|язык)$/i,
    activity: /^(activity privacy|activity settings|privacy delle attività|attività|confidentialité de l’activité|aktivitätsprivatsphäre|privacidad de actividad|конфиденциальность действий)$/i,
    keybinds: /^(keybinds|tasti di scelta rapida|raccourcis clavier|tastenbelegungen|combinaciones de teclas|горячие клавиши)$/i,
    advanced: /^(advanced|avanzate|avancés|erweitert|avanzado|расширенные)$/i
  };
  // The words Discord's own code uses for a section, in the ids around its entry: the same in every language.
  const keys = {
    account: /my.?account/i, profiles: /profile/i, privacy: /privacy.?(?:&|and)?.?safety|data.?(?:&|and)?.?privacy|content.?(?:&|and)?.?social/i,
    voice: /voice.?(?:&|and)?.?video/i, notifications: /notifications/i, appearance: /appearance/i, text: /text.?(?:&|and)?.?images|\bchat\b/i,
    accessibility: /accessibility/i, language: /language|locale/i, activity: /activity.?(?:privacy|settings|status)/i, keybinds: /keybinds/i,
    advanced: /advanced/i, logout: /log.?out/i };
  const codeOf = tab => [tab, ...tab.querySelectorAll("*")].flatMap(el => [...el.attributes])
    .filter(({ name }) => name === "id" || name === "aria-controls" || name.startsWith("data-")).map(({ value }) => value).join(" ");
  const sectionOf = tab => tab && (Object.keys(sections).find(key => sections[key].test(text(tab)))
    ?? Object.keys(sections).find(key => keys[key].test(codeOf(tab))));
  // The account panel's last button opens the settings, whatever its label says.
  const settingsCog = () => {
    const buttons = [...document.querySelectorAll('[class*="panels_"] button[aria-label], [class*="panels_"] [role="button"][aria-label]')];
    return buttons.find(el => /^(user settings|impostazioni utente|paramètres utilisateur|benutzereinstellungen|ajustes de usuario|configuración de usuario|настройки пользователя)$/i.test(el.getAttribute("aria-label").trim()))
      || buttons.filter(el => visible(el) && !el.closest('[class*="connection_"]') && el.getAttribute("role") !== "switch").pop();
  };
  const tabs = () => [...(layer()?.querySelectorAll('[role="tab"], [class*="side_"] [class*="item_"]') || [])].filter(visible);
  const selectedTab = () => tabs().find(tab => tab.getAttribute("aria-selected") === "true" || /selected/.test(tab.className));
  const content = () => layer()?.querySelector('[class*="contentColumn"], [class*="contentRegion"] [class*="content"], [role="tabpanel"]') || layer();
  const escape = () => document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", code: "Escape", keyCode: 27, which: 27, bubbles: true }));

  if (verb === "close") {
    if (!layer()) return true;
    const close = [...layer().querySelectorAll('[aria-label],[role="button"]')].find(el => /^(close|chiudi|fermer|schließen|cerrar|закрыть)$/i.test((el.getAttribute("aria-label") || text(el)).trim()));
    if (close) close.click(); else escape();
    return "pending";
  }
  // Log out: the last entry of the settings list, then Discord's confirmation.
  if (verb === "logout") {
    const confirm = [...document.querySelectorAll('[role="dialog"] button[type="submit"]')].find(visible);
    if (confirm) { confirm.click(); return true; }
    if (!layer()) {
      const cog = settingsCog();
      if (!cog) return false;
      cog.click();
      return "pending";
    }
    const entries = [...layer().querySelectorAll('[role="tab"], [class*="item_"]')];
    const out = entries.find(el => /^(log out|esci|disconnetti|se déconnecter|abmelden|cerrar sesión|выйти)$/i.test(text(el)))
      || entries.find(el => keys.logout.test(codeOf(el)));
    if (!out) return false;
    out.click();
    return "pending";
  }
  if (verb === "open") {
    if (!sections[rest[0]]) return false;
    if (!layer()) {
      const cog = settingsCog();
      if (!cog) return false;
      cog.click();
      return "pending";
    }
    const tab = tabs().find(el => sectionOf(el) === rest[0]);
    if (!tab) return false;
    if (selectedTab() === tab) return true;
    tab.click();
    return "pending";
  }
  if (!layer()) return verb === "read" ? null : false;

  // ---- The controls of the open page, named by kind and position ----
  const scope = content();
  const heading = element => {
    for (let node = element, depth = 0; node && node !== scope && depth < 8; node = node.parentElement, depth++) {
      for (let sibling = node.previousElementSibling; sibling; sibling = sibling.previousElementSibling) {
        const found = sibling.matches('h1,h2,h3,h4,h5,[class*="title"],[class*="Title"]') ? sibling : sibling.querySelector('h1,h2,h3,h4,h5');
        if (found && text(found)) return text(found).slice(0, 120);
      }
    }
    return "";
  };
  const noteOf = element => {
    const box = element.closest('[class*="container"], [class*="formItem"], [class*="section"]');
    return text(box?.querySelector('[class*="note"], [class*="description"]')).slice(0, 300) || undefined;
  };
  const switches = [...scope.querySelectorAll('input[type="checkbox"]')].filter(input => visible(input.closest('[class*="container"]') || input.parentElement));
  const sliders = [...scope.querySelectorAll('[role="slider"]')].filter(visible);
  const selects = [...scope.querySelectorAll('[role="combobox"], [class*="select_"][role="button"], [class*="select_"][aria-haspopup]')]
    .filter(visible).filter((el, index, all) => !all.some((other, at) => at !== index && other.contains(el)));
  const radios = [...scope.querySelectorAll('[role="radiogroup"]')].filter(visible);
  // Fields to write in (Profiles: display name, pronouns, about me). Search boxes are not settings.
  const fields = [...scope.querySelectorAll('input[type="text"], input:not([type]), textarea, [role="textbox"][contenteditable="true"]')]
    .filter(visible).filter(field => !/search|cerca|recherche|suche|buscar|поиск/i.test((field.getAttribute("placeholder") || "") + " " + (field.getAttribute("aria-label") || "")));
  const control = id => {
    const [kind, index] = id.split("-");
    return ({ switch: switches, slider: sliders, select: selects, radio: radios, text: fields })[kind]?.[Number(index)];
  };
  const listbox = () => [...document.querySelectorAll('[role="listbox"]')].filter(visible).pop();

  if (verb === "read") {
    const controls = [];
    switches.forEach((input, index) => {
      const box = input.closest('[class*="container"]') || input.parentElement;
      const label = text(document.querySelector('label[for="' + CSS.escape(input.id) + '"]')) || text(box?.querySelector('label, [class*="title"]')) || heading(input);
      if (label) controls.push({ id: "switch-" + index, kind: "switch", label: label.slice(0, 120), note: noteOf(input), value: input.checked, disabled: input.disabled || undefined });
    });
    sliders.forEach((slider, index) => {
      const min = Number(slider.getAttribute("aria-valuemin") ?? 0), max = Number(slider.getAttribute("aria-valuemax") ?? 100);
      const now = Number(slider.getAttribute("aria-valuenow") ?? 0);
      controls.push({ id: "slider-" + index, kind: "slider", label: (slider.getAttribute("aria-label") || heading(slider)).slice(0, 120), note: noteOf(slider),
        value: max > min ? Math.round(100 * (now - min) / (max - min)) : 0, text: slider.getAttribute("aria-valuetext") || undefined });
    });
    selects.forEach((select, index) => {
      const value = text(select.querySelector('[class*="value"], [class*="selectedValue"]')) || text(select);
      controls.push({ id: "select-" + index, kind: "select", label: (select.getAttribute("aria-label") || heading(select)).slice(0, 120), note: noteOf(select), value: value.slice(0, 120) });
    });
    radios.forEach((group, index) => {
      const options = [...group.querySelectorAll('[role="radio"]')].map(option => ({
        label: (text(option.querySelector('[class*="title"], [class*="text"]')) || text(option)).slice(0, 120), checked: option.getAttribute("aria-checked") === "true" }));
      controls.push({ id: "radio-" + index, kind: "radio", label: (group.getAttribute("aria-label") || heading(group)).slice(0, 120), note: noteOf(group),
        options: options.map(option => option.label), value: options.findIndex(option => option.checked) });
    });
    fields.forEach((field, index) => {
      const label = text(document.querySelector('label[for="' + CSS.escape(field.id || "-") + '"]')) || field.getAttribute("aria-label") || heading(field);
      const value = field.matches("input, textarea") ? field.value : (field.innerText ?? field.textContent ?? "").trim();
      if (label) controls.push({ id: "text-" + index, kind: "text", label: label.slice(0, 120), note: noteOf(field), value: value.slice(0, 190),
        disabled: field.disabled || field.readOnly || undefined });
    });
    // Sort as they appear on the page, and keep the order stable.
    const place = id => control(id)?.getBoundingClientRect().top ?? 0;
    controls.sort((a, b) => place(a.id) - place(b.id));
    const section = sectionOf(selectedTab());
    return { section, title: text(scope.querySelector("h1, h2")).slice(0, 120) || text(selectedTab()), controls: controls.slice(0, 60) };
  }
  const element = control(rest[0]);
  if (!element) return false;
  if (verb === "write") {
    // Write the text, then press Discord's «Save changes» bar when it appears.
    const wanted = rest.slice(1).join(":");
    const now = element.matches("input, textarea") ? element.value : (element.innerText ?? element.textContent ?? "").trim();
    if (now !== wanted) {
      if (element.matches("input, textarea")) {
        const proto = element instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
        Object.getOwnPropertyDescriptor(proto, "value").set.call(element, wanted);
        element.dispatchEvent(new Event("input", { bubbles: true }));
      } else { element.focus(); document.execCommand("selectAll", false); document.execCommand("insertText", false, wanted); }
      return "pending";
    }
    const bar = [...document.querySelectorAll('[class*="noticeRegion"] button, [class*="notice"] button')].filter(visible);
    // The bar holds «Reset» and then «Save changes».
    const save = bar.find(button => /^(save changes|salva modifiche|enregistrer les modifications|änderungen speichern|guardar cambios|сохранить изменения)$/i.test(text(button)))
      || (bar.length === 2 ? bar[1] : undefined);
    if (save) { save.click(); return "pending"; }
    return true;
  }
  const value = Number(rest[1]);
  if (verb === "set") {
    if (rest[0].startsWith("switch-")) {
      if (element.disabled) return false;
      if (element.checked !== (value === 1)) element.click();
      return true;
    }
    if (rest[0].startsWith("radio-")) {
      const option = element.querySelectorAll('[role="radio"]')[value];
      if (!option) return false;
      option.click();
      return true;
    }
    return false;
  }
  if (verb === "slide") {
    // Discord's sliders follow the arrow keys; one press moves one step.
    const min = Number(element.getAttribute("aria-valuemin") ?? 0), max = Number(element.getAttribute("aria-valuemax") ?? 100);
    const span = max - min || 100;
    const now = Number(element.getAttribute("aria-valuenow") ?? 0);
    const target = min + span * value / 100;
    const presses = Math.min(200, Math.round(Math.abs(target - now) / Math.max(span / 100, 1)));
    element.focus();
    for (let i = 0; i < presses; i++) {
      const key = target > now ? "ArrowRight" : "ArrowLeft";
      element.dispatchEvent(new KeyboardEvent("keydown", { key, code: key, keyCode: key === "ArrowRight" ? 39 : 37, bubbles: true }));
    }
    return Math.round(100 * (Number(element.getAttribute("aria-valuenow") ?? now) - min) / span);
  }
  if (verb === "options" || verb === "pick") {
    const list = listbox();
    if (!list) { element.click(); return "pending"; }
    const options = [...list.querySelectorAll('[role="option"]')];
    if (verb === "options") {
      const found = options.map(option => ({ label: text(option).slice(0, 120), selected: option.getAttribute("aria-selected") === "true" }));
      escape();
      return found;
    }
    const option = options[value];
    if (!option) { escape(); return false; }
    option.click();
    return true;
  }
  return false;
})
