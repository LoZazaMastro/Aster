import { PanelSection } from "./PanelSection";
import { AsterLoader } from "./AsterLoader";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { errorText, t } from "../i18n";
import { Layer, useInput } from "../input";
import { sliderJump } from "../rightStick";
import { useHints } from "./Hints";
import { createSpeakerLevelPreview } from "../speakerLevelPreview";
import { useStore } from "../store";
import { SPEAKERS } from "./controlCenterAudio";
import { SpeakerRoom } from "./SpeakerRoom";
import { closestInDirection } from "./SpeakerTestPanel";
import { readSpeakerLevels, type SpeakerAdjustment, type SpeakerOutput } from "../speakerCalibration";

const positions: Record<number, string> = {
  0: "Front left", 1: "Front right", 2: "Center", 3: "Subwoofer", 4: "Rear left", 5: "Rear right",
  9: "Surround left", 10: "Surround right",
};

function speakerNames(output: SpeakerOutput) {
  const {levels, mask} = output;
  const bits = Array.from({length: 32}, (_, bit) => bit).filter(bit => mask && (mask >>> bit) % 2 === 1);
  if (!bits.length && levels.length === 2) return ["Front left", "Front right"];
  if (!bits.length && levels.length === 1) return ["Center"];
  return levels.map((_, i) => positions[bits[i]] ?? t("Channel {number}", { number: i + 1 }));
}

export function SpeakerLevelsPanel({ onClose }: { onClose: () => void }) {
  const layout = useStore(state => state.settings?.aster?.musicAppMix === false ? 2 : state.settings?.aster?.musicMixChannels ?? 8);
  const [output, setOutput] = useState<SpeakerOutput>();
  const [error, setError] = useState("");
  const [focused, setFocused] = useState("speaker:0");
  const [editing, setEditing] = useState(false);
  const page = useRef<HTMLElement>(null);
  const alive = useRef(false);
  const revisions = useRef(0);
  const writing = useRef(false);
  const [preview] = useState(createSpeakerLevelPreview);
  const queue = useRef(new Map<number, { adjustment: SpeakerAdjustment; software: boolean }>());
  const lastOutput = useRef<SpeakerOutput | undefined>(undefined);

  function display(result: SpeakerOutput) {
    const previous = lastOutput.current;
    if (previous?.endpointId !== result.endpointId || previous?.mask !== result.mask || previous?.levels.length !== result.levels.length) {
      preview.stop();
      setFocused("speaker:0");
      setEditing(false);
    }
    lastOutput.current = result;
    setOutput(result);
  }

  useEffect(() => {
    alive.current = true;
    let present = true;
    let reading = false;
    const refresh = async () => {
      if (reading || writing.current) return;
      const revision = revisions.current;
      reading = true;
      try {
        const result = await readSpeakerLevels();
        if (present && revision === revisions.current) {
          if (!lastOutput.current) setError("");
          display(result);
        }
      } catch (reason) {
        if (present && revision === revisions.current) {
          lastOutput.current = undefined;
          setOutput(undefined);
          setError(errorText(reason));
        }
      } finally { reading = false; }
    };
    void refresh();
    const timer = window.setInterval(refresh, 1500);
    return () => { present = false; alive.current = false; clearInterval(timer); preview.stop(); };
  }, []);

  useLayoutEffect(() => {
    page.current?.querySelector<HTMLInputElement>(`[data-speaker-target="${focused}"]`)?.focus({ preventScroll: true });
  }, [focused, output?.endpointId]);

  async function flush() {
    if (writing.current) return;
    writing.current = true;
    try {
      for (const [index, { adjustment, software }] of queue.current) {
        queue.current.delete(index);
        const actual = await readSpeakerLevels(adjustment, software);
        if (alive.current) {
          if (queue.current.size === 0) display(actual);
          if (actual.endpointId === adjustment.endpointId && actual.mask === adjustment.mask && actual.levels.length === adjustment.channels) {
            void preview.play(actual, index).catch(() => {});
          }
        }
      }
    } catch (reason) {
      queue.current.clear();
      if (alive.current) {
        setError(errorText(reason));
        try {
          const actual = await readSpeakerLevels();
          if (alive.current) display(actual);
        } catch { if (alive.current) setOutput(undefined); }
      }
    } finally {
      writing.current = false;
      if (queue.current.size) void flush();
    }
  }

  const physical = output ? speakerNames(output) : [];
  const speakers = SPEAKERS[layout];
  const mapping = speakers.map((name, index) => {
    if (layout === 6 && index >= 4 && physical.length >= 6) return index;
    return physical.indexOf(name);
  });
  const levels = mapping.map(channel => output?.levels[channel] ?? 0);
  function change(index: number, level: number) {
    const channel = mapping[index];
    if (channel === undefined || channel < 0) return;
    if (!output || output.levels[channel] === level) return;
    ++revisions.current;
    setError("");
    setOutput({ ...output, levels: output.levels.map((old, i) => i === channel ? level : old) });
    queue.current.set(channel, { software: output.software, adjustment: {
      endpointId: output.endpointId, mask: output.mask, channels: output.levels.length, channel, level,
    } });
    void flush();
  }
  useInput((action, repeat) => {
    if (action === "b") return editing ? setEditing(false) : onClose();
    if (!output) return "silent";
    if (action === "a") return repeat ? "silent" : setEditing(!editing);
    if (editing) {
      const channel = Number(focused.slice("speaker:".length));
      const jump = sliderJump(action, levels[channel]);
      if (jump !== undefined) change(channel, jump);
      else if (action === "left" || action === "right") change(channel, Math.min(100, Math.max(0, levels[channel] + (action === "right" ? 1 : -1))));
      return "silent";
    }
    if (action !== "left" && action !== "right" && action !== "up" && action !== "down") return "silent";
    const nodes = Array.from(page.current?.querySelectorAll<HTMLInputElement>("[data-speaker-target]:not(:disabled)") ?? []);
    const current = nodes.find(node => node.dataset.speakerTarget === focused);
    const next = current && closestInDirection(current, nodes, action, 4)?.dataset.speakerTarget;
    return next ? setFocused(next) : "edge";
  }, Layer.modal);
  useHints(output ? [editing ? ["dpad", "Volume", true] : ["a", "Edit"], ["b", editing ? "Done" : "Back"]] : [["b", "Back"]], Layer.modal);

  return <PanelSection className="aster-modal" role="dialog" aria-modal="true" aria-labelledby="speaker-levels-heading">
    <section className="cc-speaker-page cc-speaker-levels" ref={page}>
      <h2 id="speaker-levels-heading">{t("Speaker levels")}</h2>
      {output && <>
        <div className="cc-speaker-levels-details">
          <p>{output.name}</p>
          {mapping.includes(-1) && <p>{t("The current device cannot output this speaker layout")}</p>}
          {output.software && <p>{t("These levels apply to local music, Spotify, YouTube Music and speaker tests.")}</p>}
        </div>
        <div className="cc-speaker-levels-layout">
          <SpeakerRoom speakers={speakers} focused={focused} playing={null}
            onFocus={id => { if (id !== focused) setEditing(false); setFocused(id); }}
            adjustments={{ levels, unavailable: mapping.map(i => i < 0), editing, change }} />
        </div>
      </>}
      {error && <p role="alert">{error}</p>}
      {!output && !error && <AsterLoader variant="block" delay={200} />}
    </section>
  </PanelSection>;
}
