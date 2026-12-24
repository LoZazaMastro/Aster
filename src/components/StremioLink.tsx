import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../api";
import { beginStremioLink, cancelStremioLink, cinemaAccountLibrary, disconnectStremio, pollStremioLink, stremioAddons, stremioStatus, type StremioAddon, type StremioTicket } from "../asterApi";
import { t } from "../i18n";
import { AccountCard, type AccountAction } from "./AccountCard";

/** Shown when a code ran out or Stremio dropped it: a state of the pairing, not an error. */
const REQUEST_NEW_CODE = "Request a new code";

export function useStremioPairing({ active = true, auto = false, initialLinked = false, onLinked, onDisconnected }: {
  active?: boolean; auto?: boolean; initialLinked?: boolean; onLinked?: () => void; onDisconnected?: () => void;
} = {}) {
  const [ticket, setTicket] = useState<StremioTicket | null>(null);
  const [linked, setLinked] = useState(initialLinked);
  const [checking, setChecking] = useState(active && auto);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const [waitingOnSite, setWaitingOnSite] = useState(false);
  const onLinkedRef = useRef(onLinked);
  onLinkedRef.current = onLinked;
  const mounted = useRef(true);
  const starting = useRef<Promise<StremioTicket> | null>(null);

  useEffect(() => {
    if (!active) return;
    mounted.current = true;
    return () => { mounted.current = false; };
  }, [active]);

  useEffect(() => {
    if (!ticket || !active) return;
    let polling = true;
    let pending = false;
    const check = () => {
      if (pending || document.hidden) return;

      if (Date.now() >= ticket.expiresAt) {
        setTicket(null);
        setMessage(REQUEST_NEW_CODE);
        return;
      }
      pending = true;
      void pollStremioLink().then((status) => {
        if (!polling) return;
        if (status === "linked") {
          setLinked(true);
          setTicket(null);
          setMessage("");
          onLinkedRef.current?.();
        } else if (status === "expired" || status === "idle") {
          setTicket(null);
          setMessage(REQUEST_NEW_CODE);
        } else setMessage("");
      }).catch(() => { if (polling) setMessage("Stremio connection unavailable"); }).finally(() => { pending = false; });
    };
    const timer = window.setInterval(check, 3000);
    window.addEventListener("focus", check);
    document.addEventListener("visibilitychange", check);
    return () => {
      polling = false;
      window.clearInterval(timer);
      window.removeEventListener("focus", check);
      document.removeEventListener("visibilitychange", check);
      void cancelStremioLink().catch(() => {});
    };
  }, [ticket, active]);

  const begin = useCallback(async () => {
    setBusy(true);
    setMessage("");
    setWaitingOnSite(false);
    try {
      starting.current ??= beginStremioLink();
      const next = await starting.current;
      if (mounted.current) setTicket(next);
      else await cancelStremioLink();
    } catch {
      if (mounted.current) setMessage("Stremio connection unavailable");
    } finally {
      starting.current = null;
      if (mounted.current) setBusy(false);
    }
  }, []);
  useEffect(() => {
    if (!active) return;
    let current = true;
    setChecking(auto);
    void stremioStatus().then(({ linked }) => {
      if (!current) return;
      setLinked(linked);
      if (auto && !linked) void begin();
    }).catch(() => { if (current) setMessage("Stremio connection unavailable"); })
      .finally(() => { if (current) setChecking(false); });
    return () => { current = false; };
  }, [active, auto, begin]);
  const disconnect = async () => {
    setBusy(true);
    try {
      await disconnectStremio();
      if (mounted.current) {
        setLinked(false);
        onDisconnected?.();
      }
    } catch {
      if (mounted.current) setMessage("Stremio connection unavailable");
    } finally {
      if (mounted.current) setBusy(false);
    }
  };
  const open = async (url: string) => {
    try {
      await api.openUrl(url);
      if (mounted.current) setWaitingOnSite(true);
      return true;
    } catch {
      if (mounted.current) setMessage("Stremio connection unavailable");
      return false;
    }
  };
  return { ticket, linked, checking, busy, message, expired: message === REQUEST_NEW_CODE, waitingOnSite: !!ticket && waitingOnSite, begin, disconnect, open };
}

export function StremioLink({ onClose, onLinked, onDisconnected, initialLinked, onSync }: {
  onClose: () => void; onLinked?: () => void; onDisconnected?: () => void;
  initialLinked?: boolean; onSync?: (addons: StremioAddon[]) => void;
}) {
  const { ticket, linked, busy, message, waitingOnSite, begin, disconnect, open } = useStremioPairing({ initialLinked, onLinked, onDisconnected });
  const [syncing, setSyncing] = useState(false);
  const [feedback, setFeedback] = useState("");
  const sync = async () => {
    setSyncing(true);
    setFeedback("");
    try {
      const [, addons] = await Promise.all([cinemaAccountLibrary(), stremioAddons()]);
      onSync?.(addons);
    } catch {
      setFeedback(t("The library could not be synchronized"));
    } finally { setSyncing(false); }
  };
  const actions: AccountAction[] = linked
    ? [
      { id: "sync", icon: "sync", label: t(syncing ? "Syncing…" : "Sync now"), run: () => void sync(), pending: syncing },
      { id: "disconnect", icon: "signout", label: t("Sign out"), run: () => void disconnect() },
    ]
    : ticket
      ? [{ id: "open", icon: "signin", label: t("Open Stremio sign-in"), run: () => void open(ticket.link) }]
      : [{ id: "begin", icon: "signin", label: t("Get a sign-in code"), run: () => void begin(), pending: busy }];
  return <AccountCard service="Stremio" title={t(linked ? "Connected account" : "Sign in with your account")}
    intro={t(linked ? "Sync your Stremio library and add-ons." : "Link Stremio to access your library and add-ons.")}
    status={t(linked ? "Connected" : waitingOnSite ? "Waiting for Stremio approval" : "Not signed in")}
    connected={linked} actions={actions} busy={busy || syncing} feedback={message ? t(message) : feedback} onClose={onClose}>
    {ticket && <div className="aster-now-banner"><h2>{ticket.code}</h2><p className="aster-panel-copy">{t("Enter this code on the Stremio sign-in page.")}</p></div>}
  </AccountCard>;
}
