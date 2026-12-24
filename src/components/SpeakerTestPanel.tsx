import { useStore } from "../store";
import { patchAster } from "../aster";
import { sliderSound } from "../sound";
import { useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { t } from "../i18n";
import { Layer, useInput, type Action } from "../input";
import { sliderJump } from "../rightStick";
import { useHints } from "./Hints";
import { LAYOUT_UNSUPPORTED, playSpeakerTest, setSpeakerTestVolume, SPEAKERS, stopSpeakerTest, type Layout } from "./controlCenterAudio";
import { SpeakerRoom } from "./SpeakerRoom";
import { PreferenceDropdown } from "./PreferenceDropdown";

const layouts = [2, 6, 8] as const;
const layoutNames = { 2: "Stereo", 6: "5.1", 8: "7.1" };
const sounds = ["Tone", "Pulse", "Chime"] as const;

type Direction = Extract<Action, "left" | "right" | "up" | "down">;
const isDirection = (action: Action): action is Direction =>
  action === "left" || action === "right" || action === "up" || action === "down";
const isSpeaker = (node: HTMLElement) => node.dataset.speakerTarget?.startsWith("speaker:") === true;
const targetControl = (node: HTMLElement) => node.querySelector<HTMLElement>("[aria-haspopup=listbox]") ?? node;

function centerOf(node: HTMLElement) {
  const position = node.querySelector(".cc-speaker-node-mark") ?? targetControl(node);
  const bounds = position.getBoundingClientRect();
  return { x: bounds.left + bounds.width / 2, y: bounds.top + bounds.height / 2 };
}

export function closestInDirection(current: HTMLElement, nodes: HTMLElement[], direction: Direction, minimum: number) {
  const center = centerOf(current);
  const horizontal = direction === "left" || direction === "right";
  const sign = direction === "left" || direction === "up" ? -1 : 1;
  let closest: HTMLElement | undefined;
  let best = Infinity;
  for (const node of nodes) {
    if (node === current) continue;
    const candidate = centerOf(node);
    const dx = candidate.x - center.x;
    const dy = candidate.y - center.y;
    const forward = (horizontal ? dx : dy) * sign;
    if (forward < minimum) continue;
    const distance = forward + Math.abs(horizontal ? dy : dx) * 2.2;
    if (distance < best) {
      best = distance;
      closest = node;
    }
  }
  return closest;
}

function nextTarget(page: HTMLElement, current: HTMLElement, nodes: HTMLElement[], direction: Direction) {
  const room = page.querySelector(".cc-speaker-room")?.getBoundingClientRect();
  const controls = page.querySelector(".cc-speaker-controls")?.getBoundingClientRect();
  if (!room || !controls) return undefined;
  const inRoom = isSpeaker(current);
  const stacked = controls.top >= room.bottom - 2;
  const minimum = Math.max(8, room.width * .012);
  const other = () => closestInDirection(current, nodes.filter((node) => isSpeaker(node) !== inRoom), direction, minimum);
  if (!inRoom && !stacked && (direction === "left" || direction === "right")) {
    return direction === "left" ? other() : undefined;
  }
  const same = closestInDirection(current, nodes.filter((node) => isSpeaker(node) === inRoom), direction, minimum);
  if (same) return same;
  const cross = inRoom ? (stacked ? "down" : "right") : (stacked ? "up" : "left");
  return direction === cross ? other() : undefined;
}

export function SpeakerTestPanel({ back, priority = Layer.modal + 2 }: { back: () => void; priority?: number }) {
  const prefs = useStore(state => state.settings?.aster);
  const layout = layouts.find(value => value === prefs?.speakerTestLayout) ?? 2;
  const sound = sounds.find(value => value === prefs?.speakerTestSound) ?? "Chime";
  const volume = Math.max(0, Math.min(100, Math.round(prefs?.speakerTestVolume ?? 100)));
  const persist = (patch: Parameters<typeof patchAster>[0]) => {
    void patchAster(patch).catch(() => setError("Could not save settings"));
  };
  const [focused, setFocused] = useState("speaker:0");
  const [editingVolume, setEditingVolume] = useState(false);
  const [openPicker, setOpenPicker] = useState<"layout" | "sound" | null>(null);
  const [optionFocus, setOptionFocus] = useState("");
  const [playing, setPlaying] = useState<number | null>(null);
  const sequenceRequested = useRef(false);
  const [sequencing, setSequencing] = useState(false);
  const [error, setError] = useState("");
  const page = useRef<HTMLElement>(null);
  const revision = useRef(0);

  useLayoutEffect(() => {
    const stopWhenHidden = () => {
      if (!document.hidden) return;
      revision.current++;
      sequenceRequested.current = false;
      stopSpeakerTest();
      setPlaying(null);
      setSequencing(false);
    };
    document.addEventListener("visibilitychange", stopWhenHidden);
    return () => {
      document.removeEventListener("visibilitychange", stopWhenHidden);
      revision.current++;
      stopSpeakerTest();
    };
  }, []);
  useLayoutEffect(() => {
    if (openPicker) return;
    const node = page.current?.querySelector<HTMLElement>(`[data-speaker-target="${focused}"]`);
    if (!node) return;
    const target = targetControl(node);
    if (target !== document.activeElement) target.focus({ preventScroll: true });
    target.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [focused, openPicker]);

  const speakers = SPEAKERS[layout];
  const stop = () => {
    sequenceRequested.current = false;
    revision.current++;
    stopSpeakerTest();
    setPlaying(null);
    setSequencing(false);
  };
  const changeLayout = (next: Layout) => {
    stop();
    setError("");
    persist({ speakerTestLayout: next });
  };
  const fields = [
    { id: "layout", label: t("Speaker layout"), value: String(layout),
      options: layouts.map((value) => ({ id: String(value), label: t(layoutNames[value]) })),
      change: (id: string) => { const value = layouts.find((choice) => String(choice) === id); if (value) changeLayout(value); } },
    { id: "sound", label: t("Test sound"), value: sound,
      options: sounds.map((value) => ({ id: value, label: t(value) })),
      change: (id: string) => { const value = sounds.find((choice) => choice === id); if (value) persist({ speakerTestSound: value }); } },
  ] as const;
  const activeField = fields.find(({ id }) => id === openPicker);
  const dismissPicker = () => { setOpenPicker(null); return "silent" as const; };
  const showPicker = (field: (typeof fields)[number]) => {
    if (openPicker === field.id) return dismissPicker();
    setFocused(field.id);
    setEditingVolume(false);
    setOptionFocus(field.value);
    setOpenPicker(field.id);
    return "silent" as const;
  };
  const selectOption = (field: (typeof fields)[number], id: string) => {
    field.change(id);
    return dismissPicker();
  };
  const changeVolume = (next: number) => {
    const value = Math.max(0, Math.min(100, next));
    sliderSound(volume, value);
    persist({ speakerTestVolume: value });
    setSpeakerTestVolume(value);
    return "silent" as const;
  };
  const play = (channels: number[]) => {
    stop();
    const request = revision.current;
    sequenceRequested.current = channels.length > 1;
    setSequencing(sequenceRequested.current);
    setError("");
    void playSpeakerTest(layout, channels, volume, sound, (channel, running) => {
      if (revision.current !== request) return;
      setPlaying(channel);
      setSequencing(running && channels.length > 1);
    }).catch((reason: unknown) => {
      if (revision.current !== request) return;
      sequenceRequested.current = false;
      setSequencing(false);
      const unsupported = reason instanceof Error && (reason as Error & { code?: string }).code === "audio.layout_unsupported";
      setError(unsupported ? LAYOUT_UNSUPPORTED : "Audio test is unavailable");
    });
  };

  useInput((action, repeat) => {
    if (action === "home") return false;
    if (activeField) {
      if (action === "b") return dismissPicker();
      if (action === "a") return repeat ? "silent" : selectOption(activeField, optionFocus);
      if (action === "up" || action === "down") {
        const next = activeField.options.findIndex(({ id }) => id === optionFocus) + (action === "up" ? -1 : 1);
        return activeField.options[next] ? setOptionFocus(activeField.options[next].id) : "edge";
      }
      return "silent";
    }
    if (action === "b") {
      if (editingVolume) return setEditingVolume(false);
      stop();
      return back();
    }
    if (editingVolume) {
      if (action === "a") return setEditingVolume(false);
      const jump = sliderJump(action, volume);
      if (jump !== undefined) return jump === volume ? "silent" : changeVolume(jump);
      if (action === "left" || action === "right") return changeVolume(volume + (action === "left" ? -1 : 1));
      return "silent";
    }
    const container = page.current;
    const nodes = container ? Array.from(container.querySelectorAll<HTMLElement>("[data-speaker-target]")) : [];
    const current = nodes.find((node) => node.dataset.speakerTarget === focused) ?? nodes[0];
    if (action === "a") {
      if (focused === "volume") return setEditingVolume(true);
      const field = fields.find(({ id }) => id === focused);
      if (field) return repeat ? "silent" : showPicker(field);
      return current ? current.click() : "edge";
    }
    if (!container || !current || !isDirection(action)) return "silent";
    const next = nextTarget(container, current, nodes, action)?.dataset.speakerTarget;
    return next ? setFocused(next) : "edge";
  }, priority);
  useHints([editingVolume ? ["dpad", "Test volume", true] : ["a", focused === "volume" ? "Edit" : "Select"],
    ["b", editingVolume ? "Done" : "Back"], ["home", "Close"]], priority);

  return <section className="cc-speaker-page" aria-labelledby="cc-speaker-title" ref={page}>
    <h2 id="cc-speaker-title">{t("Test speakers")}</h2>
    <div className="cc-speaker-body">
        <SpeakerRoom speakers={speakers} focused={focused} playing={playing}
          onFocus={(next) => { setFocused(next); setEditingVolume(false); }} onPlay={(channel) => play([channel])} />
      <div className="cc-speaker-controls">
        {fields.map((field) => <div key={field.id} className="cc-speaker-control" data-speaker-target={field.id}>
          <PreferenceDropdown id={field.id} label={field.label} selected={field.value} options={field.options}
            open={openPicker === field.id} focused={focused === field.id} optionFocus={optionFocus}
            onOpen={() => showPicker(field)} onFocus={() => { setFocused(field.id); setEditingVolume(false); }}
            onFocusOption={setOptionFocus} onDismiss={dismissPicker} onSelect={(id) => selectOption(field, id)} />
        </div>)}
        <label className="cc-speaker-control">
          <span className="cc-speaker-control-label">{t("Test volume")}</span>
          <span className={`cc-speaker-volume${focused === "volume" ? " is-focused" : ""}${editingVolume ? " is-editing" : ""}`} style={{ "--speaker-level": `${volume}%` } as CSSProperties}>
            <span className="cc-speaker-meter">
              <input type="range" data-speaker-target="volume" data-aster-navigation min={0} max={100} step={1} value={volume}
                onFocus={() => setFocused("volume")} onPointerDown={() => { setFocused("volume"); setEditingVolume(true); }}
                onChange={(event) => changeVolume(Number(event.currentTarget.value))} />
            </span>
            <output>{volume}%</output>
          </span>
        </label>
        <button type="button" data-speaker-target="all" className={`cc-speaker-action${focused === "all" ? " is-focused" : ""}`}
          aria-pressed={sequencing} onFocus={() => { setFocused("all"); setEditingVolume(false); }}
          onClick={() => {
            setFocused("all");
            setEditingVolume(false);
            if (sequenceRequested.current) stop();
            else play(speakers.map((_, channel) => channel));
          }}>
          {t(sequencing ? "Stop" : "Test all speakers in sequence")}
        </button>
        <p className={`cc-speaker-status${error ? " is-error" : ""}`} role="status">{error ? t(error) : playing == null ? "" : t(speakers[playing])}</p>
      </div>
    </div>
  </section>;
}
