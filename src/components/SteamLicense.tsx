import { useCallback, useEffect, useRef, useState, type KeyboardEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { isTauri } from "../api";
import { useControlCenterPresent } from "../controlCenterWindow";
import { errorText, t } from "../i18n";
import { currentRightStick, dispatch, Layer, useInput } from "../input";
import { AccountCard, type AccountAction } from "./AccountCard";
import { ScopedHintBar } from "./Hints";
import { SetupScroll } from "./SetupScroll";
import "./steam-license.css";

type License = { ticket: number; name: string; text: string; index: number; count: number };
type Notice = License | { ticket: number; closed: true };
const priority = Layer.update + 30;

/** Keep the native ticket alive when switching languages remounts the main surface. */
export function useSteamLicense() {
  const [requests, setRequests] = useState<License[]>([]);
  const close = useCallback((ticket: number) => setRequests(queue => queue.filter(item => item.ticket !== ticket)), []);
  useEffect(() => {
    if (!isTauri) return;
    let disposed = false;
    const subscription = listen<Notice>("steam-license", ({ payload }) => {
      if (disposed) return;
      if ("closed" in payload) return close(payload.ticket);
      setRequests(queue => queue.some(item => item.ticket === payload.ticket) ? queue : [...queue, payload]);
    });
    return () => { disposed = true; void subscription.then(stop => stop()); };
  }, [close]);
  return { request: requests[0], close };
}

export function SteamLicense({ request, paused: panelOpen, close }: {
  request: License; paused: boolean; close: (ticket: number) => void;
}) {
  const { ticket, name, text, index, count } = request;
  const centerPresent = useControlCenterPresent();
  const paused = panelOpen || centerPresent;
  const title = t("License agreement");
  const viewport = useRef<HTMLDivElement>(null);
  const sent = useRef(false);
  const [sending, setSending] = useState<"decline" | "accept" | "always" | null>(null);
  const [error, setError] = useState<string>();
  const busy = sending !== null;
  const readable = !!text.trim();

  const reply = (choice: "decline" | "accept" | "always") => {
    const accepted = choice !== "decline";
    if (paused || sent.current || (accepted && !readable)) return;
    sent.current = true;
    setSending(choice);
    setError(undefined);
    void invoke<void>("steam_license_reply", { ticket, accepted, always: false }).then(() => {
      close(ticket);
    }).catch(reason => {
      sent.current = false;
      setSending(null);
      setError(errorText(reason));
    });
  };
  const actions: AccountAction[] = [
    { id: "decline", icon: "none", label: t("Decline"), pending: sending === "decline", run: () => reply("decline") },
  ];
  if (readable) actions.push(
    { id: "accept", icon: "none", label: t("Accept"), pending: sending === "accept", run: () => reply("accept") },
  );

  // Keep the choice independent of the right stick. Instant deltas avoid restarting
  // the shared scroller's smooth navigation animation every frame.
  useEffect(() => {
    if (paused || busy) return;
    let frame = 0;
    let last = performance.now();
    let fraction = 0;
    const tick = (now: number) => {
      const seconds = Math.min(.05, (now - last) / 1000);
      last = now;
      const { y } = currentRightStick();
      const box = viewport.current;
      if (box && Math.abs(y) > .2 && document.hasFocus()) {
        const speed = Math.sign(y) * ((Math.abs(y) - .2) / .8) ** 1.4;
        fraction += speed * seconds * Math.max(520, box.clientHeight * 1.6);
        const top = Math.trunc(fraction);
        if (top) box.scrollBy({ top, behavior: "instant" });
        fraction -= top;
      } else fraction = 0;
      frame = requestAnimationFrame(tick);
    };
    frame = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(frame);
  }, [paused, busy]);

  useInput((action, repeat, phase) => {
    if (paused || busy || phase === "release" || (repeat && (action === "a" || action === "b"))) return "silent";
    if (action === "up" || action === "down" || action === "r3") {
      const box = viewport.current;
      if (box) {
        const step = box.clientHeight * (action === "r3" ? .8 : .18);
        if (action === "r3" && box.scrollTop + box.clientHeight >= box.scrollHeight - 1) box.scrollTo({ top: 0 });
        else box.scrollBy({ top: action === "up" ? -step : step });
      }
      return "silent";
    }
    return false; // The card owns the two choices, confirmation and Back.
  }, priority + 1, !panelOpen);

  const scrollKeys = (event: KeyboardEvent) => {
    const box = viewport.current;
    if (!box || !["PageUp", "PageDown", "Home", "End"].includes(event.key)) return;
    event.preventDefault();
    event.stopPropagation();
    if (event.key === "Home" || event.key === "End") box.scrollTo({ top: event.key === "Home" ? 0 : box.scrollHeight });
    else box.scrollBy({ top: box.clientHeight * (event.key === "PageUp" ? -.8 : .8) });
  };

  // The animation loops outside the input router only yield while this dialog owns the pad.
  return <div className="steam-license" id={paused ? undefined : "steam-license"} hidden={paused} onKeyDownCapture={scrollKeys}
    onClickCapture={event => { if (event.detail > 1) event.stopPropagation(); }}>
    <AccountCard compact actionsInRow active={!paused} inputPriority={priority} initialAction="decline"
      service={count > 1 ? `Steam · ${title} · ${index}/${count}` : `Steam · ${title}`}
      title={name || "Steam"} actions={actions} busy={busy} feedback={error} onClose={() => reply("decline")}>
      <SetupScroll viewportRef={viewport} label={title} frameClassName="steam-license-body" className="steam-license-text">
        <div dir="auto">{readable ? text : t("Could not verify the license")}</div>
      </SetupScroll>
    </AccountCard>
    {!paused && !busy && <ScopedHintBar items={[["r3", "Scroll", false, false, ["↑↓"]], ["b", "Decline"], ["a", "Select"]]} onAction={dispatch} />}
  </div>;
}
