import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { t } from "../i18n";
import { musicProviders } from "../musicProviders";
import { sound } from "../sound";
import { spotifyWebDisconnect, authorizeSpotifyPlayback, spotifyWebStatus, cancelSpotifyPairing, disconnectSpotifyConnect, openSpotifyNetworkPermission, pairSpotifyConnect, spotifyConnectStatus, type SpotifyConnectStatus } from "../spotifyConnect";
import { disconnectYouTubeMusic, youtubeMusicCancel, youtubeMusicStart, youtubeMusicStatus, youtubeMusicVerify, type YouTubeMusicPhase } from "../youtubeMusic";
import { AccountCard, type AccountAction } from "./AccountCard";
import { MusicConnectionArtwork, MusicConnectionSteps, musicConnectionCopy, type MusicConnectionProvider } from "./MusicConnectionGuide";

const messages: Record<string, string> = {
  "connection-timeout": "Spotify took too long to respond",
  "pairing-timeout": "Pairing expired",
  "credential-storage": "Could not save the Spotify pairing",
  discovery: "Could not advertise Aster on this network",
  authentication: "Spotify did not authorize this receiver",
  "premium-required": "Spotify Connect in Aster requires Spotify Premium",
  disconnected: "Spotify disconnected",
};

type Props = {
  provider: MusicConnectionProvider;
  startPairing?: boolean;
  forceSignIn?: boolean;
  completion?: "open" | "stay" | "manage";
  onConnected?: () => void;
  onClose: () => void;
};

function useConnectionFeedback(connected: boolean | undefined, completion: Props["completion"], onConnected: Props["onConnected"]) {
  const callback = useRef(onConnected);
  const reported = useRef(false);
  const played = useRef(false);
  const [wasDisconnected, setWasDisconnected] = useState(false);
  callback.current = onConnected;

  useEffect(() => {
    if (connected === undefined) return;
    if (!connected) {
      reported.current = false;
      played.current = false;
      setWasDisconnected(true);
      return;
    }
    if (wasDisconnected && !played.current) {
      played.current = true;
      sound.success();
    }
    const finish = () => {
      if (reported.current) return;
      reported.current = true;
      callback.current?.();
    };
    if (wasDisconnected && completion === "open") {
      const timer = window.setTimeout(finish, 950);
      return () => window.clearTimeout(timer);
    }
    finish();
  }, [connected, completion, wasDisconnected]);

  return connected ? <span className={`music-connection-check${wasDisconnected ? " is-animated" : ""}`} aria-hidden="true">
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.8" strokeLinecap="round" strokeLinejoin="round">
      <path pathLength="1" d="m5.5 12 4.3 4.3 8.7-8.7" />
    </svg>
  </span> : undefined;
}

export function MusicAccount(props: Props) {
  const account = props.provider === "spotify" ? <SpotifyAccount {...props} /> : <YouTubeAccount {...props} />;
  const host = document.querySelector(".app.has-setup .setup") ?? document.querySelector(".app") ?? document.body;
  return createPortal(account, host);
}

function SpotifyAccount({ startPairing = false, completion = "manage", onConnected, onClose }: Props) {
  const [status, setStatus] = useState<SpotifyConnectStatus | null | undefined>(undefined);
  const [feedback, setFeedback] = useState<string>();
  const [busy, setBusy] = useState(false);
  const [preparing, setPreparing] = useState(startPairing);
  const revision = useRef(0);
  const start = useRef(startPairing);
  const [webLinked, setWebLinked] = useState<boolean>();
  useEffect(() => { let live = true; void spotifyWebStatus().then(value => { if (live) setWebLinked(value); }); return () => { live = false; }; }, []);

  useEffect(() => {
    let active = true;
    const refresh = () => {
      const before = revision.current;
      void spotifyConnectStatus().then((value) => {
        if (active && revision.current === before) setStatus(value);
      });
    };
    refresh();
    const timer = window.setInterval(refresh, 900);
    return () => { active = false; window.clearInterval(timer); };
  }, []);

  const command = async (read: () => Promise<SpotifyConnectStatus | null>, failure: string) => {
    revision.current++;
    setBusy(true);
    setFeedback(undefined);
    try {
      setStatus(await read());
    } catch {
      setFeedback(t(failure));
    } finally {
      revision.current++;
      setBusy(false);
    }
  };
  const pending = status?.state === "discovering" || status?.state === "connecting";
  const connected = status?.state === "connected";
  const networkPermission = status?.error === "network-permission";
  const pairingFailed = status?.error === "pairing-timeout" || status?.error === "discovery";
  useEffect(() => {
    if (status === undefined || !start.current) return;
    start.current = false;
    if (!networkPermission && (status?.state === "idle" || status?.state === "error")) {
      void command(pairSpotifyConnect, "Could not connect Spotify").finally(() => setPreparing(false));
    } else setPreparing(false);
  }, [status, networkPermission]);
  const signedIn = connected;
  const checked = webLinked !== undefined && status !== undefined;
  const statusMark = useConnectionFeedback(signedIn || checked ? signedIn : undefined, completion, onConnected);
  const error = status?.error && !networkPermission ? t(messages[status.error] ?? "Could not connect Spotify") : undefined;
  const actions: AccountAction[] = [];

  const close = () => {
    start.current = false;
    if (pending || preparing) void cancelSpotifyPairing();
    onClose();
  };
  if (pending || preparing) {
    actions.push({
      id: "cancel-pairing", icon: "cancel", label: t("Cancel pairing"),
      run: () => startPairing ? close() : void command(async () => {
        await cancelSpotifyPairing();
        return spotifyConnectStatus();
      }, "Could not connect Spotify"),
    });
  } else if (networkPermission) {
    actions.push({ id: "permissions", icon: "signin", label: t("Open Windows network permissions"), run: () => {
      setFeedback(undefined);
      void openSpotifyNetworkPermission().catch(() => setFeedback(t("Could not open Windows network permissions")));
    } }, { id: "receiver", icon: "sync", label: t("Retry"), run: () => void command(pairSpotifyConnect, "Could not connect Spotify") });
  } else if (status && !connected) {
    actions.push({
      id: "receiver", icon: "signin", label: t(startPairing ? "Retry" : "Pair with Spotify Connect"),
      run: () => void command(pairSpotifyConnect, "Could not connect Spotify"),
    });
  } else if (status === null) {
    actions.push({ id: "retry", icon: "sync", label: t("Retry"),
      run: () => void command(async () => {
        const current = await spotifyConnectStatus();
        return startPairing && (current?.state === "idle" || current?.state === "error") ? pairSpotifyConnect() : current;
      }, "Could not connect Spotify") });
  }
  if (pairingFailed && !preparing) {
    actions.push({ id: "permissions", icon: "signin", label: t("Open Windows network permissions"), run: () => {
      setFeedback(undefined);
      void openSpotifyNetworkPermission().catch(() => setFeedback(t("Could not open Windows network permissions")));
    } });
  }
  const signIn: AccountAction = { id: "web", icon: "signin", label: t(completion === "manage" ? "Sign in" : "Sign in with Spotify"), run: async () => {
    setBusy(true);
    setFeedback(undefined);
    try { await authorizeSpotifyPlayback(); setWebLinked(await spotifyWebStatus()); setStatus(await spotifyConnectStatus()); }
    catch {
      const current = await spotifyConnectStatus();
      setStatus(current);
      if (current?.error !== "premium-required") setFeedback(t("Could not connect Spotify"));
    } finally { setBusy(false); }
  } };
  const disconnect: AccountAction = { id: "disconnect", icon: "signout", label: t("Disconnect Spotify"),
    run: () => void command(async () => {
      if (webLinked) { await spotifyWebDisconnect(); setWebLinked(false); }
      return connected || status?.saved ? disconnectSpotifyConnect() : status ?? null;
    }, "Could not disconnect Spotify") };
  if (!connected) actions.unshift(signIn);
  const visibleActions = completion === "manage" ? signedIn ? [disconnect] : checked ? [signIn] : [] : signedIn ? [] : actions;
  const statusText = signedIn ? "Connected"
    : status?.state === "discovering" ? "Ready to pair"
    : status?.state === "connecting" ? "Connecting"
    : preparing || !checked ? "Checking connection…"
    : networkPermission ? "Network permission required"
    : status === null ? "Spotify Connect is unavailable"
    : "Not connected";

  return <AccountCard service={musicProviders.spotify.label} title={t(musicConnectionCopy.spotify.title)}
    intro={t(musicConnectionCopy.spotify.intro)} artwork={<MusicConnectionArtwork provider="spotify" />}
    instructions={!webLinked && !connected && <MusicConnectionSteps provider="spotify" />}
    status={t(statusText)} statusMark={statusMark} connected={signedIn} busy={busy}
    feedback={feedback ?? error} actions={visibleActions}
    backHint={!connected || completion !== "open"} onClose={close}>
    {!connected && (networkPermission || pending || preparing) &&
      <p className="keyflow-note">{t(networkPermission
        ? "Allow Aster through Windows Firewall on your local network, then retry here."
        : "If Windows asks, allow Aster to access your trusted network.")}</p>}
  </AccountCard>;
}

const googleStatus: Record<YouTubeMusicPhase, string> = {
  idle: "Not connected",
  waiting: "Waiting for Google sign-in…",
  verifying: "Verifying YouTube Music sign-in…",
  connected: "Connected",
  closed: "YouTube Music is still signed out",
  consent: "Complete the Google step to browse YouTube Music",
  timedOut: "Google sign-in timed out",
  failed: "Could not connect YouTube Music",
};

function YouTubeAccount({ startPairing = false, forceSignIn = false, completion = "manage", onConnected, onClose }: Props) {
  const [phase, setPhase] = useState<YouTubeMusicPhase>();
  const [busy, setBusy] = useState(false);
  const autoStart = useRef(startPairing);
  const starting = useRef(false);
  const checking = useRef(false);
  const pending = phase === "waiting" || phase === "verifying";
  const connected = phase === "connected";
  useEffect(() => {
    if (autoStart.current || starting.current || busy || (phase !== undefined && !pending)) return;
    let live = true;
    const refresh = () => {
      if (checking.current || starting.current) return;
      checking.current = true;
      void youtubeMusicStatus().then(({ phase }) => {
        if (live) setPhase(phase);
      }, () => { if (live) setPhase("failed"); }).finally(() => { checking.current = false; });
    };
    refresh();
    const poll = pending ? window.setInterval(refresh, 850) : undefined;
    window.addEventListener("focus", refresh);
    return () => { live = false; window.clearInterval(poll); window.removeEventListener("focus", refresh); };
  }, [busy, pending, phase]);
  const statusMark = useConnectionFeedback(phase === undefined ? undefined : connected, completion, onConnected);
  const confirm = async (verify = false) => {
    if (starting.current) return;
    starting.current = true;
    setBusy(true);
    try { setPhase((await (verify ? youtubeMusicVerify() : youtubeMusicStart())).phase); }
    catch { setPhase("failed"); }
    finally { starting.current = false; setBusy(false); }
  };
  const startAutomatically = async () => {
    if (!autoStart.current) return;
    autoStart.current = false;
    if (!forceSignIn) {
      starting.current = true;
      setBusy(true);
      try {
        const current = await youtubeMusicStatus();
        if (current.phase === "connected" || current.phase === "verifying") {
          setPhase(current.phase);
          return;
        }
      } catch {
        // Let the interactive attempt report the failure.
      } finally {
        starting.current = false;
        setBusy(false);
      }
    }
    void confirm();
  };
  const close = () => {
    autoStart.current = false;
    if (pending) void youtubeMusicCancel().catch(() => {});
    onClose();
  };
  const verifyAction: AccountAction = { id: "verify", icon: "sync", label: t("Verify sign-in"), run: () => void confirm(true) };
  const actions: AccountAction[] = phase === undefined ? [] : connected ? [
    { id: "done", icon: "signin", label: t("Continue"), run: close },
    ...(completion === "manage" ? [{ id: "unlink", icon: "signout" as const, label: t("Disconnect"), run: async () => {
      setBusy(true);
      try { setPhase((await disconnectYouTubeMusic()).phase); } catch { setPhase("failed"); } finally { setBusy(false); }
    } }] : []),
  ] : pending ? [
    ...(phase === "waiting" ? [verifyAction] : []),
    { id: "cancel", icon: "cancel", label: t("Cancel"), run: close },
  ] : [
    { id: "google", icon: phase === "idle" ? "signin" : "sync", label: t(phase === "idle" ? "Sign in with Google" : "Retry"), run: () => void confirm() },
  ];
  return <AccountCard service={musicProviders.youtubeMusic.label} title={t(musicConnectionCopy.youtubeMusic.title)}
    intro={t(musicConnectionCopy.youtubeMusic.intro)} artwork={<MusicConnectionArtwork provider="youtubeMusic" />}
    status={t(phase ? googleStatus[phase] : "Checking connection…")} statusMark={statusMark}
    connected={connected} busy={busy || phase === "verifying"}
    actions={connected && completion === "open" ? [] : actions} backHint={!connected || completion !== "open"}
    onEntered={() => void startAutomatically()} onClose={close}>
    {phase === "waiting" &&
      <p className="keyflow-note">
        {t("The account window closes when Aster recognizes your YouTube Music account.")}
        {" "}{t("If Google offers passkey sign-in, you can scan its QR code with your phone.")}
      </p>}
  </AccountCard>;
}
