// Aster, © 2026 LoZazaMastro. GPL-3.0-or-later with the terms in NOTICE.md: keep this line.
import { finalAccent } from "./accentFade";
import { useSyncExternalStore } from "react";
import { flushSync } from "react-dom";
import { invoke, restoreGuide, trackGuidePresentation } from "./asterApi";
import { t } from "./i18n";
import { bindPanelInput } from "./input";
import { markControlCenterStep } from "./controlCenterTrace";
import { toast, useStore } from "./store";

type PanelWindow = { ticket: number; child: Window; target: HTMLElement; detach: () => void; dispose: () => void };
type PanelExit = { restore: boolean; action?: () => void; showMain: boolean };
let panel: PanelWindow | undefined;
// The store closes the menu at the start of its fade. Its contents still own
// input until unmount, and a detached window until its input router unbinds.
const surfaces = new Set<symbol>();
const observers = new Set<() => void>();
function observeSurfaces(update: () => void) {
  observers.add(update);
  return () => { observers.delete(update); };
}
export function trackControlCenterSurface() {
  const token = Symbol();
  surfaces.add(token);
  if (surfaces.size === 1) observers.forEach(update => update());
  return () => {
    if (surfaces.delete(token) && !surfaces.size) observers.forEach(update => update());
  };
}
export function useControlCenterPresent() {
  return useSyncExternalStore(observeSurfaces, () => panel !== undefined || surfaces.size > 0);
}
let exit: PanelExit | undefined;
let deadline: number | undefined;
// The panel whose close is being completed. A new panel may open while an older one is still
// handing the game back: that older close must never hold the new panel's own close.
let finishing: PanelWindow | undefined;
const closingCurrent = () => finishing !== undefined && finishing === panel;
let presenting: HTMLElement | undefined;
// WebView2 converts physical bounds to integer DIPs and then to integer CSS pixels
// under page zoom. Each rounding step can differ by up to 1 px in its own unit
// (< dpiScale + scale physical px): <= 2 * scale when the page is magnified, and
// up to 4 px at 300 % when it is reduced over a game that lowered the resolution.
export function controlCenterViewportFits(
  viewport: { innerWidth: number; innerHeight: number; devicePixelRatio?: number },
  layout: { width: number; height: number },
) {
  const scale = viewport.devicePixelRatio || 1;
  if (!(scale > 0 && viewport.innerWidth > 0 && viewport.innerHeight > 0 && layout.width > 0 && layout.height > 0)) {
    return false;
  }
  const tolerance = Math.max(4, scale * 2);
  return Math.abs(viewport.innerWidth * scale - layout.width) <= tolerance
    && Math.abs(viewport.innerHeight * scale - layout.height) <= tolerance;
}
// An exclusive title can give the monitor back at a different resolution and DPI.
// Keep the content unmounted until the *child* has laid out the final viewport.
export async function controlCenterPresented(target: HTMLElement, layout: boolean | {
  width: number; height: number; opaque: boolean;
}) {
  const opening = panel;
  if (!opening || opening.target !== target || presenting !== target) return;
  const child = opening.child;
  markControlCenterStep("native-ready");
  if (typeof layout !== "boolean") {
    target.toggleAttribute("data-opaque", layout.opaque);
    const until = performance.now() + 1200;
    // Rendering of the parent webview is throttled behind the popup. Use the child's
    // animation clock, bounded in case focus moves away before its first frame.
    const fitted = await new Promise<boolean>(resolve => {
      let frame = 0;
      const finish = (ok = false) => { window.clearTimeout(timeout); if (!child.closed) child.cancelAnimationFrame(frame); resolve(ok); };
      const timeout = window.setTimeout(finish, 1250);
      const ready = () => {
        if (panel !== opening || child.closed || performance.now() >= until) return finish();
        if (controlCenterViewportFits(child, layout)) return finish(true);
        frame = child.requestAnimationFrame(ready);
      };
      frame = child.requestAnimationFrame(ready);
    });
    // Never reveal a partial screen, even if the driver never reports the new bounds.
    if (!fitted && panel === opening && !child.closed) {
      presenting = undefined;
      requestControlCenterWindowClose(true);
      completeControlCenterWindowClose();
      return;
    }
  }
  if (panel !== opening || presenting !== target) return;
  presenting = undefined;
  if (child.closed) { clearControlCenterWindow(); closePanelOverlay(); return; }
  markControlCenterStep("fitted");
  delete target.dataset.preparing;
  target.dispatchEvent(new Event("aster-panel-ready"));
}

// Zustand notifies subscribers synchronously. An explicit exit already owns the
// native restore, even when B is immediately followed by a fresh Win press.
let handledExit = false;
export function handlingPanelExit() { return handledExit; }

// A second Home during the slide out reverses it in the same live popup.
// Never let an old, closing child leave a menu mounted inside the main page.
export function reversePanelExit() {
  if (closingCurrent()) return true;
  if (!exit || !panel) return false;
  if (exit.restore && !exit.action && !exit.showMain && !panel.child.closed) {
    window.clearTimeout(deadline);
    exit = undefined;
    useStore.setState({ overlay: "menu" });
  }
  return true;
}
export function closePanelOverlay(backgroundYoutube = false) {
  if (useStore.getState().overlay !== "menu") return;
  handledExit = true;
  try {
    useStore.setState(state => ({
      overlay: null,
      ...(backgroundYoutube && state.youtubeSiteOpen ? { youtubeSiteBackground: true } : {}),
    }));
  } finally { handledExit = false; }
}

export async function makeControlCenterWindow(ticket: number, onClosed: () => void, promoting: () => boolean) {
  if (!await invoke<boolean>("guide_detached_requested", { requestId: ticket }).catch(() => false)) { markControlCenterStep("detached-refused"); return; }
  const url = new URL("/control-center-window.html", window.location.href);
  url.searchParams.set("ticket", String(ticket));
  const child = window.open(url.href, "_blank", "popup");
  markControlCenterStep(child ? "popup-opened" : "popup-denied");
  if (!child) return;

  const readyBy = Date.now() + 1800;
  let target: HTMLElement | null = null;
  while (!child.closed && Date.now() < readyBy) {
    try { target = child.document.getElementById("aster-control-center-root"); }
    catch { break; }
    if (target) break;
    await new Promise(resolve => setTimeout(resolve, 30));
  }
  if (!target || child.closed) { markControlCenterStep("popup-root-missing"); child.close(); return; }
  markControlCenterStep("popup-root");
  const page = target.ownerDocument;
  const shell = document.documentElement;
  page.documentElement.lang = shell.lang;
  page.documentElement.setAttribute("style", shell.getAttribute("style") ?? "");
  // The style is copied once: a colour halfway through its fade would stay for as long as the panel is open.
  const accent = finalAccent();
  if (accent) page.documentElement.style.setProperty("--accent", accent);
  const app = document.querySelector<HTMLElement>(".app");
  // Aster is idle and without focus behind the game, this window is not. The mark is the one surfaceMarks.ts writes
  // in Aster's own window: the hints here are read over the Control Center, not over the Home's art.
  target.className = (app?.className ?? "app").replace(/\bis-(?:idle|ambient)\b/g, "");
  target.dataset.shows = "cc-fullscreen";
  target.setAttribute("style", app?.getAttribute("style") ?? "");
  const sheets = [...document.querySelectorAll("link[rel=stylesheet], style")].map(sheet => {
    const copy = page.importNode(sheet, true);
    if (sheet.tagName !== "LINK") { page.head.append(copy); return Promise.resolve(); }
    (copy as HTMLLinkElement).href = (sheet as HTMLLinkElement).href;
    return new Promise<void>(resolve => {
      copy.addEventListener("load", () => resolve(), { once: true });
      copy.addEventListener("error", () => resolve(), { once: true });
      page.head.append(copy);
    });
  });
  await Promise.race([Promise.all(sheets), new Promise(resolve => setTimeout(resolve, 350))]);
  markControlCenterStep("popup-styles");
  if (child.closed) return;
  const unbind = bindPanelInput(child, ticket);
  trackGuidePresentation(ticket);
  target.dataset.preparing = "";
  presenting = target;
  const onPageHide = () => {
    // A native refusal destroys the popup before the IPC returns. Keep the menu for the fallback.
    if (panel?.child !== child || closingCurrent() || presenting === target) return;
    // The native host can finish its handoff before the IPC returns. Keep
    // the menu owned by the dashboard while detaching this specific portal.
    const transferring = promoting();
    clearControlCenterWindow();
    if (!transferring && useStore.getState().overlay === "menu") useStore.setState({ overlay: null });
  };
  child.addEventListener("pagehide", onPageHide);
  let attached = true;
  const detach = () => {
    if (!attached) return;
    attached = false;
    onClosed();
  };
  panel = { ticket, child, target, detach, dispose() {
    if (!child.closed) child.removeEventListener("pagehide", onPageHide);
    unbind();
    detach();
    if (!child.closed) child.close();
  } };
  observers.forEach(update => update());
  return target;
}

export function controlCenterWindowTarget() {
  return panel?.target;
}

export function ownsControlCenterWindow(ticket: number) {
  return panel?.ticket === ticket;
}

export function clearControlCenterWindow(ticket?: number) {
  if (ticket != null && panel?.ticket !== ticket) return;
  window.clearTimeout(deadline);
  exit = undefined;
  presenting = undefined;
  const previous = panel;
  panel = undefined;
  previous?.dispose();
  if (previous) observers.forEach(update => update());
}

export function requestControlCenterWindowClose(restore: boolean, action?: () => void, showMain = false) {
  if (!panel) return false;
  if (exit || closingCurrent()) return true;
  exit = { restore, action, showMain };
  deadline = window.setTimeout(completeControlCenterWindowClose, 600);
  useStore.setState(state => ({
    ...(state.overlay === "menu" ? { overlay: null } : {}),
    ...(action && state.youtubeSiteOpen ? { youtubeSiteBackground: true } : {}),
  }));
  return true;
}

export function completeControlCenterWindowClose() {
  if (!panel || !exit || closingCurrent()) return;
  const closing = panel;
  const request = exit;
  finishing = closing;
  exit = undefined;
  window.clearTimeout(deadline);
  void (async () => {
    try {
      // The native restore destroys the child immediately. Unmount both portals
      // while the document and its animation timeline are still available.
      // Exit completion may be called from the middle of a React commit.
      await Promise.resolve();
      if (panel !== closing) return;
      flushSync(() => {
        closing.detach();
        if (request.showMain) request.action?.();
      });
      const showMain = request.showMain && !request.restore;
      if (!await restoreGuide(request.restore, closing.ticket, showMain).catch(() => false)) {
        if (panel !== closing) return;
        if (request.restore) toast(t("Could not return to the game"), "warn");
        await restoreGuide(false, closing.ticket, request.showMain).catch(() => false);
      }
      if (panel !== closing) return;
    } finally {
      if (panel === closing) clearControlCenterWindow();
      if (finishing === closing) finishing = undefined;
    }
    if (!request.showMain) request.action?.();
  })();
}
