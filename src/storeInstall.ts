import { invoke } from "@tauri-apps/api/core";
import { isTauri } from "./api";
import { t } from "./i18n";
import type { Game, InstallProgress, Source } from "./types";

/** Stores whose own client installs a game (as Playnite does: GOG Galaxy's installGame command,
 *  uplay://install, the EA app, Battle.net); Aster follows it. Epic Games and Amazon Games are not
 *  here: Aster downloads and installs those itself, with the signed-in account. So does GOG once its
 *  account is signed in to Aster (the game then comes with `managedInstall`); Galaxy only otherwise. */
export const externalInstall = (source: Source) => source === "gog" || source === "itch" || source === "battlenet"
  || source === "ea" || source === "ubisoft";

const launcherName = (source: Source) => source === "ea" ? "EA app" : source === "ubisoft" ? "Ubisoft Connect" : undefined;
export const launcherTracksInstall = (game: Game) => !game.managedInstall && launcherName(game.source) !== undefined;

export function canStopLauncherWait(game: Game, install: InstallProgress) {
  return launcherTracksInstall(game) && (install.state === "client" || install.state === "installing");
}

export function stopLauncherWaitPrompt(source: Source) {
  return {
    title: t("Cancel the wait in Aster?"),
    description: t("To stop a download already in progress, use {store}.", { store: launcherName(source) ?? t("Store") }),
  };
}

export function launcherInstallFeedback(source: Source, reason: unknown) {
  const code = reason instanceof Error ? reason.message : reason;
  // Battle.net updates Aster asked for and followed through the Agent's record.
  if (source === "battlenet" && code === "battlenet.update_unconfirmed")
    return t("Aster didn't see Battle.net start the update. Open Battle.net and check the game there.");
  if (source === "battlenet" && code === "battlenet.monitor_expired")
    return t("Aster stopped tracking after a long wait. Check the installation in {store}.", { store: "Battle.net" });
  // EA updates handed to the EA app, followed through the installed version.
  if (source === "ea" && code === "ea.update_unconfirmed")
    return t("Aster didn't see the EA app finish the update. Open the EA app and check the game there.");
  if (source === "ea" && code === "ea.game_started")
    return t("The game was started before the update finished. Close it, then update it in the EA app.");
  if (source === "ea" && code === "ea.client_closed")
    return t("The EA app closed before the update finished. Open the EA app to finish it.");
  const store = launcherName(source);
  if (!store) return undefined;
  switch (reason instanceof Error ? reason.message : reason) {
    case "external-install-client-missing":
      return t("Install or repair {store}, then try again.", { store });
    case "external-install-client-open-failed":
      return t("Aster couldn't open {store}. Open it directly and check that it responds.", { store });
    case "external-install-no-confirmation":
      return t("Aster didn't detect an installation. Open {store}, check that you're signed in and look for the game in its download queue.", { store });
    case "external-install-monitor-expired":
      return t("Aster stopped tracking after a long wait. Check the installation in {store}.", { store });
    default: return undefined;
  }
}

export function launcherInstallStatus(game: Game, install: InstallProgress) {
  if (!launcherTracksInstall(game)) return undefined;
  const store = launcherName(game.source) ?? t("Store");
  if (install.state === "client") return install.update
    ? t("Waiting for {store}. Confirm the update in the launcher.", { store })
    : t("Waiting for {store}. Confirm the installation in the launcher.", { store });
  if (install.state === "installing") return t("Installation detected in {store}.", { store });
  return undefined;
}
export const resumeExternalInstall = (id: string) => isTauri
  ? invoke<void>("resume_external_install", { id }) : Promise.resolve();
export const openInstallClient = (id: string) => invoke<void>("open_install_client", { id });
/** Opens Battle.net on the game and follows its update with the Agent's own numbers. */
export const startBattlenetUpdate = (id: string) => isTauri
  ? invoke<void>("battlenet_update", { id }) : Promise.reject(new Error("Available in the desktop app"));
/** Hands the update to the EA app and follows it until the installed version changes. */
export const startEaUpdate = (id: string) => isTauri
  ? invoke<void>("ea_update", { id }) : Promise.reject(new Error("Available in the desktop app"));
