import { useLayoutEffect, type RefObject } from "react";
import { isTauri } from "./api";
import { invoke } from "./asterApi";
import { Layer, mainInputReady, topPriority } from "./input";

const INITIAL_RETRY_MS = 250;
const MAX_RETRY_MS = 1000;
let reporting: Promise<boolean> | undefined;
let reported = false;

function usableSurface(root: HTMLDivElement | null, route: string | number) {
  if (!root?.isConnected || root.inert || !mainInputReady()) return null;
  const setup = typeof route === "number";
  const [selector, priority] = route === "boot-error" ? [".startup-welcome-message[role=alert]:has(button)", Layer.update]
    : route === "boot-update-offer" ? [".update-offer:has(button)", Layer.modal]
    : setup ? [":scope > .setup:not([inert])", Layer.setup]
    : [":scope > .aster-scene:not([inert]) > .view.is-active", Layer.view];
  const surface = root.querySelector<HTMLElement>(selector);
  const activeLayer = topPriority();
  if (!surface?.firstElementChild || activeLayer < priority ||
    (activeLayer === Layer.update && root.querySelector(".update-screen:not([inert])"))) return null;
  const style = window.getComputedStyle(surface);
  const { width, height } = surface.getBoundingClientRect();
  return style.visibility === "visible" && Number(style.opacity) > 0 && width > 0 && height > 0 ? surface : null;
}

function afterPaint(delay: number, signal: AbortSignal) {
  return new Promise<boolean>((resolve) => {
    if (signal.aborted) { resolve(false); return; }
    let timer = 0;
    let frame = 0;
    const abort = () => {
      window.clearTimeout(timer);
      window.cancelAnimationFrame(frame);
      resolve(false);
    };
    const paint = () => {
      frame = window.requestAnimationFrame(() => {
        frame = window.requestAnimationFrame(() => {
          signal.removeEventListener("abort", abort);
          resolve(true);
        });
      });
    };
    signal.addEventListener("abort", abort, { once: true });
    if (delay) timer = window.setTimeout(paint, delay);
    else paint();
  });
}

async function checkBoot(root: RefObject<HTMLDivElement | null>, route: string | number, signal: AbortSignal) {
  const canCheck = () => !signal.aborted && document.visibilityState === "visible";
  let delay = 0;
  while (canCheck()) {
    if (!await afterPaint(delay, signal) || !canCheck()) return false;
    delay = delay === 0 ? INITIAL_RETRY_MS : Math.min(MAX_RETRY_MS, delay * 2);
    const surface = usableSurface(root.current, route);
    if (!surface) continue;
    const pending = await invoke<boolean>("aster_shell_bootstrap").catch(() => undefined);
    if (pending === false) return true;
    if (!canCheck()) return false;
    if (!pending || usableSurface(root.current, route) !== surface) continue;
    if (reported || await (reporting ??= invoke<boolean>("aster_shell_boot_usable")
      .then((accepted) => { reported = accepted; return accepted; }, () => false)
      .finally(() => { reporting = undefined; }))) return true;
  }
  return false;
}

export function useShellBootUsable(root: RefObject<HTMLDivElement | null>, route: string | number | null) {
  useLayoutEffect(() => {
    if (route === null || !isTauri || reported ||
      (window as Window & { __ASTER_SHELL_BOOTSTRAP__?: boolean }).__ASTER_SHELL_BOOTSTRAP__ !== true) return;
    const observer = new AbortController();
    let checking: AbortController | undefined;
    const stop = () => {
      observer.abort();
      checking?.abort();
    };
    const check = () => {
      if (document.visibilityState !== "visible") {
        checking?.abort();
        checking = undefined;
      } else if (!checking) {
        const run = new AbortController();
        checking = run;
        void checkBoot(root, route, run.signal).then((done) => {
          if (checking !== run) return;
          if (done) stop();
          else checking = undefined;
        });
      }
    };
    document.addEventListener("visibilitychange", check, { signal: observer.signal });
    check();
    return stop;
  }, [root, route]);
}
