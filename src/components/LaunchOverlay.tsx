import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { playLaunchLanding } from "../launchGesture";
import { useGameAudio } from "../gameMedia";
import { useUserMusicBlocks } from "../userMusicPlayback";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { dismissNativeCurtain, isTauri } from "../api";
import { Layer, onInputOwnerLost, useInput, type Device } from "../input";
import { t } from "../i18n";
import { gameById, useStore } from "../store";
import { installLabel } from "../util";
import { LaunchScene, HIDE_HOLD_MS, hideResidual, type HideHold } from "./LaunchScene";
import { SteamDialogFrame } from "./SteamDialogFrame";
import { AsterIcon } from "./AsterIcon";
import { HintBar } from "./Hints";
import { PanelList } from "./PanelList";

export function LaunchOverlay() {
  const launching = useStore((s) => s.launching);
  const game = gameById(launching?.id ?? null);
  const status = useStore((s) => launching ? s.installs[launching.id] : undefined);
  const managingSteam = !!status && status.state !== "done" && game?.source === "steam";
  const settings = useStore((s) => launching ? s.settings?.aster?.gameMedia?.[launching.id]?.curtain : undefined);
  const masterVolume = useStore((s) => s.settings?.aster?.launchSoundbiteVolume);
  const visible = !!launching && !settings?.hidden;
  const covered = useStore(s => s.overlay === "menu");
  const clientHandoff = visible && launching?.phase === "timeout" && game?.source === "battlenet" && isTauri;
  const starting = visible && launching?.phase === "starting" && !!settings?.track;
  const userMusic = useUserMusicBlocks(starting);
  const reduced = useReducedMotion();
  // Andrea, 11 Dec (E57): the curtain never leaves before the soundbite ends. The native side waits for the
  // length reported here as well as for the close delay; once the game is on screen the sound stops.
  const launchId = launching?.id;
  const transition = launching?.transition;
  const reportLength = useCallback((remainingMs: number) => {
    const current = useStore.getState().launching;
    if (!isTauri || !launchId || current?.id !== launchId || current.transition !== transition ||
      current.phase !== "starting" || current.revealed) return;
    void invoke("launch_curtain_soundbite", { id: launchId, remainingMs: Math.ceil(remainingMs) }).catch(() => {});
  }, [launchId, transition]);
  const [impact, setImpact] = useState<typeof transition>();
  const [failed] = useState(() => () => {
    const current = useStore.getState().launching?.transition;
    if (current?.from && current.hasTrack && performance.now() < current.end) playLaunchLanding();
  });
  useEffect(() => {
    if (!transition) return;
    const timer = window.setTimeout(() => setImpact(transition),
      Math.max(0, transition.started + transition.flightMs - performance.now()));
    return () => window.clearTimeout(timer);
  }, [transition]);
  const atContact = !transition || (impact === transition && transition.hasTrack);
  useGameAudio(settings?.track, starting && atContact && !userMusic && !launching?.revealed && !launching?.page, masterVolume, failed, reportLength);

  const canHide = visible && !covered && launching.phase === "starting" && !launching.revealed;
  const request = launching?.request;
  const [hold, setHold] = useState<HideHold>();
  const pressing = useRef<HideHold | undefined>(undefined);
  const recoil = useRef<{ at: number; elapsed: number } | undefined>(undefined);
  const cancel = useCallback(() => {
    recoil.current = undefined;
    pressing.current = undefined;
    setHold(undefined);
  }, []);
  const release = useCallback((device: Device) => {
    const current = pressing.current;
    if (current?.device !== device) return;
    const at = performance.now();
    recoil.current = { at, elapsed: Math.min(HIDE_HOLD_MS, at - current.started) };
    pressing.current = undefined;
    setHold(undefined);
  }, []);
  const begin = (device: Device) => {
    if (pressing.current) return;
    const now = performance.now();
    const previous = recoil.current;
    const credit = previous ? previous.elapsed * hideResidual(now - previous.at) : 0;
    recoil.current = undefined;
    pressing.current = { device, started: now - credit };
    setHold(pressing.current);
  };

  useLayoutEffect(() => {
    if (!hold || !canHide) return;
    const up = (event: KeyboardEvent) => {
      if (event.key === "Escape") release("keys");
    };
    const stop = onInputOwnerLost(cancel);
    window.addEventListener("keyup", up, true);
    window.addEventListener("blur", cancel);
    document.addEventListener("visibilitychange", cancel);
    // Keep an updated progress message, but never transfer a press to another launch.
    const timer = window.setTimeout(() => {
      const current = useStore.getState().launching;
      if (pressing.current !== hold || !current || current.id !== launchId || current.request !== request ||
          current.transition !== transition || current.phase !== "starting" || current.revealed || document.hidden) return;
      cancel();
      useStore.setState({ launching: null });
      void dismissNativeCurtain(current.id);
    }, Math.ceil(hold.started + HIDE_HOLD_MS - performance.now()));
    return () => {
      stop();
      window.clearTimeout(timer);
      window.removeEventListener("keyup", up, true);
      window.removeEventListener("blur", cancel);
      document.removeEventListener("visibilitychange", cancel);
    };
  }, [hold, canHide, launchId, request, transition, cancel, release]);
  useLayoutEffect(() => { cancel(); }, [launchId, request, transition, canHide, cancel]);
  const dismiss = () => {
    if (!launching || useStore.getState().launching !== launching) return;
    useStore.setState((s) => ({ launching: s.launching === launching ? null : s.launching }));
  };

  useInput((action, repeat, phase, origin, key) => {
    if (action === "b" && !repeat) {
      if (phase === "release") {
        release("pad");
      } else if (canHide && !isTauri) {
        if (origin === "browserPad" && phase === "press") begin("pad");
        else if (key === "Escape") begin("keys");
      } else if (launching?.phase === "timeout" || launching?.phase === "error") return dismiss();
      return "silent";
    }
    return "silent";
  }, Layer.modal, visible && !covered, (action) => !isTauri && canHide && action === "b");

  // Native recovery or the end of the launch released this specific curtain.
  useEffect(() => {
    if (!isTauri) return;
    let stop = () => {};
    let ended = false;
    void listen<string | null>("game-launch-dismiss", ({ payload }) => useStore.setState((s) => ({
      launching: payload == null || s.launching?.id === payload ? null : s.launching,
    })))
      .then((unlisten) => { if (ended) unlisten(); else stop = unlisten; });
    return () => { ended = true; stop(); };
  }, []);

  // A launcher's own window is in use: the sound ends, the scene waits underneath for the game.
  useEffect(() => {
    if (!isTauri) return;
    let stop = () => {};
    let ended = false;
    void listen<string>("game-launch-page", ({ payload }) => useStore.setState((s) => ({
      launching: s.launching?.id === payload ? { ...s.launching, page: true } : s.launching,
    })))
      .then((unlisten) => { if (ended) unlisten(); else stop = unlisten; });
    return () => { ended = true; stop(); };
  }, []);

  useEffect(() => {
    if (!launching || launching.phase === "starting" || clientHandoff) return;
    const delay = !visible ? 0 : launching.phase === "started" ? 540 : 4300;
    const timer = window.setTimeout(() => useStore.setState((s) => ({
      launching: s.launching === launching ? null : s.launching,
    })), delay);
    return () => clearTimeout(timer);
  }, [launching, visible, clientHandoff]);

  // Never a hard cut: the curtain fades away whether it ends by itself or is dismissed with B.
  const shown = !!launching && !!game && visible;
  // The native fade has finished. Keep the backdrop under the panel while the
  // watcher confirms the game, without replaying the title or hiding dialogs.
  const released = launching?.revealed && (launching.phase === "starting" || launching.phase === "started");
  return <AnimatePresence>
    {shown && <motion.div key={game.id} className="launch-fade" data-released={released || undefined} inert={covered} initial={{ opacity: 1 }} exit={{ opacity: 0 }}
      transition={{ duration: reduced ? .2 : .55, ease: [.4, 0, .2, 1] }}>
      {!clientHandoff && !released && <LaunchScene game={game} settings={settings} covered={covered} phase={launching.phase} transition={transition} hold={canHide ? launching.hideHold ?? hold : undefined}
        message={managingSteam && status ? installLabel(status) : launching.message} />}
      {(game.source === "steam" || game.emulationPlatform === "xbox360") && launching.phase === "starting" &&
        <SteamDialogFrame id={game.id} provider={game.source === "steam" ? "steam" : "xenia"} />}
      {clientHandoff && <BattleNetLaunchHandoff id={game.id} dismiss={dismiss} reduced={!!reduced} />}
    </motion.div>}
  </AnimatePresence>;
}

function BattleNetLaunchHandoff({ id, dismiss, reduced }: { id: string; dismiss: () => void; reduced: boolean }) {
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const pending = useRef(false);
  const title = t("Aster didn’t detect the game window");
  async function open() {
    if (pending.current) return;
    pending.current = true;
    setBusy(true);
    setFailed(false);
    try {
      if (await invoke<boolean>("focus_battlenet_launch_client", { id })) dismiss();
      else setFailed(true);
    } catch { setFailed(true); }
    finally { pending.current = false; setBusy(false); }
  }
  return <motion.div className="steam-dialog-shade launch-client-handoff" initial={{ opacity: 0 }} animate={{ opacity: 1 }}
    transition={{ duration: reduced ? .12 : .25 }}>
    <section className="steam-dialog-frame" role="dialog" aria-modal="true" aria-label={title} aria-busy={busy}>
      <h2>{title}</h2>
      <PanelList title={title} rows={[{ id: "client", label: t("Open client"), detail: "Battle.net",
        leading: <AsterIcon name="gamepad" />, disabled: busy, run: () => void open() }]}
        embedded themedScroll syncFocus settingsRows entryAnimation={false} inputPriority={Layer.modal + 3} onClose={dismiss} backLabel="Close">
        {failed && <p className="steam-dialog-status" role="alert">{t("The client window is unavailable")}</p>}
      </PanelList>
      <HintBar />
    </section>
  </motion.div>;
}
