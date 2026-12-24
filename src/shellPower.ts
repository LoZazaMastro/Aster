import { create } from "zustand";
import { api } from "./api";
import { errorText, t } from "./i18n";
import { closeMusicStage, stopTrack } from "./music";
import { canQuitAster, refreshRuntimeMode, useRuntimeMode } from "./runtimeMode";
import { flushSettings, toast } from "./store";

type ModeAction = "desktop" | "fullscreen";
export const useModeTransition = create<{ target: ModeAction | null; desktopHandoff: boolean }>(() => ({
  target: null, desktopHandoff: false,
}));
let switchingModes = false;
let pendingMode: ModeAction | null = null;

function endDesktopHandoff() {
  useModeTransition.setState({ desktopHandoff: false });
  document.removeEventListener("visibilitychange", endDesktopHandoffWhenVisible);
}

function endDesktopHandoffWhenVisible() {
  if (!document.hidden) endDesktopHandoff();
}

export async function shellPowerAction(action: "sleep" | "shutdown" | "restart" | "desktop" | "fullscreen" | "quit") {
  if (action !== "desktop" && action !== "fullscreen") {
    await flushSettings();
    if (action === "quit") {
      if (!canQuitAster(useRuntimeMode.getState().mode)) return;
      stopTrack();
      closeMusicStage();
      for (const media of document.querySelectorAll<HTMLMediaElement>("audio,video")) media.pause();
    }
    return api.powerAction(action === "quit" ? "quit_to_desktop" : action);
  }
  if (useModeTransition.getState().target) return;
  useModeTransition.setState({ target: action });
  const visible = new Promise<void>((resolve) => window.setTimeout(resolve, 1050));
  try {
    await flushSettings();
    if (action === "desktop") {
      await visible;
      if (!document.hidden) {
        // Explorer can interrupt visibility briefly while the desktop is returning.
        useModeTransition.setState({ desktopHandoff: true });
        document.addEventListener("visibilitychange", endDesktopHandoffWhenVisible);
      }
    }
    await api.powerAction(action);
    const gaming = action === "fullscreen";
    if ((await refreshRuntimeMode()).active !== gaming) {
      throw t(gaming ? "Could not activate Gaming Mode" : "Could not activate Desktop Mode");
    }
    if (!gaming && document.hidden) {
      for (const video of document.querySelectorAll<HTMLVideoElement>("video")) video.pause();
    }
    await visible;
  } finally {
    // A visible window has no visibilitychange event to clear this on success.
    if (action === "desktop") endDesktopHandoff();
    useModeTransition.setState({ target: null });
  }
}

export function requestShellPowerAction(action: Parameters<typeof shellPowerAction>[0]) {
  if (action !== "desktop" && action !== "fullscreen") {
    void shellPowerAction(action).catch((error) => toast(errorText(error), "warn"));
    return;
  }
  if (switchingModes) {
    pendingMode = useModeTransition.getState().target === action ? null : action;
    return;
  }
  switchingModes = true;
  void applyModeRequests(action);
}

async function applyModeRequests(initial: ModeAction) {
  try {
    let target: ModeAction | null = initial;
    while (target) {
      await shellPowerAction(target).catch((error) => toast(errorText(error), "warn"));
      target = pendingMode;
      pendingMode = null;
    }
  } finally {
    switchingModes = false;
  }
}
