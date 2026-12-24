import { useEffect, useState, type CSSProperties, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { languageReady, loadLanguage, setLanguage, t } from "../i18n";
import { usePadFamily } from "../input";
import { syncNativePadIdentity } from "../nativePadIdentity";
import { Glyph, type Button } from "./Glyph";
import "./app-hints.css";

type State = {
  visible: boolean; full: boolean; browser: boolean; configuration: boolean; manual: boolean; offer: boolean; pending: boolean;
  /** The pad's mouse and keyboard turned on with the shortcut, over any program. */
  mouse: boolean;
  /** View, or a press of the touchpad, opens Aster's keyboard here. */
  keyboard: boolean;
  language?: string; theme?: string; accent?: string | null;
};

/** A stick, or a press of one: the pad's own name for it, in the shape of the other round buttons. */
function Stick({ name }: { name: string }) {
  return <span className="glyph round" style={{ "--g": 1 } as CSSProperties} data-input-glyph=""><span style={{ fontSize: "82%" }}>{name}</span></span>;
}

/**
 * Andrea, 14 Dec: the buttons that drive an app or a web page, at the bottom of it. They fade after 2.5 s
 * without a press; L3 shows them all, R3 turns them off. The pad thread decides when; this page only draws.
 */
export function AppHints() {
  useEffect(() => syncNativePadIdentity("app-hints"), []);
  const family = usePadFamily();
  const [state, setState] = useState<State | null>(null);
  useEffect(() => {
    let live = true;
    let latest: State | null = null;
    const update = (next: State) => {
      if (!live) return;
      latest = next;
      setLanguage(next.language ?? "");
      setState(next);
      // A language loaded on demand: show the same state again once its strings arrive.
      if (!languageReady(next.language ?? "")) void loadLanguage(next.language).then(() => {
        if (!live || latest !== next) return;
        setLanguage(next.language ?? "");
        setState({ ...next });
      });
    };
    let received = false;
    const event = listen<State>("aster-app-hints", ({ payload }) => {
      received = true;
      update(payload);
    }, { target: "app-hints" });
    void event.then(() => invoke<State>("app_hints_state")).then((initial) => {
      if (!received) update(initial);
    }, () => {});
    return () => { live = false; void event.then((off) => off(), () => {}); };
  }, []);
  if (!state) return null;
  const playstation = family === "playstation";
  const pad = (button: Button) => <Glyph b={button} device="pad" />;
  const stick = (left: boolean, press: boolean) => <Stick name={(left ? "L" : "R") + (press ? "3" : playstation ? "" : "S")} />;
  const short: [string, ReactNode, string][] = state.pending ? [
    ["pending", null, t("Waiting for Windows authorization…")],
  ] : state.offer ? [
    ["y", pad("y"), t("Enable controls")],
  ] : state.manual ? [
    ["manual", null, t("Use a mouse or keyboard for this window.")],
  ] : [
    ["ls", stick(true, false), t("Mouse")],
    ["rs", stick(false, false), t("Scroll")],
    ["a", pad("a"), t("Click")],
    ["b", pad("b"), state.configuration || state.mouse ? "Esc" : t("Back / Exit")],
    ...(state.keyboard ? [["view", pad("view"), t("Keyboard")] as [string, ReactNode, string]] : []),
    ["l3", stick(true, true), state.full ? t("Fewer buttons") : t("Show buttons")],
    // Over a game these stay until R3 hides them, so its button is always in view.
    ...(state.mouse && !state.full ? [["r3", stick(false, true), t("Hide hints")] as [string, ReactNode, string]] : []),
  ];
  const more: [string, ReactNode, string][] = state.configuration ? [
    ["x", pad("x"), t("Right click")],
    ["dpad", pad("dpad"), t("Arrow keys")],
    ["menu", pad("menu"), "Enter"],
    ["y", pad("y"), "Esc"],
    ["r3", stick(false, true), t("Hide hints")],
  ] : [
    ["x", pad("x"), t("Right click")],
    ["lb", pad("lb"), t("Previous page")],
    ["rb", pad("rb"), t("Next page")],
    ["dpad", pad("dpad"), t("Arrow keys")],
    ["menu", pad("menu"), "Enter"],
    ["y", pad("y"), "Esc"],
    ["volume", <>{pad("lt")}{pad("rt")}</>, t("Volume")],
    ["r3", stick(false, true), t("Hide hints")],
  ];
  const accent = state.accent && /^#[0-9a-f]{6}$/i.test(state.accent) ? state.accent : undefined;
  // The key glyphs always sit on the black fade, even when Aster uses the light theme.
  return <div className="app aster-app-hints aster-dark"
    data-visible={state.visible || undefined} style={accent ? { "--accent": accent } as CSSProperties : undefined}>
    <div className="app-hints-band">
      {state.full && !state.manual && !state.offer && <div className="hintbar app-hints-row" data-fit="">
        <div className="hint-group">{more.map(([id, glyph, text]) => <span className="hint" key={id}>{glyph}{text}</span>)}</div>
      </div>}
      <div className="hintbar app-hints-row" data-fit="">
        <div className="hint-group">{short.map(([id, glyph, text]) => <span className="hint" key={id}>{glyph}{text}</span>)}</div>
      </div>
    </div>
  </div>;
}
