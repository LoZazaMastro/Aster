import { isTauri } from "./api";
import { mockSteamQr } from "./mock";
import type { AccountsStatus } from "./types";

/**
 * The second Steam sign-in Aster uses to install games without the Steam window. `withSignIn`:
 * Aster's Steam sign-in was this QR approval, so it ends only with Sign out.
 */
export type SteamDownloadsStatus = { linked: boolean; sameAccount: boolean; withSignIn: boolean };
/** "approved": the phone said yes and Aster is opening the Steam session. Only the main sign-in sends it. */
export type SteamDownloadsQr = { step: "code"; url: string } | { step: "scanned" } | { step: "approved" };

/** Aster's Steam sign-in by QR: library, playtime and installs without the Steam window in one approval. */
export const steamQrSignIn = (): Promise<AccountsStatus> => isTauri ? call<AccountsStatus>("steam_qr_sign_in") : mockSteamQr.signIn();

const off: SteamDownloadsStatus = { linked: false, sameAccount: false, withSignIn: false };

async function call<T>(cmd: string): Promise<T> {
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<T>(cmd);
}

// The last answer, so the Steam account sheet opens with its rows in place instead of adding one a moment later.
let last: SteamDownloadsStatus | null = null;
const keep = (status: SteamDownloadsStatus) => (last = status);
export const lastSteamDownloadsStatus = () => last;
/** A Steam sign-in or sign-out changes the answer: the next sheet asks again. */
export const forgetSteamDownloadsStatus = () => { last = null; };

export const steamDownloadsStatus = () => (isTauri ? call<SteamDownloadsStatus>("steam_downloads_status") : Promise.resolve(off)).then(keep);
/** Resolves once the phone approves; the codes arrive through onSteamDownloadsQr. */
export const steamDownloadsSignIn = () => isTauri ? call<SteamDownloadsStatus>("steam_downloads_sign_in").then(keep) : Promise.reject("Installs without the Steam window are unavailable");
export const steamDownloadsCancelSignIn = () => isTauri ? call<void>("steam_downloads_cancel_sign_in") : Promise.resolve(mockSteamQr.cancel());
export const steamDownloadsSignOut = () => (isTauri ? call<SteamDownloadsStatus>("steam_downloads_sign_out") : Promise.resolve(off)).then(keep);

/** `ready` settles once the listener is in place, so the first code can't be missed. */
export function onSteamDownloadsQr(callback: (event: SteamDownloadsQr) => void): { ready: Promise<void>; stop: () => void } {
  if (!isTauri) {
    mockSteamQr.listeners.add(callback);
    return { ready: Promise.resolve(), stop: () => { mockSteamQr.listeners.delete(callback); } };
  }
  let cancelled = false;
  let remove: (() => void) | undefined;
  const ready = import("@tauri-apps/api/event").then(async ({ listen }) => {
    const unlisten = await listen<SteamDownloadsQr>("steam-downloads-qr", (event) => { if (!cancelled) callback(event.payload); });
    if (cancelled) unlisten();
    else remove = unlisten;
  });
  return {
    ready,
    stop: () => {
      cancelled = true;
      remove?.();
    },
  };
}
