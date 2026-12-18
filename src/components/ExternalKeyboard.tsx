import { syncNativePadIdentity } from "../nativePadIdentity";
import { useEffect, useRef, useState, type CSSProperties } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { motion, useReducedMotion } from "motion/react";
import { languageReady, loadLanguage, setLanguage } from "../i18n";
import { dispatch, Layer, setPadHaptics, useInput, type Action, type PadPhase } from "../input";
import { DEFAULT_SOUND_VOLUME, setSoundEnabled, setSoundVolume, warmUpSound, wakeSound } from "../sound";
import { ScopedHintBar, type Hint } from "./Hints";
import { KEYBOARD_HINTS, useKeyboard } from "./Keyboard";
import "./external-keyboard.css";

type Session = { token: number; language?: string; theme?: string; accent?: string; top?: boolean;
  sounds?: boolean; interfaceSoundsVolume?: number | null; padHaptics?: boolean };
type KeyboardInput = Action | { action: Action; repeat?: boolean; phase?: PadPhase | "start" | "end" };

function KeyboardOverlay({ session, onClose }: { session: Session; onClose: () => void }) {
  const field = useRef<HTMLInputElement>(null);
  const reduced = useReducedMotion();
  const closing = useRef(false);
  const writes = useRef(Promise.resolve<unknown>(undefined));
  const send = (action: "text" | "backspace" | "left" | "right", text?: string) => {
    if (closing.current) return;
    writes.current = writes.current.then(() => invoke("external_keyboard_key", { token: session.token, action, text })).catch(() => {});
  };
  const close = () => {
    if (closing.current) return;
    closing.current = true;
    void writes.current.then(() => invoke("external_keyboard_close", { token: session.token })).catch(() => {}).finally(onClose);
  };
  const keyboard = useKeyboard({
    field, value: "", onChange: () => {}, onDone: close,
    external: {
      edit: (text, backspace) => send(backspace ? "backspace" : "text", backspace ? undefined : text),
      moveCaret: (forward) => send(forward ? "right" : "left"),
    },
  });
  // This non-activating WebView receives SDL events directly. Route them through
  // Aster's normal feedback path without starting another gamepad reader.
  useInput((action, repeat, phase) => {
    if (closing.current) return "silent";
    if (phase !== "release" && !keyboard.choosingVariant && (action === "b" || action === "menu")) return close();
    return keyboard.handle(action, repeat, phase);
  }, Layer.modal);
  useEffect(() => {
    let live = true;
    const input = listen<KeyboardInput>("aster-external-keyboard-input", ({ payload }) => {
      if (!live || closing.current) return;
      const { action, repeat, phase } = typeof payload === "string" ? { action: payload } : payload;
      dispatch(action, repeat, "nativePad", phase === "start" ? "press" : phase === "end" ? "release" : phase);
    }, { target: "external-keyboard" });
    return () => { live = false; void input.then((off) => off(), () => {}); };
  }, []);
  const hints: Hint[] = KEYBOARD_HINTS.map((hint) => hint[0] === "menu" ? ["menu", "Done"] : hint);
  return <motion.div className="aster-external-keyboard-panel" initial={reduced ? false : { opacity: 0, y: session.top ? -14 : 14 }}
    animate={{ opacity: 1, y: 0 }} transition={{ duration: reduced ? 0 : .2 }}>
    {keyboard.view(true)}
    <ScopedHintBar items={[...hints, ["b", "Back"]]} onAction={(action) => dispatch(action)} />
  </motion.div>;
}

export function ExternalKeyboard() {
  useEffect(() => syncNativePadIdentity("external-keyboard"), []);
  const [session, setSession] = useState<Session | null>(null);
  useEffect(() => {
    let live = true;
    const update = (next: Session | null) => {
      if (!live) return;
      if (next) {
        setLanguage(next.language ?? "");
        setPadHaptics(next.padHaptics !== false);
        setSoundEnabled(next.sounds !== false);
        setSoundVolume(next.interfaceSoundsVolume ?? DEFAULT_SOUND_VOLUME);
        if (next.sounds !== false && next.interfaceSoundsVolume !== 0) { wakeSound(); warmUpSound(); }
      } else setSoundEnabled(false);
      setSession(next);
      // A language loaded on demand: draw the same session again once its strings arrive.
      if (next && !languageReady(next.language ?? "")) void loadLanguage(next.language).then(() => {
        if (!live) return;
        setLanguage(next.language ?? "");
        setSession((current) => current?.token === next.token ? { ...current } : current);
      });
    };
    const event = listen<Session | null>("aster-external-keyboard-session", ({ payload }) => update(payload), { target: "external-keyboard" });
    void event.then(() => invoke<Session | null>("external_keyboard_session")).then(update, () => {});
    return () => { live = false; void event.then((off) => off(), () => {}); };
  }, []);
  const accent = session?.accent && /^#[0-9a-f]{6}$/i.test(session.accent) ? session.accent : undefined;
  return session && <div className={`app aster-external-keyboard aster-${session.theme === "light" ? "light" : "dark"}`}
    data-edge={session.top ? "top" : "bottom"}
    style={accent ? { "--accent": accent } as CSSProperties : undefined}>
    <KeyboardOverlay key={session.token} session={session} onClose={() => setSession((current) => current?.token === session.token ? null : current)} />
  </div>;
}
