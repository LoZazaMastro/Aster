import { invoke } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import { api, isTauri } from "./api";
import { useStore } from "./store";
import type { InstallProgress } from "./types";

export type UpdateSource = "steam" | "epic" | "gog" | "ubisoft" | "amazon" | "xbox" | "battlenet" | "ea";

export interface StoreUpdate {
  id: string;
  title: string;
  source: UpdateSource;
  coverUrl?: string;
  actionable: boolean;
  version?: string;
  /** When Steam means to do it by itself, in seconds since 1970. */
  scheduledAt?: number;
}

interface SteamUpdate {
  appId: string;
  title: string;
  actionable?: boolean;
  scheduledAt?: number;
}
interface ManagedUpdate {
  id: string;
  version: string;
  /** Battle.net and the EA app: Aster can hand the update to the client and follow it. */
  actionable?: boolean;
}

const scanInterval = 45_000;

export function useStoreUpdates(active = true) {
  const [steamUpdates, setSteamUpdates] = useState<SteamUpdate[]>([]);
  const [xboxUpdates, setXboxUpdates] = useState<string[]>([]);
  const [managedUpdates, setManagedUpdates] = useState<ManagedUpdate[]>([]);
  const games = useStore(s => s.games);
  const steamEnabled = useStore(s => s.settings?.sources.steam === true);
  const xboxEnabled = useStore(s => s.settings?.sources.xbox === true);
  const xboxInstalled = games.some(game => game.installed && game.source === "xbox");
  const epicEnabled = useStore(s => s.settings?.sources.epic === true);
  const gogEnabled = useStore(s => s.settings?.sources.gog === true);
  const epicInstalled = epicEnabled && games.some(game => game.installed && game.managedInstall && game.source === "epic");
  const gogInstalled = gogEnabled && games.some(game => game.installed && game.managedInstall && game.source === "gog");
  const ubisoftEnabled = useStore(s => s.settings?.sources.ubisoft === true);
  const ubisoftInstalled = ubisoftEnabled && games.some(game => game.installed && game.managedInstall && game.source === "ubisoft");
  const amazonEnabled = useStore(s => s.settings?.sources.amazon === true);
  const amazonInstalled = amazonEnabled && games.some(game => game.installed && game.managedInstall && game.source === "amazon");
  const paused = useStore(s => Boolean(s.running.length || s.launching));
  // Games installed by the store's own client: Aster only tells where to update them.
  const [launcherUpdates, setLauncherUpdates] = useState<ManagedUpdate[]>([]);
  const battlenetEnabled = useStore(s => s.settings?.sources.battlenet === true);
  const eaEnabled = useStore(s => s.settings?.sources.ea === true);
  const launcherSources = ([["battlenet", battlenetEnabled], ["gog", gogEnabled], ["epic", epicEnabled], ["ea", eaEnabled]] as const)
    .filter(([source, enabled]) => enabled && games.some(game => game.installed && !game.managedInstall && game.source === source))
    .map(([source]) => source).join(",");

  useEffect(() => {
    if (!isTauri || !active || paused || !steamEnabled) return;
    let disposed = false;
    let scanning = false;
    const completed = new Set<string>();
    const scan = async () => {
      if (disposed || scanning || document.hidden) return;
      scanning = true;
      completed.clear();
      try {
        const result = await invoke<SteamUpdate[]>("steam_available_updates");
        if (!disposed) setSteamUpdates(result.filter(update => !completed.has(update.appId)));
      } catch (reason) {
        console.warn("Steam update scan failed", reason);
      } finally {
        scanning = false;
      }
    };
    const off = api.on("install-progress", payload => {
      const progress = payload as InstallProgress;
      if (progress.id.startsWith("steam:") && (progress.state === "done" ||
          (progress.state === "untracked" && progress.updateSource === "steam" && !progress.error))) {
        const appId = progress.id.slice("steam:".length);
        completed.add(appId);
        setSteamUpdates(items => items.filter(item => item.appId !== appId));
      }
    });
    void scan();
    const timer = window.setInterval(scan, scanInterval);
    document.addEventListener("visibilitychange", scan);
    return () => {
      disposed = true;
      off();
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", scan);
    };
  }, [active, paused, steamEnabled]);

  useEffect(() => {
    if (!isTauri || !active || !xboxEnabled || !xboxInstalled || paused) return;
    let disposed = false;
    let scanning = false;
    const completed = new Set<string>();
    const scan = async () => {
      if (disposed || scanning || document.hidden) return;
      scanning = true;
      completed.clear();
      try {
        const ids = await invoke<string[]>("xbox_available_updates");
        if (!disposed) setXboxUpdates(ids.filter(id => !completed.has(id)));
      } catch (reason) {
        console.warn("Xbox update scan failed", reason);
      } finally {
        scanning = false;
      }
    };
    const off = api.on("install-progress", payload => {
      const progress = payload as InstallProgress;
      if (progress.state === "done" && progress.id.startsWith("xbox:")) {
        completed.add(progress.id);
        setXboxUpdates(ids => ids.filter(id => id !== progress.id));
      }
    });
    void scan();
    const timer = window.setInterval(scan, 180_000);
    document.addEventListener("visibilitychange", scan);
    return () => {
      disposed = true;
      off();
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", scan);
    };
  }, [active, xboxEnabled, xboxInstalled, paused]);

  useEffect(() => {
    if (!isTauri || !active || paused || (!epicInstalled && !gogInstalled && !ubisoftInstalled && !amazonInstalled)) return;
    const sources = [...(epicInstalled ? ["epic"] : []), ...(gogInstalled ? ["gog"] : []), ...(ubisoftInstalled ? ["ubisoft"] : []), ...(amazonInstalled ? ["amazon"] : [])];
    let disposed = false;
    let scanning = false;
    const completed = new Set<string>();
    const scan = async () => {
      if (disposed || scanning || document.hidden) return;
      scanning = true;
      completed.clear();
      try {
        const found = await invoke<ManagedUpdate[]>("managed_available_updates", { sources });
        if (!disposed) setManagedUpdates(found.filter(item => !completed.has(item.id)));
      } catch (reason) {
        console.warn("Managed game update scan failed", reason);
      } finally {
        scanning = false;
      }
    };
    const off = api.on("install-progress", payload => {
      const progress = payload as InstallProgress;
      if (progress.state === "done" && /^(epic|gog|ubisoft|amazon):/.test(progress.id)) {
        completed.add(progress.id);
        setManagedUpdates(items => items.filter(item => item.id !== progress.id));
      }
    });
    void scan();
    const timer = window.setInterval(scan, 180_000);
    document.addEventListener("visibilitychange", scan);
    return () => {
      disposed = true;
      off();
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", scan);
    };
  }, [active, paused, epicInstalled, gogInstalled, ubisoftInstalled, amazonInstalled]);

  useEffect(() => {
    if (!isTauri || !active || paused || !launcherSources) return;
    let disposed = false;
    let scanning = false;
    const scan = async () => {
      if (disposed || scanning || document.hidden) return;
      scanning = true;
      try {
        const found = await invoke<ManagedUpdate[]>("launcher_available_updates", { sources: launcherSources.split(",") });
        if (!disposed) setLauncherUpdates(found);
      } catch (reason) {
        console.warn("Launcher update scan failed", reason);
      } finally {
        scanning = false;
      }
    };
    void scan();
    const timer = window.setInterval(scan, 180_000);
    document.addEventListener("visibilitychange", scan);
    return () => {
      disposed = true;
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", scan);
    };
  }, [active, paused, launcherSources]);

  const steam = (steamEnabled ? steamUpdates : []).flatMap((update): StoreUpdate[] => {
    const id = `steam:${update.appId}`;
    const game = games.find(game => game.id === id && game.installed);
    if (game?.steamLicenseRevoked) return [];
    return [{ id, title: game?.name ?? update.title, source: "steam", actionable: Boolean(game && update.actionable), scheduledAt: update.scheduledAt,
      coverUrl: game?.art.squareCover?.[0] ?? game?.art.cover[0] }];
  });
  const availableXbox = new Set(xboxEnabled ? xboxUpdates : []);
  const xbox = games.filter(game => game.installed && game.source === "xbox" && availableXbox.has(game.id))
    .map((game): StoreUpdate => ({ id: game.id, title: game.name, source: "xbox", actionable: true,
      coverUrl: game.art.squareCover?.[0] ?? game.art.cover[0] }));
  const availableManaged = new Map(managedUpdates.map(item => [item.id, item.version]));
  const managed = games.flatMap((game): StoreUpdate[] => {
    if (game.source !== "epic" && game.source !== "gog" && game.source !== "ubisoft" && game.source !== "amazon") return [];
    const version = availableManaged.get(game.id);
    const enabled = game.source === "epic" ? epicInstalled : game.source === "gog" ? gogInstalled : game.source === "amazon" ? amazonInstalled : ubisoftInstalled;
    return enabled && game.managedInstall && game.installed && version ? [{
      id: game.id, title: game.name, source: game.source, actionable: true, version,
      coverUrl: game.art.squareCover?.[0] ?? game.art.cover[0],
    }] : [];
  });
  const enabledLaunchers = new Set(launcherSources.split(","));
  const availableLauncher = new Map(launcherUpdates.map(item => [item.id, item]));
  const launcher = games.flatMap((game): StoreUpdate[] => {
    const found = availableLauncher.get(game.id);
    const version = found?.version;
    if ((game.source !== "battlenet" && game.source !== "epic" && game.source !== "gog" && game.source !== "ea") || !version
      || !enabledLaunchers.has(game.source) || game.managedInstall || !game.installed) return [];
    const handedToClient = game.source === "battlenet" || game.source === "ea";
    return [{ id: game.id, title: game.name, source: game.source, actionable: handedToClient && found?.actionable === true, version,
      coverUrl: game.art.squareCover?.[0] ?? game.art.cover[0] }];
  });
  return [...steam, ...managed, ...launcher, ...xbox];
}
