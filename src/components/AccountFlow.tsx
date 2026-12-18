import { useRef, useState } from "react";
import { api } from "../api";
import { errorText, t } from "../i18n";
import { rescan, toast } from "../store";
import type { AccountsStatus } from "../types";
import { AccountCard } from "./AccountCard";

type Action = "signin" | "sync" | "signout";

export interface AccountCopy {
  service: string;
  /** Who's signed in, or null. */
  connectedAs: string | null;
  status: string;
  intro: { connected: string; signedOut: string };
  steps: string[];
  signInLabel: string;
  signIn: () => Promise<AccountsStatus>;
  disconnect: "steam" | "xbox";
}

/** The Steam sheet, as Settings and setup show it. */
export function steamCopy(accounts: AccountsStatus | null): AccountCopy {
  const steam = accounts?.steam;
  return {
    service: "Steam",
    connectedAs: steam?.connected ? steam.user ?? t("Steam account") : null,
    status: steam?.connected ? (steam.owned === 1 ? t("Connected · 1 game") : t("Connected · {n} games", { n: steam.owned })) : t("Not signed in"),
    intro: {
      connected: t("Aster sees every game you own and your playtime from all devices. Games you haven't installed are under Library → Not installed."),
      signedOut: t("Adds every game you own, installed or not, and playtime from all your devices. You sign in on Steam's own page: Aster never sees your password, and email Steam Guard codes work."),
    },
    steps: [t("A Steam window opens above Aster"), t("Sign in and enter the code Steam emails you"), t("The window closes by itself when you're in")],
    signInLabel: t("Sign in with Steam"),
    signIn: api.steamSignIn,
    disconnect: "steam",
  };
}

/** The Xbox sheet, as Settings and setup show it. */
export function xboxCopy(accounts: AccountsStatus | null): AccountCopy {
  return {
    service: "XBOX",
    connectedAs: accounts?.xboxGamertag ?? null,
    status: accounts?.xboxGamertag ? t("Signed in as {gamertag}", { gamertag: accounts.xboxGamertag }) : t("Not signed in"),
    intro: {
      connected: t("Aster sees your Xbox play history and minutes played. PC games you've played but haven't installed are under Library → Not installed."),
      signedOut: t("Brings in your Xbox play history and minutes played, and lists PC games you've played but haven't installed. You sign in on Microsoft's own page: Aster never sees your password."),
    },
    steps: [t("A Microsoft window opens above Aster"), t("Sign in and allow Aster to see your Xbox profile"), t("The window closes by itself when you're in")],
    signInLabel: t("Sign in with Microsoft"),
    signIn: api.xboxSignIn,
    disconnect: "xbox",
  };
}

/**
 * A store account sheet: sign in on the store's own page in a Aster window (the password
 * never passes through Aster), or sync and sign out once connected.
 */
export function AccountFlow({ copy, onboarding, onChange, onClose }: { copy: AccountCopy; onboarding?: boolean; onChange: (s: AccountsStatus) => void; onClose: () => void }) {
  const connected = copy.connectedAs !== null;
  const actions: Action[] = connected ? ["sync", "signout"] : ["signin"];
  const [busy, setBusy] = useState<Action | null>(null);
  const running = useRef(false);
  const [error, setError] = useState<string | null>(null);

  const run = async (a: Action) => {
    if (running.current) return;
    running.current = true;
    setBusy(a);
    setError(null);
    try {
      if (a === "signin") {
        const next = await copy.signIn();
        onChange(next);
        if (!(copy.disconnect === "steam" ? next.steam.connected : next.xboxGamertag)) {
          setError(t("Not signed in"));
          return;
        }
        toast(t("{service} connected", { service: copy.service }), "good");
        rescan(true);
        onClose();
      } else if (a === "sync") {
        await rescan();
        onChange(await api.accountsStatus());
      } else {
        onChange(await api.disconnectAccount(copy.disconnect));
        toast(t("Signed out of {service}", { service: copy.service }));
        rescan(true);
        onClose();
      }
    } catch (e) {
      setError(errorText(e));
    } finally {
      running.current = false;
      setBusy(null);
    }
  };

  const label: Record<Action, string> = {
    signin: busy === "signin" ? t("Finish signing in in the {service} window…", { service: copy.service }) : copy.signInLabel,
    sync: busy === "sync" ? t("Syncing…") : t("Sync now"),
    signout: t("Sign out"),
  };

  return <AccountCard service={copy.service}
    title={onboarding && connected ? t("Connected account") : copy.connectedAs ?? t("Sign in to {service}", { service: copy.service })}
    intro={connected ? copy.intro.connected : copy.intro.signedOut}
    status={onboarding && connected ? t("Connected") : copy.status} connected={connected} steps={connected ? undefined : copy.steps}
    busy={!!busy} feedback={error} onClose={onClose}
    actions={actions.map((id) => ({ id, icon: id, label: label[id], run: () => void run(id), pending: busy === id }))} />;
}