import { invoke } from "@tauri-apps/api/core";
import { isTauri } from "./api";

export interface DisplayMode { width: number; height: number; hz: number }
export interface DisplayTarget { id: string; name: string; hdr?: boolean | null }
export interface DisplayModes {
  current: DisplayMode;
  modes: DisplayMode[];
  preview: boolean;
  displays?: DisplayTarget[];
  selectedDisplay?: string;
}

export const readDisplayModes = (display?: string) => isTauri
  ? invoke<DisplayModes>("display_modes", { display }) : Promise.reject("Display modes are unavailable");
export const previewDisplayMode = (mode: DisplayMode, display?: string, expected?: DisplayMode) =>
  invoke<DisplayModes>("preview_display_mode", { mode, display, expected });
export const finishDisplayMode = (keep: boolean, display?: string) =>
  invoke<DisplayModes>("finish_display_mode", { keep, display });
export const setDisplayHdr = (display: string, expected: boolean, enabled: boolean) =>
  invoke<DisplayModes>("set_display_hdr", { display, expected, enabled });
