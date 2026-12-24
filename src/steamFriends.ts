import { useEffect, useMemo, useSyncExternalStore, type RefObject } from "react";
import { isTauri } from "./api";
import { preloadImage } from "./components/SpotifyArtwork";
import { useStore } from "./store";
import { createFriendsFeed, friendViews, readSavedFriends, savedFriendsText, type SteamFriend } from "./steamFriendsModel";

export async function steamFriends(): Promise<SteamFriend[]> {
  if (!isTauri) return [];
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<SteamFriend[]>("steam_friends");
}

type Steam = NonNullable<ReturnType<typeof useStore.getState>["accounts"]>["steam"] | undefined;
// Steam display names can be absent or shared. The account's local revision, not the name,
// decides which contacts a view may show: it changes on every sign-out and account switch.
// `undefined` while the accounts are not known yet, `null` when nobody is signed in.
const accountKey = (steam: Steam) => !steam ? undefined : steam.connected ? "steam:" + (steam.revision ?? 0) : null;
const steamAccount = () => accountKey(useStore.getState().accounts?.steam);
// The revision is a local number: after a restored profile another account can carry the same one.
// The saved list is therefore also tied to the account's name, and dated.
const steamUser = () => useStore.getState().accounts?.steam?.user;

// The last good list lives in localStorage, as the Discord widget's does: Aster's own WebView
// profile, never the log. Faces of friends who are on are fetched again at once so they are
// decoded before the widget paints them.
const SAVED = "aster.steamFriendsCache";
function restore(account: unknown) {
  let friends: SteamFriend[] | undefined;
  try { friends = readSavedFriends(localStorage.getItem(SAVED), account, { user: steamUser(), now: Date.now() }); } catch { return; }
  if (typeof window !== "undefined") {
    for (const friend of friends?.filter(friend => friend.status !== "offline" && friend.avatar).slice(0, 24) ?? []) {
      void preloadImage(friend.avatar!, true);
    }
  }
  return friends;
}
function remember(account: unknown, friends: SteamFriend[] | undefined) {
  try {
    if (friends && typeof account === "string") localStorage.setItem(SAVED, savedFriendsText(account, friends, { user: steamUser(), at: Date.now() }));
    else localStorage.removeItem(SAVED);
  } catch { /* full or unavailable: memory only */ }
}

export const steamFriendsFeed = createFriendsFeed({
  read: steamFriends,
  account: steamAccount,
  restore,
  remember,
  connected: () => useStore.getState().accounts?.steam?.connected === true,
  now: Date.now,
  // An expired or ended sign-in never keeps the old contacts on screen.
  keepAfter: error => !/expired|not signed in|sign in again/i.test(String(error)),
});

// A fresh accounts snapshot alone is no reason to empty the list: only a different account is.
useStore.subscribe((next, previous) => {
  const key = accountKey(next.accounts?.steam);
  if (key === accountKey(previous.accounts?.steam)) return;
  // Signed out, or another account: the saved contacts go with the old one.
  if (key !== undefined && !readSavedFriends(safeRead(), key, { user: next.accounts?.steam?.user })) remember(null, undefined);
  steamFriendsFeed.reset();
  void steamFriendsFeed.refresh(true);
});
function safeRead() {
  try { return localStorage.getItem(SAVED); } catch { return null; }
}

function retry() {
  void steamFriendsFeed.refresh(true);
}

export function useSteamFriends(host: RefObject<HTMLElement | null>) {
  const state = useSyncExternalStore(steamFriendsFeed.subscribe, steamFriendsFeed.get);
  const account = useStore(s => accountKey(s.accounts?.steam));
  const games = useStore(s => s.games);
  useEffect(() => {
    // The Control Center can have a document of its own.
    const view = host.current?.ownerDocument ?? document;
    const stop = steamFriendsFeed.show(() => !view.hidden);
    const wake = () => { if (!view.hidden) void steamFriendsFeed.refresh(); };
    const timer = window.setInterval(wake, 15_000);
    view.addEventListener("visibilitychange", wake);
    return () => {
      window.clearInterval(timer);
      view.removeEventListener("visibilitychange", wake);
      stop();
    };
  }, [host]);
  const connected = typeof account === "string";
  const current = connected && state.account === account;
  const friends = current ? state.friends : undefined;
  const views = useMemo(() => friends && friendViews(friends, games), [friends, games]);
  return { views, failed: current && state.failed, connected, retry };
}
