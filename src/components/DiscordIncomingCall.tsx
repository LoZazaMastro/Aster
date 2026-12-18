import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { AnimatePresence } from "motion/react";
import { createPortal } from "react-dom";
import { useEffect, useRef, useState } from "react";
import { api, isTauri } from "../api";
import { openDiscordTab, queueDiscordConversation, refreshDiscordState, voiceListeners } from "../discord";
import { discordApi, DiscordApiFailure, discordErrorCode, discordErrorText } from "../discordData";
import { t } from "../i18n";
import { Layer, useInput, useInputDevice, usePadProfile } from "../input";
import { useNotifications } from "../notifications";
import { DiscordIcon } from "./DiscordParts";
import { GlyphMark } from "./Glyph";
import { useHints } from "./Hints";
import { NotificationBanner } from "./NotificationBanner";
import "./discord-incoming-call.css";

type Signal = { channel: string; ringing: boolean; caller?: string | null; avatar?: string | null; conversation?: string | null; refresh?: boolean };
type Response = "accept" | "decline";
// Local sequence only. A Discord channel, conversation or response never crosses into the display window.
let ringSequence = 0;
let revision = 0;
function publishCall(call: object | null) {
  revision = Math.max(Date.now() * 1000, revision + 1);
  void invoke("notice_overlay_call", { call, revision }).catch(() => api.log("warn", "discord call: overlay unavailable"));
}
const discordChannel = /^\d{16,20}$/;
const incomingDialog = /^ring-[\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12}$/i;

export function DiscordIncomingCall({ inControlCenter, host, onIncoming, onPresence, canAnswer }: {
  inControlCenter?: boolean; host: HTMLDivElement | null; onIncoming: () => void; onPresence: (ringing: boolean) => void; canAnswer: boolean;
}) {
  const priority = inControlCenter ? Layer.update + 14 : Layer.modal + 7;
  const device = useInputDevice();
  const profile = usePadProfile();
  const position = useNotifications(state => state.global.position);
  const [ringing, setRinging] = useState<Signal[]>([]);
  const [pending, setPending] = useState<Response>();
  const [confirmingVoice, setConfirmingVoice] = useState<number>();
  const [error, setError] = useState<{ channel: string; message: string }>();
  const sending = useRef<number | null>(null);
  const theme = useNotifications(state => state.global.theme);
  const call = ringing[0];
  const visibleRing = useRef<{ channel: string; id: number } | null>(null);
  useEffect(() => {
    if (!isTauri) return;
    if (call) {
      if (visibleRing.current?.channel !== call.channel) visibleRing.current = { channel: call.channel, id: ++ringSequence };
      publishCall({ id: visibleRing.current.id, caller: call.caller ?? null, avatar: call.avatar ?? null, theme, position, device, profile,
        pending: pending ?? null, error: error?.channel === call.channel ? error.message : null });
    } else if (visibleRing.current) {
      visibleRing.current = null;
      publishCall(null);
    }
  }, [call, theme, position, device, profile, pending, error]);
  useEffect(() => () => {
    if (visibleRing.current) publishCall(null);
  }, []);
  const channel = call?.channel;
  const currentCall = useRef<Signal | undefined>(undefined);
  const returnFocus = useRef<HTMLElement | null>(null);
  const armed = useRef<string | undefined>(undefined);
  useEffect(() => { currentCall.current = call; }, [call]);
  // Discord may close its ring while accepting. Keep only the audio hold alive,
  // never the banner or its input, until the bounded voice read has settled.
  const hasCall = !!channel || pending === "accept" || confirmingVoice !== undefined;
  useEffect(() => {
    onPresence(hasCall);
    return () => onPresence(false);
  }, [hasCall, onPresence]);

  useEffect(() => {
    if (!isTauri) return;
    let active = true;
    let unlisten: (() => void) | undefined;
    void listen<Signal>("aster-discord-call", ({ payload }) => {
      if (!active || !payload || typeof payload.channel !== "string" || typeof payload.ringing !== "boolean"
        || !(discordChannel.test(payload.channel) || incomingDialog.test(payload.channel))) return;
      if (!payload.refresh) api.log("info", `discord call: event ${payload.ringing ? "ringing" : "ended"}`);
      if (payload.ringing && !payload.refresh) onIncoming();
      setRinging(items => {
        if (!payload.ringing) return items.filter(item => item.channel !== payload.channel);
        if (items.some(item => item.channel === payload.channel)) return items.map(item => item.channel === payload.channel ? payload : item);
        return payload.refresh ? items : [...items, payload];
      });
    }).then(off => { if (active) unlisten = off; else off(); }, () => {
      api.log("warn", "discord call: incoming event listener unavailable");
    });
    return () => { active = false; unlisten?.(); };
  }, [onIncoming]);

  useEffect(() => {
    setError(undefined);
  }, [channel]);
  useEffect(() => {
    const page = host?.ownerDocument;
    const view = page?.defaultView;
    if (!channel || !canAnswer || !host?.isConnected || !page || !view || view.closed) { returnFocus.current = null; return; }
    api.log("info", "discord call: main banner mounted");
    const active = page.activeElement;
    if (returnFocus.current?.ownerDocument !== page) returnFocus.current = null;
    if (active instanceof view.HTMLElement && active !== page.body && !active.closest(".aster-notification-call")) {
      returnFocus.current = active;
    }
    const previous = returnFocus.current;
    // Neither response is selected. Move away from the previous editor or button while it rings.
    const group = host.querySelector<HTMLDivElement>(".aster-notification-call:not([inert]) .aster-discord-call-actions");
    const banner = group?.closest(".aster-notification-call");
    if (page.hasFocus()) group?.focus({ preventScroll: true });
    let containedFocus = page.activeElement === group;
    // Let the input loop sample buttons already down before this call became visible.
    // The loop then owns those presses until release, even across queued calls.
    const frame = view.requestAnimationFrame(() => { armed.current = channel; });
    const trackFocus = (event: FocusEvent) => {
      containedFocus = event.target instanceof view.Node && !!banner?.contains(event.target);
    };
    page.addEventListener("focusin", trackFocus);
    return () => {
      if (!view.closed) view.cancelAnimationFrame(frame);
      armed.current = undefined;
      page.removeEventListener("focusin", trackFocus);
      if (!containedFocus || !previous || view.closed) return;
      view.requestAnimationFrame(() => {
        const active = page.activeElement;
        if (page.hasFocus() && previous.isConnected &&
          (active === page.body || !active || banner?.contains(active))) previous.focus({ preventScroll: true });
      });
    };
  }, [channel, canAnswer, host]);

  // A ring whose end never arrives (the hidden client stopped answering) leaves by itself.
  useEffect(() => {
    if (!channel) return;
    const timer = window.setTimeout(() => {
      api.log("warn", "discord call: ring ended by timeout");
      setRinging(items => items.filter(item => item.channel !== channel));
    }, 180_000);
    return () => window.clearTimeout(timer);
  }, [channel]);

  async function answer(response: Response, fromGame = false) {
    if (!channel || (!canAnswer && !fromGame) || sending.current !== null) return;
    const ticket = visibleRing.current?.id ?? 0;
    sending.current = ticket;
    setPending(response);
    setError(undefined);
    api.log("info", `discord call: ${response} requested`);
    try {
      const applied = await discordApi<boolean>(response === "accept" ? "call-accept" : "call-decline", { channel });
      if (applied && response === "accept") {
        setConfirmingVoice(ticket);
        void refreshDiscordState(false).finally(() => setConfirmingVoice(id => id === ticket ? undefined : id));
      }
      if ((visibleRing.current?.id ?? 0) !== ticket) return;
      if (!applied) throw new DiscordApiFailure("failed");
      api.log("info", `discord call: ${response} confirmed`);
      setRinging(items => items.filter(item => item.channel !== channel));
      if (response === "accept") {
        const latest = currentCall.current;
        const conversation = (latest?.channel === channel ? latest.conversation : undefined) ?? call?.conversation ?? channel;
        if (discordChannel.test(conversation)) queueDiscordConversation(conversation);
        if (!fromGame && !inControlCenter) openDiscordTab();
        voiceListeners.forEach(listener => listener());
      }
    } catch (failure) {
      if ((visibleRing.current?.id ?? 0) !== ticket) return;
      const reason = discordErrorCode(failure);
      api.log("warn", `discord call: ${response} failed reason=${reason}`);
      // Declining asks for the call to leave the screen: when Discord cannot be reached the banner
      // still goes, so the pad is never held by a call nobody can answer.
      if (response === "decline") setRinging(items => items.filter(item => item.channel !== channel));
      else setError({ channel, message: reason === "login" ? t("Sign in to Discord again to answer calls.") : t(discordErrorText(reason)) });
    } finally { if (sending.current === ticket) { sending.current = null; setPending(undefined); } }
  }

  const receive = useRef(answer);
  receive.current = answer;
  useEffect(() => {
    if (!isTauri) return;
    let live = true;
    const subscription = listen<{ id: number; accept: boolean }>("aster-call-response", ({ payload }) => {
      if (!live || !visibleRing.current || payload?.id !== visibleRing.current.id || typeof payload.accept !== "boolean") return;
      void receive.current(payload.accept ? "accept" : "decline", true);
    });
    return () => { live = false; void subscription.then(off => off(), () => {}); };
  }, []);

  const interactive = !!channel && canAnswer && !!host;
  useInput((action, repeat, phase, origin) => {
    const page = host?.ownerDocument;
    if (!host?.isConnected || !page?.hasFocus() || page.hidden) return inControlCenter ? "silent" : false;
    if (!repeat && phase !== "release" && (origin === "interface" || armed.current === channel)) {
      if (action === "a") void answer("accept");
      else if (action === "b") void answer("decline");
    }
    return "silent";
  }, priority, interactive);
  // The call owns both commands and shows them directly on its buttons.
  useHints([], priority, interactive);

  if (!host) return null;
  return createPortal(<AnimatePresence>{channel && canAnswer && <NotificationBanner key={channel}
    theme={theme} tone="info" iconKind="discord" icon={
      call?.avatar ? <img className="aster-discord-caller-avatar" src={call.avatar} alt="" /> : <DiscordIcon name="phone" />}
    title={call?.caller || t("Incoming Discord call")}
    detail={error?.channel === channel ? <span role="alert">{error.message}</span> : call?.caller ? t("Incoming Discord call") : "Discord"} actions={<div className="aster-discord-call-controls">
      <div className="aster-discord-call-actions" role="group" tabIndex={-1}
        aria-label={t("Incoming Discord call")} onMouseDown={(event) => event.preventDefault()}>
        <button type="button" className="aster-small-button" tabIndex={-1} aria-keyshortcuts="Enter" data-call-accept
          disabled={!!pending} aria-busy={pending === "accept"} onClick={() => void answer("accept")}>
          <GlyphMark b="a" compactFace size={1} device={device} profile={profile} />{t("Answer")}
        </button>
        <button type="button" className="aster-small-button" tabIndex={-1} aria-keyshortcuts="Escape" data-call-decline
          disabled={!!pending} aria-busy={pending === "decline"} onClick={() => void answer("decline")}>
          <GlyphMark b="b" compactFace size={1} device={device} profile={profile} />{t("Decline")}
        </button>
      </div>
    </div>} />}</AnimatePresence>, host);
}
