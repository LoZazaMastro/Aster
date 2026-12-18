import { flushSync } from "react-dom";

let pending: ViewTransition | undefined;
let dialog: HTMLElement | undefined;

/** A dialog portalled into the app (directly, or inside a fade wrapper) is cross-faded on its own while the page stays still. */
function markSettingsDialog() {
  dialog?.removeAttribute("data-settings-transition-dialog");
  dialog = undefined;
  const selected = Array.from(document.querySelectorAll<HTMLElement>(
    '.view.is-active .aster-settings [aria-modal="true"], .app > [data-settings-dialog-surface], .app > .keyflow [aria-modal="true"], .app > div:not(.view) > .keyflow [aria-modal="true"], .app > .folder-picker-dialog, .app > .prompt [aria-modal="true"], .app > .aster-scene > .prompt [aria-modal="true"]',
  )).filter(element => !element.closest("[hidden], [inert]") && element.getClientRects().length > 0).at(-1);
  if (!selected || selected.classList.contains("folder-picker-dialog")) return false;
  dialog = selected.closest<HTMLElement>(".keyflow, .prompt") ?? selected;
  dialog.setAttribute("data-settings-transition-dialog", "");
  return true;
}

/** Snapshot navigation so that the previous screen can fade after its input handlers unmount. */
export function transitionSettings(update: () => void, surface: "page" | "startup-preview" = "page") {
  const root = document.documentElement;
  if (!document.startViewTransition || document.hidden || matchMedia("(prefers-reduced-motion: reduce)").matches ||
      !document.querySelector(".view.is-active .aster-settings") || root.classList.contains("is-theme-sweeping")) {
    update();
    return;
  }
  pending?.skipTransition();
  root.classList.add("is-settings-navigating");
  root.classList.toggle("is-startup-preview-transition", surface === "startup-preview");
  const priorDialog = surface === "page" && markSettingsDialog();
  const priorElement = dialog;
  root.classList.toggle("is-settings-dialog-transition", priorDialog);
  const transition = document.startViewTransition(() => {
    flushSync(update);
    if (surface === "page") {
      const nextDialog = markSettingsDialog();
      root.classList.toggle("is-settings-dialog-transition", priorDialog || nextDialog);
      // Andrea, 11 Dec (E61): a dialog changing page (RetroArch › Core settings › a console) faded out while the
      // next one faded in: halfway both were see-through and Settings' main page showed. The old one now stays
      // opaque underneath and the new one fades in over it.
      root.classList.toggle("is-settings-dialog-swap", priorDialog && nextDialog && dialog === priorElement);
    }
  });
  pending = transition;
  void transition.ready.catch(() => {});
  const finish = () => {
    if (pending !== transition) return;
    pending = undefined;
    dialog?.removeAttribute("data-settings-transition-dialog");
    dialog = undefined;
    root.classList.remove("is-settings-navigating", "is-startup-preview-transition", "is-settings-dialog-transition", "is-settings-dialog-swap");
  };
  void transition.finished.then(finish, finish);
}
