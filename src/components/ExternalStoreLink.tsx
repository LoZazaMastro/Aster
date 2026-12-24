import { useEffect, useRef, useState } from "react";
import { useEaConnection } from "../useEaConnection";
import { api } from "../api";
import {
  disconnectExternalStore, externalStoreStatus,
  linkStoreCatalog, linkAmazonLibrary, linkEpicLibrary, linkGogGalaxy, linkUbisoftAccount, syncExternalStore, ubisoftSignOut, type ExternalStore,
} from "../asterApi";
import { errorText, t } from "../i18n";
import { isGame, rescan, toast, useStore } from "../store";
import { AccountCard, type AccountAction } from "./AccountCard";
import { AmazonLoginPanel } from "./AmazonLoginPanel";
import { invoke } from "../asterApi";

const storeCatalog = [
  { id: "epic", name: "Epic Games", url: "https://www.epicgames.com/id/login" },
  { id: "gog", name: "GOG", url: "https://www.gog.com/" },
  { id: "ea", name: "EA app", url: "https://www.ea.com/ea-app" },
  { id: "ubisoft", name: "Ubisoft Connect", url: "https://ubisoftconnect.com/" },
  { id: "itch", name: "itch.io", url: "https://itch.io/app" },
  { id: "battlenet", name: "Battle.net", url: "https://account.battle.net/games" },
  { id: "amazon", name: "Amazon Games", url: "https://luna.amazon.com/" },
] as const satisfies readonly { id: ExternalStore; name: string; url: string }[];

// Keep existing itch.io libraries intact while new connections are hidden.
export const EXTERNAL_STORES = storeCatalog.filter(store => store.id !== "itch");

export type ExternalStoreState = Awaited<ReturnType<typeof externalStoreStatus>>;

export function usesInstalledStoreLibrary(provider: string, status?: ExternalStoreState) {
  return (provider === "epic" || provider === "gog") && status?.available === false && !status.galaxyAvailable && !status.connected;
}

export function ExternalStoreLink({ provider, initialStatus, onStatus, onClose }: {
  provider: ExternalStore;
  initialStatus?: ExternalStoreState;
  onboarding?: boolean;
  onStatus: (status: ExternalStoreState) => void;
  onClose: () => void;
}) {
  const store = storeCatalog.find((item) => item.id === provider)!;
  const [status, setStatus] = useState(initialStatus);
  const amazon = provider === "amazon";
  const installedLibrary = usesInstalledStoreLibrary(provider, status);
  const local = installedLibrary;
  const installed = useStore((state) => (local || provider === "ea") ? state.games.filter((game) => game.source === provider && game.installed && isGame(game)).length : 0);
  const [busy, setBusy] = useState("");
  const [error, setError] = useState("");
  const mounted = useRef(true);
  const running = useRef(false);
  const revision = useRef(0);
  const onStatusRef = useRef(onStatus);
  onStatusRef.current = onStatus;

  const publish = (next: ExternalStoreState) => {
    if (!mounted.current) return;
    setStatus(next);
    onStatusRef.current(next);
  };

  useEaConnection(provider === "ea" && !busy, (next) => { if (!running.current) publish(next); });
  useEffect(() => {
    mounted.current = true;
    if (provider === "ea") return () => { mounted.current = false; };
    const before = revision.current;
    void externalStoreStatus(provider).then((next) => {
      if (before === revision.current) publish(next);
    }, () => {
      if (mounted.current && before === revision.current) setError(t("Store status unavailable"));
    });
    return () => { mounted.current = false; };
  }, [provider, amazon]);

  const run = async (id: string, operation: () => Promise<void>) => {
    if (running.current) return;
    running.current = true;
    revision.current++;
    setBusy(id);
    setError("");
    try { await operation(); }
    catch (reason) {
      if (mounted.current) {
        setError(errorText(reason));
        if (id === "sync" || id === "signout" || id === "signin") {
          try { publish(await externalStoreStatus(provider)); } catch { /* Keep the last known state. */ }
        }
      }
    } finally { running.current = false; if (mounted.current) setBusy(""); }
  };

  const start = () => run("signin", async () => {
    if (amazon || provider === "epic") {
      publish(await (amazon ? linkAmazonLibrary() : linkEpicLibrary()));
      useStore.setState({ games: await api.getLibrary(false) });
      return;
    }
    publish(await linkStoreCatalog(provider));
    useStore.setState({ games: await api.getLibrary(false) });
  });

  const storefront = () => void run("browser", () => api.openUrl(installedLibrary && provider === "epic" ? "https://store.epicgames.com/" : store.url));
  const sync = () => void run("sync", async () => {
    if (local) await rescan(true);
    else {
      publish(await syncExternalStore(provider));
      useStore.setState({ games: await api.getLibrary(false) });
    }
  });
  const disconnect = () => void run("signout", async () => {
    await disconnectExternalStore(provider);
    publish(await externalStoreStatus(provider));
    useStore.setState({ games: await api.getLibrary(false) });
    if (mounted.current) {
      toast(t("Signed out of {service}", { service: store.name }));
      onClose();
    }
  });
  const check = () => void run("check", async () => { publish(await externalStoreStatus(provider)); });

  const connected = !!status?.connected && !installedLibrary;
  // GOG signs in with its own account (Aster then installs the games); a GOG Galaxy library on this
  // PC stays a second option, and a library already linked that way keeps working until replaced.
  const galaxy = provider === "gog" && status?.galaxyAvailable && !connected;
  const galaxyLinked = provider === "gog" && !!status?.galaxyLinked && connected;
  const syncAction: AccountAction = { id: "sync", icon: "sync", label: t(busy === "sync" ? "Syncing…" : local ? "Refresh installed games" : "Sync now"), run: sync };
  const browser: AccountAction = { id: "browser", icon: "signin",
    label: t("Open {store}", { store: store.name }), run: storefront };
  const actions: AccountAction[] = local ? [syncAction, browser] : connected ? [
    syncAction, { id: "signout", icon: "signout", label: t(provider === "ubisoft" || provider === "itch" || status?.galaxyLinked ? "Disconnect library" : "Sign out"), run: disconnect },
  ] : status?.available ? [
    { id: "signin", icon: "signin", label: t(provider === "ubisoft" ? "Link Ubisoft Connect" : provider === "itch" ? "Link itch.io library" : "Sign in with your account"), run: () => void start() },
  ] : [browser, { id: "check", icon: "sync", label: t("Check connection"), run: check }];
  if (provider === "ea") actions.push(
    { id: "installed", icon: "sync", label: t("Refresh installed games"), run: () => void run("installed", async () => {
      const n = await invoke<number>("scan_installed_ea_games");
      useStore.setState({games: await api.getLibrary(false)});
      toast(t(n === 1 ? "1 installed game" : "{n} installed games", {n}));
    }) },
  );
  if (galaxyLinked) actions.push({ id: "signin", icon: "signin", label: t("Sign in with your account"), run: () => void start() });
  // Ubisoft: beside the library, an account signed in to Aster lets it install, update and repair
  // the games itself, without the Ubisoft Connect window.
  const ubisoftAccount = provider === "ubisoft" ? status?.installAccount : undefined;
  if (provider === "ubisoft" && status?.available) actions.push(ubisoftAccount != null
    ? { id: "ubisoft-out", icon: "signout", label: t("Sign out of the Ubisoft account"), run: () => void run("ubisoft-out", async () => {
      publish(await ubisoftSignOut());
      useStore.setState({ games: await api.getLibrary(false) });
      if (mounted.current) toast(t("Signed out of {service}", { service: "Ubisoft" }));
    }) }
    : { id: "ubisoft-in", icon: "signin", label: t("Sign in to install with Aster"), run: () => void run("ubisoft-in", async () => {
      publish(await linkUbisoftAccount());
      useStore.setState({ games: await api.getLibrary(false) });
    }) });
  if (galaxy) actions.push({ id: "galaxy", icon: "sync", label: t("Link GOG Galaxy library"), run: () => void run("galaxy", async () => {
    publish(await linkGogGalaxy());
    useStore.setState({ games: await api.getLibrary(false) });
  }) });
  const summary = local
    ? t(installed === 1 ? "1 installed game" : "{n} installed games", { n: installed })
    : connected
      // Ubisoft: the library read from Ubisoft Connect is one thing, the account Aster installs with another.
      ? t(status!.games === 1 ? "Connected · 1 game" : "Connected · {n} games", { n: status!.games })
        + (provider === "ubisoft" && status?.available && ubisoftAccount == null ? ` · ${t("Not signed in")}` : "")
      : ubisoftAccount ? t("Signed in to Ubisoft as {name}", { name: ubisoftAccount })
      : t(status == null ? "Checking store…" : status.available ? "Not signed in" : "Account linking unavailable");
  const intro = provider === "ubisoft" ? `${t("Use the library synced by Ubisoft Connect on this PC.")} ${t("Sign in with your Ubisoft account to let Aster install, update and repair games itself, without the Ubisoft Connect window.")}` : provider === "itch" ? t("Import owned games from the account signed in to the itch.io app.") : galaxyLinked ? `${t("Import owned games from the GOG Galaxy library on this PC.")} ${t("Sign in with your GOG account to let Aster install games itself.")}`
    : provider === "gog" && !connected && !installedLibrary ? t("Sign in with your GOG account: Aster syncs the games you own and installs them itself.") : installedLibrary ? t(provider === "gog"
    ? "Aster imports games installed through GOG. Online library linking is unavailable in this build."
    : "Aster imports games installed through Epic Games Launcher. Online library linking is unavailable in this build.")
    : amazon ? t("Sync the games you own with your Amazon account.")
    : t(connected ? "Sync the games from your connected account." : "Sign in to sync your games.");

  return <>
    <AccountCard service={store.name} title={local || provider === "ubisoft" || provider === "itch" || galaxyLinked ? t("Library") : connected ? t("Connected account") : t("Sign in to {service}", { service: store.name })}
      intro={intro}
      status={summary} connected={connected} busy={!!busy && busy !== "sync" && busy !== "installed" && busy !== "check"} active={!(amazon && busy === "signin")} feedback={error} onClose={onClose}
      actions={actions.map((action) => ({ ...action, pending: busy === action.id }))} />
    {amazon && busy === "signin" && <AmazonLoginPanel />}
  </>;
}
