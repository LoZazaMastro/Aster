(label) => {
  const install = () => {
    const root = document.documentElement;
    const id = "aster-login-exit-hint";
    if (!root || document.getElementById(id)) return;
    const hint = document.createElement("div");
    hint.id = id;
    hint.inert = true;
    hint.setAttribute("aria-hidden", "true");
    hint.setAttribute("popover", "manual");
    const shadow = hint.attachShadow({ mode: "closed" });
    const style = new CSSStyleSheet();
    style.replaceSync(`
      :host {
        all: initial;
        position: fixed !important;
        inset: auto max(30px, 3.75vw) max(25px, 3.3vh) auto !important;
        display: block;
        margin: 0 !important;
        padding: 0 !important;
        border: 0 !important;
        background: none !important;
        pointer-events: none !important;
        z-index: 2147483647;
      }
      :host::backdrop { background: none; pointer-events: none; }
      .hint {
        display: flex;
        align-items: center;
        gap: .45em;
        padding: .18em;
        white-space: nowrap;
        color: #fff;
        font: 600 clamp(14px, 1.15vw, 21px)/1.25 "Segoe UI", sans-serif;
        text-shadow: 0 1px 3px #000c, 0 0 2px #000a;
      }
      .glyph {
        display: grid;
        place-items: center;
        min-width: 1.8em;
        height: 1.8em;
        padding-inline: .35em;
        box-sizing: border-box;
        border: .12em solid currentColor;
        border-radius: .32em;
        font-size: .73em;
        font-weight: 700;
        filter: drop-shadow(0 1px 2px #000c);
      }
      .pad { color: #ff7774; border-radius: 50%; }
    `);
    shadow.adoptedStyleSheets = [style];
    const row = document.createElement("div");
    row.className = "hint";
    const glyphs = [["Esc", "glyph"], ["B", "glyph pad"], [label, "label"]];
    for (const [text, className] of glyphs) {
      const item = document.createElement("span");
      item.className = className;
      item.textContent = text;
      row.append(item);
    }
    shadow.append(row);
    root.append(hint);
    if (typeof hint.showPopover === "function") {
      try { hint.showPopover(); }
      catch { hint.removeAttribute("popover"); }
    } else hint.removeAttribute("popover");
  };
  if (document.readyState === "loading") addEventListener("DOMContentLoaded", install, { once: true });
  else install();
}
