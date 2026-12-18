(crop => {
  if (location.origin !== "https://discord.com" && location.origin !== "https://www.discord.com") return "pending";

  // Read only a first-party layout marker. Session data stays in Discord's WebView.
  if (location.pathname.startsWith("/channels/")) {
    return document.querySelector('[data-list-id="guildsnav"], [data-list-item-id^="guildsnav___"]') ? "workspace" : "pending";
  }
  if (!crop || (location.pathname !== "/login" && location.pathname !== "/login/")) return "pending";

  // Keep the QR in the official Discord page and its own WebView profile.
  const qr = document.querySelector('[role="img"][class*="qrCodeContainer"]');
  if (!qr?.querySelector('svg path')) return "pending";
  for (let parent = qr.parentElement; parent && parent !== document.body; parent = parent.parentElement) {
    if (!parent.hasAttribute("data-aster-discord-path")) {
      parent.setAttribute("data-aster-discord-path", getComputedStyle(parent).display === "none" ? "block" : "");
    }
  }
  qr.setAttribute("data-aster-discord-code", "");
  if (!document.getElementById("aster-discord-qr-view")) {
    const style = document.createElement("style");
    style.id = "aster-discord-qr-view";
    style.textContent = `
      html, body { overflow: hidden !important; background: #fff !important; }
      body * { visibility: hidden !important; }
      [data-aster-discord-path] {
        position: static !important; transform: none !important; translate: none !important;
        filter: none !important; backdrop-filter: none !important; contain: none !important;
        will-change: auto !important; overflow: visible !important;
        clip-path: none !important; opacity: 1 !important;
      }
      [data-aster-discord-path="block"] { display: block !important; }
      [data-aster-discord-code] {
        position: fixed !important; top: 50% !important; left: 50% !important;
        margin: 0 !important; translate: -50% -50% !important;
        width: 176px !important; height: 176px !important;
      }
      [data-aster-discord-code], [data-aster-discord-code] * { visibility: visible !important; }
    `;
    (document.head ?? document.documentElement).append(style);
  }
  const bounds = qr.getBoundingClientRect();
  return bounds.width > 0 && bounds.height > 0 && bounds.left >= -1 && bounds.top >= -1 ? "qr" : "pending";
})
