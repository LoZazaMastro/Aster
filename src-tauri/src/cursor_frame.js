// Aster's pointer in every document its WebViews load from outside the app: provider sign-in
// pages, account panels and embedded players (main window iframes). Same design and rule as
// styles.css / index.html; Aster's own documents already carry it and are skipped. A constructed
// sheet applies before the page parses and is not blocked by a page's style-src policy; a
// <style> element backs it up if the page replaces document.adoptedStyleSheets.
(() => {
  const app = new Set(["http://tauri.localhost", "https://tauri.localhost", "tauri://localhost", "http://localhost:1420"]);
  if (app.has(location.origin)) return;
  const pointer = `url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='32' height='32' viewBox='0 0 32 32'%3E%3Cdefs%3E%3Cfilter id='shadow' filterUnits='userSpaceOnUse' x='0' y='0' width='32' height='32' color-interpolation-filters='sRGB'%3E%3CfeDropShadow dx='.35' dy='.7' stdDeviation='1.25' flood-color='%23245be7' flood-opacity='.55'/%3E%3C/filter%3E%3C/defs%3E%3Ccircle cx='16' cy='16' r='3.125' fill='%23000' stroke='%23fff' stroke-width='.75' filter='url(%23shadow)'/%3E%3C/svg%3E") 16 16, auto`;
  // Players that hide the pointer while idle (YouTube's .ytp-autohide and similar) keep doing so.
  const idle = `:is(.ytp-autohide, [class*="autohide"], [class*="cursor-hide"], [class*="hide-cursor"], [class*="cursor-none"], [class*="no-cursor"])`;
  const css = `html, html *:not(${idle}, ${idle} *) { cursor: ${pointer} !important; }`;
  let sheet = null;
  try { sheet = new CSSStyleSheet(); sheet.replaceSync(css); } catch { sheet = null; }
  const adopt = () => {
    if (sheet && !document.adoptedStyleSheets.includes(sheet)) document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
  };
  const element = () => {
    const root = document.head || document.documentElement;
    if (!root || document.getElementById("aster-cursor")) return;
    const style = document.createElement("style");
    style.id = "aster-cursor";
    style.textContent = css;
    root.append(style);
  };
  const apply = () => { try { adopt(); } catch {} try { element(); } catch {} };
  try { adopt(); } catch {}
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", apply, { once: true }); else apply();
  addEventListener("load", apply, { once: true });
})();
