import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { dismissNativeCurtain, isTauri } from "../api";
import { errorText, t } from "../i18n";
import { Layer, navigationScrollBehavior, useInput } from "../input";
import { useStore } from "../store";
import { AsterIcon } from "./AsterIcon";
import { AsterLoader } from "./AsterLoader";
import { HintBar } from "./Hints";
import { PanelList, type PanelRow } from "./PanelList";
import "./steam-dialog-frame.css";

type Control = { id: number; name: string; kind: "button" | "radio" | "checkbox"; selected: boolean | null; enabled: boolean };
type Prompt = { launch: number; version: number; title: string; text: string[]; controls: Control[] };
type Notice = { id: string; launch: number; phase: "checking" | "proxy" | "fallback" | "closed"; prompt: Prompt | null; responding: boolean };
const priority = Layer.modal + 3;
const cancelLabels = ["cancel", "annulla", "annuler", "abbrechen", "cancelar", "отмена"];

export function SteamDialogFrame({ id, provider = "steam" }: { id: string; provider?: "steam" | "xenia" }) {
  const xenia = provider === "xenia";
  const [notice, setNotice] = useState<Notice | null>(null);
  const [error, setError] = useState<string>();
  const [sending, setSending] = useState(false);
  const [canScrollText, setCanScrollText] = useState(false);
  const textViewport = useRef<HTMLDivElement>(null);
  const inFlight = useRef(false);
  const reduced = useReducedMotion();

  useEffect(() => {
    if (!isTauri) return;
    let stop = () => {};
    let ended = false;
    let received = false;
    void listen<Notice>("game-launch-dialog", ({ payload }) => {
      if (ended || payload.id !== id) return;
      received = true;
      setNotice((before) => before && before.launch > payload.launch ? before : payload);
      setError(undefined);
    }).then((unlisten) => {
      if (ended) { unlisten(); return; }
      stop = unlisten;
      return invoke<Notice | null>(xenia ? "xenia_launch_prompt" : "steam_launch_prompt", { id }).then((current) => {
        if (!ended && !received) setNotice(current);
      });
    }).catch(() => {});
    return () => { ended = true; stop(); };
  }, [id, xenia]);

  const active = notice?.id === id && notice.phase !== "closed";
  const prompt = notice?.phase === "proxy" ? notice.prompt : null;
  const waiting = notice?.phase === "checking";
  const busy = sending || !!notice?.responding || waiting;
  const title = prompt?.title ?? (xenia ? "Xenia" : t("Steam needs your response"));
  const cancel = prompt?.controls.find(({ name, kind, enabled }) =>
    enabled && kind === "button" && cancelLabels.includes(
      name.replace(/\s*\(&.\)\s*$/, "").replace(/&/g, "").trim().replace(/[.…]+$/, "").toLocaleLowerCase()));
  const firstAllowed = cancel ?? prompt?.controls.find(({ enabled }) => enabled);
  const text = prompt?.text.join("\n");

  useLayoutEffect(() => {
    const viewport = textViewport.current;
    if (!active || !viewport) { setCanScrollText(false); return; }
    viewport.scrollTop = 0;
    const measure = () => setCanScrollText(viewport.scrollHeight > viewport.clientHeight + 1);
    measure();
    const resize = new ResizeObserver(measure);
    resize.observe(viewport);
    for (const paragraph of viewport.children) resize.observe(paragraph);
    return () => resize.disconnect();
  }, [active, text]);

  async function perform(command: string, args: Record<string, number>) {
    if (busy || inFlight.current) return;
    inFlight.current = true;
    setSending(true);
    setError(undefined);
    try { await invoke(command, args); }
    catch (reason) { setError(errorText(reason)); }
    finally {
      inFlight.current = false;
      setSending(false);
    }
  }

  const choose = (control: Control) => {
    if (!prompt || !control.enabled) return;
    const args = { launch: prompt.launch, version: prompt.version, controlId: control.id };
    void perform(xenia ? "xenia_launch_respond" : "steam_launch_respond", args);
  };
  const back = () => {
    if (xenia) {
      if (!prompt || sending || inFlight.current) return;
      inFlight.current = true;
      setSending(true);
      void invoke("xenia_launch_cancel", { launch: prompt.launch, version: prompt.version }).then(() => {
        useStore.setState((state) => state.launching?.id === id ? { launching: null } : state);
      }).catch((reason) => setError(errorText(reason))).finally(() => {
        inFlight.current = false;
        setSending(false);
      });
      return;
    }
    if (busy) return;
    if (cancel) { choose(cancel); return; }
    useStore.setState((state) => state.launching?.id === id ? { launching: null } : state);
    void dismissNativeCurtain(id);
  };
  const rows: PanelRow[] = (prompt?.controls ?? []).map((control) => ({
    id: String(control.id), label: xenia ? t(control.name) : control.name,
    pressed: control.kind === "button" ? undefined : !!control.selected,
    disabled: busy || !control.enabled,
    leading: <AsterIcon name={xenia ? "gamepad" : control.kind === "button" ? "steam" : control.selected ? "setupChecklist" : "square"} />,
    run: () => choose(control),
  }));
  if (notice && !waiting && !xenia) rows.push({
    id: "steam-native", label: t("Open the Steam dialog"),
    leading: <AsterIcon name="steam" />,
    detail: notice.phase === "fallback" ? t("Steam needs a response in its own window to continue.") : undefined,
    disabled: busy,
    run: () => void perform("steam_launch_open_native", { launch: notice.launch }),
  });

  useInput((action, repeat) => {
    if (xenia && action === "b" && !repeat) return back();
    if (busy || repeat && (action === "a" || action === "b")) return "silent";
    if (canScrollText && (action === "lt" || action === "rt")) {
      const viewport = textViewport.current;
      if (viewport) viewport.scrollBy({
        top: viewport.clientHeight * (action === "lt" ? -.8 : .8),
        behavior: navigationScrollBehavior(!!reduced),
      });
      return;
    }
    return false;
  }, priority + 1, active);

  return <AnimatePresence>
    {active && <motion.div key="steam-launch-question" className="steam-dialog-shade"
      initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
      transition={{ duration: reduced ? .12 : .25 }}>
      <section className="steam-dialog-frame" role="dialog" aria-modal="true" aria-label={title} aria-busy={busy}>
        <h2>{title}</h2>
        <PanelList key={`${notice.launch}-${notice.phase}`} title={title} rows={rows} embedded themedScroll syncFocus settingsRows entryAnimation={false}
          initialId={firstAllowed ? String(firstAllowed.id) : "steam-native"} inputPriority={priority}
          onClose={back} backLabel={xenia || cancel ? "Cancel" : "Close"}
          extraHints={canScrollText ? [[["lt", "rt"], "Scroll"]] : undefined}>
          {prompt && <div ref={textViewport} className="steam-dialog-text">{xenia
            ? <p>{t("Xenia is for games from your Xbox 360. Its team does not support unauthorized copies. Open the quickstart guide?")}</p>
            : prompt.text.map((text, index) => <p key={index}>{text}</p>)}</div>}
          {busy && <AsterLoader caption={xenia ? t("Waiting for {name}…", { name: "Xenia" })
            : t(waiting ? "Reading the Steam dialog…" : "Waiting for Steam…")} />}
          {error && <p className="steam-dialog-status" role="alert">{error}</p>}
        </PanelList>
        {!busy && <HintBar />}
      </section>
    </motion.div>}
  </AnimatePresence>;
}
