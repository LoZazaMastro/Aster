/*
 * What the page is showing, written on its outer elements as `data-shows` for the stylesheets.
 *
 * A selector such as `.app:has(.window-dashboard)` makes the engine work the whole page out again every time
 * anything is added anywhere in it: in the library that was each new row of covers, 4-8 ms a time. So conditions
 * on the page's outer elements never use `:has()`: they are listed here, looked up when the page changes
 * and read back as `.app[data-shows~="window-dashboard"]`. Repeating the attribute, or adding `:not(#shown)`,
 * keeps the weight the condition had among the other rules. `:has()` stays fine on small, inner elements.
 */
const MARKS: Record<string, [name: string, selector: string][]> = {
  ".app": [
    ["ach", ".ach"],
    ["apps-scene-has-art", ".apps-scene.has-art"],
    ["aster-display-confirm", ".aster-display-confirm"],
    ["aster-inline-keyboard", ".aster-inline-keyboard"],
    ["aster-modal", ".aster-modal"],
    ["aster-search-keyboard", ".aster-search-keyboard"],
    ["aster-streaming-player-is-expanded", ".aster-streaming-player.is-expanded"],
    ["aster-streaming-player-is-expanded-cinema-player-status", ".aster-streaming-player.is-expanded .cinema-player-status"],
    ["aster-text-prompt", ".aster-text-prompt"],
    ["cc-fullscreen", ".cc-fullscreen"],
    ["cinema-player-status-is-file", ".cinema-player-status.is-file"],
    ["details-data-fullscreen-overlay", ".details[data-fullscreen-overlay]"],
    ["details-prompt", ".details .prompt"],
    ["emulation-first-rom-guide", ".emulation-first-rom-guide"],
    ["emulation-graphics-settings-data-emulation-graphics-scope-game", '.emulation-graphics-settings[data-emulation-graphics-scope="game"]'],
    ["emulator-profiles-is-onboarding", ".emulator-profiles.is-onboarding"],
    ["game-menu-overlay", ".game-menu-overlay"],
    ["game-workspace", ".game-workspace"],
    ["gaming-splash-role-dialog", '.gaming-splash[role="dialog"]'],
    ["keyflow", ".keyflow"],
    ["launch-onda", ".launch-onda"],
    ["launch-with-flight", ".launch-with-flight"],
    ["np-stage", ".np-stage"],
    ["prompt", ".prompt"],
    ["search", ".search"],
    ["setup-emulation", ".setup-emulation"],
    ["setup-setup-preview-dark", ".setup.setup-preview-dark"],
    ["setup-setup-preview-light", ".setup.setup-preview-light"],
    ["top-amazon-signin", ":scope > .amazon-signin"],
    ["top-artpick-products", ":scope > .artpick-products"],
    ["top-aster-scene-view-is-active-cinema-hero-backdrop-data-shown", ":scope > .aster-scene > .view.is-active .cinema-hero-backdrop[data-shown]"],
    ["top-aster-scene-view-is-active-music-bp-collection-backdrop", ":scope > .aster-scene > .view.is-active .music-bp-collection-backdrop"],
    ["top-aster-scene-view-is-active-music-home-hero-backdrop-data-shown", ":scope > .aster-scene > .view.is-active .music-home-hero-backdrop[data-shown]"],
    ["top-cc-fullscreen-data-covers-background", ":scope > .cc-fullscreen[data-covers-background]"],
    ["top-cinema-player", ":scope > .cinema-player"],
    ["top-cinema-player-data-controls-hidden", ":scope > .cinema-player[data-controls-hidden]"],
    ["top-hintbar", ":scope > .hintbar"],
    ["top-launch-fade", ":scope > .launch-fade"],
    ["top-news-reader", ":scope > .news-reader"],
    ["top-steam-license-open", ":scope > .steam-license:not([hidden])"],
    ["view-is-active-emulation-graphics-settings", ".view.is-active .emulation-graphics-settings"],
    ["window-dashboard", ".window-dashboard"],
    ["window-dashboard-data-entering", ".window-dashboard[data-entering]"],
    ["window-dashboard-data-picking", ".window-dashboard[data-picking]"],
  ],
  ".view": [
    ["top-cinema-hero-backdrop", ":scope > .cinema-hero-backdrop"],
    ["top-news-tab-view-cc-news-tile-data-lean-glow", ":scope > .news-tab-view .cc-news-tile[data-lean-glow]"],
  ],
  "body": [
    ["data-review-artwork-picker", "[data-review-artwork-picker]"],
    ["setup-backup-panel", ".setup-backup-panel"],
  ],
  "html": [
    ["launch-fade", "#root > .app > .launch-fade"],
    ["launch-fade-steam-dialog-shade", ".launch-fade > .steam-dialog-shade"],
  ],
  "#root": [
    ["top-app-launch-fade", ":scope > .app > .launch-fade"],
    ["top-data-hide-launch-pointer", ":scope > [data-hide-launch-pointer]"],
  ],
  ".library": [
    ["top-library-viewport", ":scope > .library-viewport"],
  ],
  ".library-viewport": [
    ["library-windowed-scroll-has-before", ".library-windowed-scroll.has-before"],
  ],
};

function look() {
  for (const [host, marks] of Object.entries(MARKS)) {
    for (const element of document.querySelectorAll(host)) {
      const shown = marks.filter(([, selector]) => element.querySelector(selector)).map(([name]) => name).join(" ");
      if ((element.getAttribute("data-shows") ?? "") === shown) continue;
      if (shown) element.setAttribute("data-shows", shown);
      else element.removeAttribute("data-shows");
    }
  }
}

// Covers come and go by the row while the library scrolls, and nothing listed here is ever among them.
const inGrid = (node: Node) => (node instanceof Element ? node : node.parentElement)?.closest(".library-windowed-grid") != null;

/** Keeps the marks right from now on. They change before the next frame is drawn, with the page itself. */
export function watchSurfaces() {
  new MutationObserver((changes) => {
    if (changes.some((change) => !inGrid(change.target))) look();
  }).observe(document.documentElement, {
    childList: true, subtree: true,
    attributeFilter: ["class", "hidden", "role", "data-controls-hidden", "data-covers-background", "data-emulation-graphics-scope", "data-entering", "data-fullscreen-overlay", "data-hide-launch-pointer", "data-lean-glow", "data-picking", "data-review-artwork-picker", "data-shown"],
  });
  look();
}
