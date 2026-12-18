import * as libmpv from "tauri-plugin-libmpv-api";
import { isTauri } from "./api";

/**
 * The mpv calls the player makes, through one door: the real libmpv plugin, or in `npm run dev` in a browser,
 * with localStorage "aster.mockCinemaPlayer" set, a pretend mpv (cinemaMpvMock.ts) that plays a still picture
 * with a running clock and a few tracks, so the player, its opening screen and its options can be tried without
 * Windows. "hold" keeps it opening forever, for captures. Never part of a release build.
 */
export const cinemaMpvMock = import.meta.env.DEV && !isTauri && typeof localStorage !== "undefined"
  && !!localStorage.getItem("aster.mockCinemaPlayer") && localStorage.getItem("aster.mockCinemaPlayer") !== "0"
  ? import("./cinemaMpvMock") : null;

type Api = typeof libmpv;
const backend = async (): Promise<Pick<Api, "init" | "destroy" | "observeProperties" | "listenEvents" | "command" | "setProperty" | "getProperty">> =>
  cinemaMpvMock ? await cinemaMpvMock as unknown as Api : libmpv;

export const init: Api["init"] = async (...args) => (await backend()).init(...args);
export const destroy: Api["destroy"] = async (...args) => (await backend()).destroy(...args);
export const observeProperties = (async (...args: Parameters<Api["observeProperties"]>) =>
  (await backend()).observeProperties(...args)) as Api["observeProperties"];
export const listenEvents: Api["listenEvents"] = async (...args) => (await backend()).listenEvents(...args);
export const command: Api["command"] = async (...args) => (await backend()).command(...args);
export const setProperty: Api["setProperty"] = async (...args) => (await backend()).setProperty(...args);
/** A property read as text (mpv formats every value as a string): null when mpv has no value for it now. */
export async function getText(name: string): Promise<string | null> {
  try { return await (await backend()).getProperty<string | null>(name, "string"); } catch { return null; }
}
export type { MpvObservableProperty } from "tauri-plugin-libmpv-api";
