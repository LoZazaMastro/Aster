import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";
import { isTauri } from "../api";
import { language, t } from "../i18n";
import { toast } from "../store";

type Range = { min: number; max: number; step: number };
type Control = { id: string; value: boolean | number; range: Range | null };
type Status = { available: boolean; controls: Control[] };

const EMPTY: Status = { available: false, controls: [] };
const eventName = "aster-amd-controls-changed";
const names: Record<string, string> = {
  rsr: "Radeon Super Resolution", rsr_sharpness: "RSR sharpness", afmf: "AMD Fluid Motion Frames", antilag: "Radeon Anti-Lag",
  boost: "Radeon Boost", boost_resolution: "Boost minimum resolution", enhanced_sync: "Enhanced Sync", chill: "Radeon Chill",
  chill_min: "Chill minimum frame rate", chill_max: "Chill maximum frame rate", sharpening: "Radeon Image Sharpening",
  sharpening_value: "Image sharpening strength", display_brightness: "Display brightness",
  display_contrast: "Display contrast", display_saturation: "Display saturation", display_temperature: "Display color temperature",
};
const labels: Record<string, string[]> = {
  "RSR sharpness": ["Nitidezza RSR", "Netteté RSR", "RSR-Schärfe", "Nitidez RSR", "Резкость RSR"],
  "Boost minimum resolution": ["Risoluzione minima Boost", "Résolution minimale Boost", "Minimale Boost-Auflösung", "Resolución mínima de Boost", "Минимальное разрешение Boost"],
  "Chill minimum frame rate": ["FPS minimi di Chill", "Fréquence minimale de Chill", "Minimale Chill-Bildrate", "FPS mínimos de Chill", "Минимальная частота кадров Chill"],
  "Chill maximum frame rate": ["FPS massimi di Chill", "Fréquence maximale de Chill", "Maximale Chill-Bildrate", "FPS máximos de Chill", "Максимальная частота кадров Chill"],
  "Image sharpening strength": ["Intensità nitidezza", "Intensité de la netteté", "Bildschärfe", "Intensidad de nitidez", "Интенсивность резкости"],
  "Display brightness": ["Luminosità del display", "Luminosité de l’écran", "Bildschirmhelligkeit", "Brillo de pantalla", "Яркость экрана"],
  "Display contrast": ["Contrasto del display", "Contraste de l’écran", "Bildschirmkontrast", "Contraste de pantalla", "Контрастность экрана"],
  "Display saturation": ["Saturazione del display", "Saturation de l’écran", "Bildschirmsättigung", "Saturación de pantalla", "Насыщенность экрана"],
  "Display color temperature": ["Temperatura colore del display", "Température de couleur de l’écran", "Farbtemperatur des Bildschirms", "Temperatura de color de pantalla", "Цветовая температура экрана"],
  "AMD controls unavailable": ["Controlli Radeon non disponibili per questo driver", "Commandes Radeon indisponibles pour ce pilote", "Radeon-Steuerung für diesen Treiber nicht verfügbar", "Controles Radeon no disponibles para este controlador", "Управление Radeon недоступно для этого драйвера"],
  "AMD did not confirm the requested setting": ["Il driver AMD non ha confermato l’impostazione", "Le pilote AMD n’a pas confirmé le réglage", "Der AMD-Treiber hat die Einstellung nicht bestätigt", "El controlador AMD no confirmó el ajuste", "Драйвер AMD не подтвердил настройку"],
};
const languages = ["it", "fr", "de", "es", "ru"];
const label = (key: string) => labels[key]?.[languages.indexOf(language())] || t(key);
const unit: Record<string, string> = { chill_min: " FPS", chill_max: " FPS", boost_resolution: "%", rsr_sharpness: "%", sharpening_value: "%", display_temperature: " K" };
const humanNumber = (id: string, value: number) => `${value}${unit[id] ?? ""}`;

export type RadeonScale = { max: number; step: number; text: (value: number) => string };
type RadeonControl = { id: string; label: string } & (
  { kind: "toggle"; value: boolean; set: (value: boolean) => void }
  | { kind: "slider"; value: number; scale: RadeonScale; set: (value: number) => void; adjust: (direction: -1 | 1) => void }
);

// A primer and a visible widget may request the same driver snapshot at once.
let pendingRead: Promise<Status> | undefined;
function readStatus(): Promise<Status> {
  if (pendingRead) return pendingRead;
  const task = invoke<Status>("amd_controls_status").finally(() => {
    if (pendingRead === task) pendingRead = undefined;
  });
  pendingRead = task;
  return task;
}

export function useRadeonControls(active: boolean): RadeonControl[] {
  const [status, setStatus] = useState(EMPTY);
  const [drafts, setDrafts] = useState<ReadonlyMap<string, Control["value"]>>(new Map());
  const queue = useRef(new Map<string, Control["value"]>());
  const desired = useRef(new Map<string, Control["value"]>());
  const writing = useRef(false);
  const live = useRef(false);
  const confirmed = useRef(status);
  const generation = useRef(0);
  useEffect(() => { live.current = true; return () => { live.current = false; }; }, []);

  const readBack = (next: Status) => {
    confirmed.current = next;
    if (live.current) setStatus(next);
  };

  useEffect(() => {
    if (!active || !isTauri) return;
    let alive = true;
    const load = () => {
      if (writing.current) return;
      const request = ++generation.current;
      void readStatus().then(
        (value) => { if (alive && request === generation.current) readBack(value ?? EMPTY); },
        () => { if (alive && request === generation.current) readBack(EMPTY); },
      );
    };
    load();
    const synchronize = (event: Event) => {
      if (writing.current) return;
      const next: unknown = event instanceof CustomEvent ? event.detail : undefined;
      if (next && typeof next === "object" && "controls" in next) {
        ++generation.current;
        readBack(next as Status);
      } else load();
    };
    window.addEventListener(eventName, synchronize);
    return () => { alive = false; window.removeEventListener(eventName, synchronize); };
  }, [active]);

  const currentValue = (control: Control) => desired.current.get(control.id)
    ?? confirmed.current.controls.find(({ id }) => id === control.id)?.value ?? control.value;
  const write = async (control: Control, value: Control["value"]) => {
    if (currentValue(control) === value) return;
    desired.current.set(control.id, value);
    queue.current.set(control.id, value);
    if (live.current) setDrafts(new Map(desired.current));
    if (writing.current) return;
    pendingRead = undefined;
    writing.current = true;
    ++generation.current;
    let rejected = false;
    try {
      for (const [id, value] of queue.current) {
        queue.current.delete(id);
        try {
          readBack(await invoke<Status>("amd_controls_set", { id, value }));
        } catch (cause) {
          const message = String(cause);
          rejected = true;
          toast(label(Object.hasOwn(labels, message) ? message : "AMD controls unavailable"), "warn");
        }
        if (!queue.current.has(id)) desired.current.delete(id);
        if (live.current) setDrafts(new Map(desired.current));
      }
    } finally {
      pendingRead = undefined;
      writing.current = false;
      window.dispatchEvent(new CustomEvent(eventName, { detail: rejected ? undefined : confirmed.current }));
    }
  };

  if (!status.available) return [];
  const byId = new Map(status.controls.map((control) => [control.id, control]));
  const controls: RadeonControl[] = [];
  for (const [id, name] of Object.entries(names)) {
    const control = byId.get(id);
    if (!control) continue;
    const value = drafts.get(id) ?? control.value;
    const base = { id: `amd:${id}`, label: label(name) };
    if (typeof value === "boolean") {
      controls.push({ ...base, kind: "toggle", value, set: (next) => void write(control, next) });
      continue;
    }
    if (!control.range) continue;
    const { min, max, step } = control.range;
    const limit = Math.floor((max - min) / step) * step;
    const set = (next: number) => {
      if (!Number.isFinite(next)) return;
      const bounded = Math.max(0, Math.min(limit, Math.round(next / step) * step));
      void write(control, min + bounded);
    };
    controls.push({ ...base, kind: "slider", value: value - min, set,
      scale: { max: limit, step, text: (offset) => humanNumber(id, min + offset) },
      adjust: (direction) => set(Number(currentValue(control)) - min + direction * step),
    });
  }
  return controls;
}
