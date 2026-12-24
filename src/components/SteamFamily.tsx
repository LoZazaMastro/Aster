import { useEffect, useState, useSyncExternalStore } from "react";
import { steamFamilyActivity, steamFriendActivity } from "../api";
import { t } from "../i18n";
import { useStore } from "../store";
import type { Game } from "../types";

type Activity = Record<string, string[]>;
const listeners = new Set<() => void>();
let current: Activity = {};
let timer: number | undefined;
let unsubscribeAccount: (() => void) | undefined;
let pending = false;
let generation = 0;
const presencePeriod = 60_000;
const launchListeners = new Set<() => void>();
let observedAt: number | undefined;

function publish(next: Activity, started?: number) {
  current = next;
  observedAt = started;
  listeners.forEach(notify => notify());
  launchListeners.forEach(notify => notify());
}

// A launch may observe existing family data, never start or prolong a lookup.
function watchLaunch(notify: () => void) {
  let deadline: number | undefined;
  const schedule = () => {
    window.clearTimeout(deadline);
    if (observedAt === undefined) return;
    const remaining = observedAt + presencePeriod - Date.now();
    if (remaining > 0) deadline = window.setTimeout(notify, remaining);
  };
  const update = () => { schedule(); notify(); };
  launchListeners.add(update);
  schedule();
  return () => {
    window.clearTimeout(deadline);
    launchListeners.delete(update);
  };
}

function possibleLoanConflict(game: Game): boolean {
  const { steamAppId: app, steamFamilyCopies: copies, steamFamilyPoolSize: pool } = game;
  if (game.source !== "steam" || !game.installed || game.steamLicenseRevoked ||
      !app || !Number.isInteger(app) || app < 1 || app > 0xffffffff ||
      game.sourceId !== String(app) || game.id !== "steam:" + game.sourceId ||
      !copies || !Number.isInteger(copies) || copies < 1 || copies > 5 || copies !== pool) return false;
  const elapsed = observedAt === undefined ? Infinity : Date.now() - observedAt;
  const players = current[game.sourceId];
  return elapsed >= 0 && elapsed < presencePeriod && Array.isArray(players) && players.length === copies &&
    players.every(name => typeof name === "string" && name.trim().length > 0);
}

const ignoreLaunch = () => () => {};

// A library scan publishes a new account object every time: the same sign-in is the same account.
type SteamAccount = { connected: boolean; revision?: number } | undefined;
const sameAccount = (a: SteamAccount, b: SteamAccount) => a === b
  || (!!a && !!b && a.connected === b.connected && a.revision != null && a.revision === b.revision);

export function useFamilyLaunchHint(id?: string) {
  const [account] = useState(() => useStore.getState().accounts?.steam);
  const game = useStore(s => id && s.launching?.id === id && account?.connected && sameAccount(account, s.accounts?.steam)
    ? s.games.find(entry => entry.id === id) : undefined);
  return useSyncExternalStore(game ? watchLaunch : ignoreLaunch, () => !!game && possibleLoanConflict(game));
}

async function refresh() {
  if (pending || document.hidden || !listeners.size || !useStore.getState().accounts?.steam.connected) return;
  const request = generation;
  const started = Date.now();
  pending = true;
  try {
    const next = await steamFamilyActivity().catch(() => ({}));
    if (generation === request) publish(next, started);
  } finally {
    pending = false;
    if (generation !== request && listeners.size) void refresh();
  }
}

function subscribe(notify: () => void) {
  listeners.add(notify);
  if (listeners.size === 1) {
    // A cover can stay mounted across sign-out. The display name may be
    // missing or identical on two accounts, so bind activity to the snapshot.
    unsubscribeAccount = useStore.subscribe((next, previous) => {
      if (sameAccount(next.accounts?.steam, previous.accounts?.steam)) return;
      generation++;
      publish({});
      void refresh();
    });
    timer = window.setInterval(refresh, presencePeriod);
    document.addEventListener("visibilitychange", refresh);
    queueMicrotask(refresh);
  }
  return () => {
    listeners.delete(notify);
    if (!listeners.size) {
      unsubscribeAccount?.();
      unsubscribeAccount = undefined;
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", refresh);
      generation++;
      publish({});
    }
  };
}

/** Mounted only in a Steam game's details. The account and title form the React key. */
export function SteamFriends({ appid }: { appid: number }) {
  const [[playing, online], setFriends] = useState<[string[], string[]]>([[], []]);
  useEffect(() => {
    if (!Number.isSafeInteger(appid) || appid <= 0) return;
    let disposed = false;
    let busy = false;
    let timer: number;
    const refresh = async () => {
      if (busy || disposed || document.hidden) return;
      busy = true;
      const next = await steamFriendActivity(appid).catch(() => undefined);
      busy = false;
      if (disposed) return;
      setFriends(next ?? [[], []]);
      timer = window.setTimeout(refresh, 60000);
    };
    const resume = () => {
      window.clearTimeout(timer);
      if (!document.hidden) void refresh();
    };
    timer = window.setTimeout(refresh, 650);
    document.addEventListener("visibilitychange", resume);
    return () => {
      disposed = true;
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", resume);
    };
  }, [appid]);
  const label = playing.length === 1 ? t("{name} is playing", { name: playing[0] })
    : playing.length ? t("Playing now") + " · " + playing.join(", ")
    : online.length ? t("Friends online") + " · " + online.join(", ") : "";
  return label ? <p className="details-note is-info" style={{ whiteSpace: "nowrap", textOverflow: "ellipsis", overflow: "hidden" }}>{label}</p> : null;
}

export function SteamFamily({ game, details = false, friends = null }: { game: Game; details?: boolean; friends?: React.ReactElement | null }) {
  const members = useSyncExternalStore(subscribe, () => current[game.sourceId]);
  const occupied = !!members?.length && members.length >= (game.steamFamilyPoolSize || game.steamFamilyCopies || 1);
  const label = members?.length ? t("{name} is playing", { name: members[0] }) : t("Steam Families");
  if (!details && !game.steamFamilyCopies && !occupied) return null;
  if (details && !game.steamFamilyCopies && !occupied) return friends;
  // Nobody in the family is playing: the line goes to the friends who are.
  if (details) return members?.length ? <p className="details-note is-info">{label}</p> : friends;
  return <span className="cover-store" role="img" aria-label={label} title={label}>
    <svg width="66%" height="66%" viewBox="0 0 24 24" fill="none" stroke="currentColor"
      strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      {/* Tabler «lock» and «users». */}
      {occupied ? <path d="M5 13a2 2 0 0 1 2 -2h10a2 2 0 0 1 2 2v6a2 2 0 0 1 -2 2h-10a2 2 0 0 1 -2 -2v-6M11 16a1 1 0 1 0 2 0a1 1 0 0 0 -2 0M8 11v-4a4 4 0 1 1 8 0v4" />
        : <path d="M5 7a4 4 0 1 0 8 0a4 4 0 1 0 -8 0M3 21v-2a4 4 0 0 1 4 -4h4a4 4 0 0 1 4 4v2M16 3.13a4 4 0 0 1 0 7.75M21 21v-2a4 4 0 0 0 -3 -3.85" />}
    </svg>
  </span>;
}
