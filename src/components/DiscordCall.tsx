import { useEffect, useRef, useState, type ComponentProps } from "react";
import { useIsPresent } from "motion/react";
import { discordCallSince, type DiscordWidgetState } from "../discord";
import { discordVoiceVolume, type DiscordVoiceState, type DiscordVoiceUser } from "../discordData";
import { t } from "../i18n";
import { useInput } from "../input";
import { sliderJump } from "../rightStick";
import { sliderSound } from "../sound";
import { toast } from "../store";
import { useHints } from "./Hints";
import { VolumeSlider } from "./VolumeSlider";

export function currentCall(state: DiscordWidgetState | null, read?: DiscordVoiceState) {
  if (state?.requiresLogin) return null;
  const voice = read?.available ? read : undefined;
  if (voice ? !voice.channelId || voice.connecting !== false : !state?.inCall) return null;
  const self = voice?.self?.id ?? state?.accountId;
  const users: DiscordVoiceUser[] = voice ? voice.users : (state?.participants ?? []).map((name, index) =>
    ({ name, id: name + index, speaking: state?.speaking?.includes(name) }));
  // Keep the other callers at the front. Never infer membership from friends, invited users or pins.
  const people = self ? [...users.filter(u => u.id !== self), ...users.filter(u => u.id === self)] : users;
  return {
    voice, people, since: voice?.connectedSince ?? discordCallSince(),
    name: voice ? [voice.channelName, voice.guildName].filter(Boolean).join(" / ") : state?.voiceChannel,
    muted: !!(voice?.muted ?? state?.muted) || !!(voice?.deafened ?? state?.deafened),
    deafened: !!(voice?.deafened ?? state?.deafened),
  };
}
export type Call = NonNullable<ReturnType<typeof currentCall>>;

export function CallTime({ since }: { since?: number }) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (!since) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [since]);
  if (!since || !Number.isFinite(since)) return null;
  const seconds = Math.max(0, Math.floor((now - since) / 1000));
  const h = Math.floor(seconds / 3600), m = Math.floor(seconds / 60) % 60, sec = seconds % 60;
  return <time className="cc-dx-clock" dateTime={"PT" + seconds + "S"}>
    {h ? h + ":" + String(m).padStart(2, "0") : String(m)}:{String(sec).padStart(2, "0")}
  </time>;
}

type LevelProps = {
  channel: string; direction: "input" | "output"; value: number; active: boolean; priority: number;
  nav: Pick<ComponentProps<"input">, "onFocus" | "onPointerDown" | "tabIndex" | "className"> & {
    "data-cc-widget-control"?: string; "data-dx-nav"?: string; "data-dx-col"?: number;
  };
};
// Each mounted level belongs to one channel and direction. A drag can queue at most one
// further write, so a late reply cannot snap the thumb back under the user's finger.
export function CallLevel({ channel, direction, value, active, priority, nav }: LevelProps) {
  const label = t(direction === "input" ? "Microphone" : "Call volume");
  const input = useRef<HTMLInputElement>(null);
  const present = useIsPresent();
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState<number>();
  const pending = useRef<number | undefined>(undefined);
  const sending = useRef(false);
  const alive = useRef(true);
  const level = draft ?? Math.round(value);
  useEffect(() => {
    alive.current = true;
    return () => { alive.current = false; pending.current = undefined; };
  }, []);
  useEffect(() => { if (!active || !present) setEditing(false); }, [active, present]);
  async function change(next: number) {
    if (!Number.isFinite(next) || next === level || next < 0 || next > 100) return;
    setDraft(next);
    pending.current = next;
    if (sending.current) return;
    sending.current = true;
    try {
      while (alive.current && pending.current !== undefined) {
        const requested = pending.current;
        pending.current = undefined;
        const ok = await discordVoiceVolume(channel, direction, requested);
        if (!ok && alive.current) {
          pending.current = undefined;
          toast(t("Discord did not answer"), "warn");
          break;
        }
      }
    } finally { sending.current = false; if (alive.current) setDraft(undefined); }
  }
  useInput((action, repeat) => {
    const node = input.current;
    if (!node || node.ownerDocument.activeElement !== node) return false;
    if (action === "a" || (editing && action === "b")) {
      if (!repeat) setEditing(!editing);
      return;
    }
    if (!editing) return false;
    const jump = sliderJump(action, level);
    if (jump !== undefined || action === "left" || action === "right") {
      const next = jump ?? Math.min(100, Math.max(0, level + (action === "left" ? -1 : 1)));
      if (next === level) return "silent";
      sliderSound(level, next);
      void change(next);
      return "silent";
    }
    if (action === "up" || action === "down") setEditing(false);
    return false;
  }, priority, active && present);
  useHints([["dpad", "Volume", true], ["a", "Done"], ["b", "Done"]], priority, active && present && editing);
  return <div className="cc-call-level">
    <span>{label}</span><output>{level}%</output>
    <VolumeSlider {...nav} ref={input} label={label} focused={editing} value={level}
      onChange={next => void change(next)} onBlur={() => setEditing(false)} />
  </div>;
}
