import { Channel, invoke } from "@tauri-apps/api/core";
import { create } from "zustand";
import { isTauri } from "./api";
import { errorText, t } from "./i18n";
import { dropAsterUpdateNotice, notify } from "./notifications";
import { openAsterSettings } from "./settingsRoute";

/** The latest GitHub release of Aster, as aster_update.rs reads it. */
export type AsterRelease = { version: string; notes: string; published?: string | null; url: string; size: number; sha256?: string | null };
type Check = { current: string; release: AsterRelease | null };
type Event = { phase: "progress"; share: number } | { phase: "installing" };

export type AsterUpdatePhase = "idle" | "checking" | "current" | "available" | "error" | "installing" | "installed";

type State = {
  phase: AsterUpdatePhase;
  current: string;
  release: AsterRelease | null;
  /** 0..=1 of the whole update: download, then installation. */
  share: number;
  /** The download is over and Windows Installer is at work. */
  installingFiles: boolean;
  /** Windows is asking for permission: nothing moves until the player answers. */
  asking: boolean;
  error: string;
};

export const useAsterUpdate = create<State>(() => ({ phase: "idle", current: "", release: null, share: 0, installingFiles: false, asking: false, error: "" }));
const set = useAsterUpdate.setState;
const get = useAsterUpdate.getState;

/** In the browser, `?asterUpdate` offers a sample release, to see the screens without publishing one. */
const sample = (): Check | null => {
  if (isTauri || !new URLSearchParams(location.search).has("asterUpdate")) return null;
  return { current: "1.1.0", release: { version: "1.1.1", url: "", size: 96_000_000, published: "2026-12-17T10:00:00Z", notes: SAMPLE_NOTES } };
};

let checking: Promise<AsterRelease | null> | null = null;

/** Asks GitHub for the latest release. Leaves an install in progress or finished alone. */
export function checkAsterUpdate(): Promise<AsterRelease | null> {
  const busy = get().phase === "installing" || get().phase === "installed";
  if (busy) return Promise.resolve(get().release);
  checking ??= (async () => {
    set({ phase: "checking", error: "" });
    try {
      const result = sample() ?? (isTauri ? await invoke<Check>("aster_update_check") : { current: "1.1.0", release: null });
      set({ current: result.current, release: result.release, phase: result.release ? "available" : "current" });
      if (!result.release) dropAsterUpdateNotice();
      return result.release;
    } catch (error) {
      set({ phase: "error", error: errorText(error) });
      return null;
    } finally {
      checking = null;
    }
  })();
  return checking;
}

export async function installAsterUpdate() {
  const { release, phase } = get();
  if (!release || phase === "installing" || phase === "installed") return;
  set({ phase: "installing", share: 0, installingFiles: false, asking: false, error: "" });
  try {
    if (!isTauri) {
      // Sample data: the bar runs through both halves so the screen can be looked at.
      for (let step = 1; step <= 40; step++) {
        await new Promise((resolve) => setTimeout(resolve, 90));
        set({ share: step / 40, installingFiles: step > 24 });
      }
    } else {
      const events = new Channel<Event>();
      events.onmessage = (event) => {
        if (event.phase === "installing") set({ installingFiles: true, asking: true });
        else set((state) => ({ share: Math.max(state.share, event.share), asking: false }));
      };
      await invoke("aster_update_install", { release, events });
    }
    set({ phase: "installed", share: 1 });
  } catch (error) {
    set({ phase: "error", error: errorText(error), share: 0, installingFiles: false, asking: false });
  }
}

export async function restartAster() {
  if (!isTauri) return location.reload();
  try {
    await invoke("aster_update_restart");
  } catch (error) {
    set({ error: errorText(error) });
  }
}

/** Opens Settings → System with «Aster updates» on screen. */
export function openAsterUpdates() {
  openAsterSettings("system", "aster-update");
}

/** At startup (Andrea, 17 Dec: «quando c'è l'apertura di Aster»): a newer release is announced with a notice
 *  that opens the popup. */
export async function announceAsterUpdate() {
  const release = await checkAsterUpdate();
  if (!release) return null;
  notify({ key: "Aster {version} is available", vars: { version: release.version } }, "info", "system", false,
    { detail: t("See what’s new and update"), open: "aster-update" });
  return release;
}

const SHOWN_KEY = "aster.update.popupShownFor";

/** Andrea, 22 Dec: the first time a new version is found at startup, its popup opens by itself, besides the
 *  notice. Once per version: later starts leave the notice alone. */
export function firstSightOfUpdate(version: string) {
  try {
    if (localStorage.getItem(SHOWN_KEY) === version) return false;
    localStorage.setItem(SHOWN_KEY, version);
    return true;
  } catch { return false; }
}

const SAMPLE_NOTES = `## New
- **Aster updates** in Settings → System: see what's new and install the next version without leaving the couch.
- News: more sources for Russia, China, Japan and Korea, all with pictures.

## Better
- The language bubble in the first setup grows to the right only, and stays clear of the logo.
- Focus rings follow the accent you pick during setup.

## Fixed
- Feeds that had stopped working: Ekstra Bladet, RTVE, Franceinfo and others.

> Aster restarts once the update is installed. Games and saves aren't touched.

| Area | Change |
| --- | --- |
| Settings | Aster updates |
| News | 64 sources checked |

Special characters stay as they are: àèìòù · ß · ç · ñ · «quotes» · 日本語 · Русский · 한국어 · \`code\` · ~~old~~`;
