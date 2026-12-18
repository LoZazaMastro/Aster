import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { isTauri } from "../api";
import { catalogText, language, t } from "../i18n";
import { toast } from "../store";

type RawControl = { id: string; value: number; options: number[] };
type Control = { id: string; label: string; value: string; toggle: boolean; options: { id: string; label: string }[]; select: (value: string) => void };

const labels = {
  vsync: ["Vertical sync", "Sincronizzazione verticale", "Synchronisation verticale", "Vertikale Synchronisierung", "Sincronización vertical", "Вертикальная синхронизация"],
  power: ["Power management", "Gestione alimentazione", "Gestion de l’alimentation", "Energieverwaltung", "Gestión de energía", "Управление питанием"],
  triple: ["OpenGL triple buffering", "Triplo buffering OpenGL", "Triple mise en mémoire tampon OpenGL", "OpenGL-Dreifachpufferung", "Triple búfer OpenGL", "Тройная буферизация OpenGL"],
  adaptive: ["Adaptive", "Adattiva", "Adaptative", "Adaptiv", "Adaptable", "Адаптивный"],
  max: ["Maximum performance", "Prestazioni massime", "Performances maximales", "Maximale Leistung", "Máximo rendimiento", "Максимальная производительность"],
  driver: ["Driver controlled", "Gestito dal driver", "Géré par le pilote", "Treibergesteuert", "Controlado por el controlador", "Управляется драйвером"],
  stable: ["Consistent performance", "Prestazioni costanti", "Performances constantes", "Konstante Leistung", "Rendimiento constante", "Постоянная производительность"],
  min: ["Minimum power", "Consumo minimo", "Consommation minimale", "Minimaler Verbrauch", "Consumo mínimo", "Минимальное энергопотребление"],
  optimal: ["Optimal power", "Consumo ottimale", "Consommation optimale", "Optimaler Verbrauch", "Consumo óptimo", "Оптимальное энергопотребление"],
  app: ["Application controlled", "Gestita dall’applicazione", "Gérée par l’application", "Anwendungsgesteuert", "Controlada por la aplicación", "Управляется приложением"],
  fast: ["Fast", "Veloce", "Rapide", "Schnell", "Rápida", "Быстрая"],
  rejected: ["The NVIDIA driver could not confirm this change.", "Il driver NVIDIA non ha confermato la modifica.", "Le pilote NVIDIA n’a pas confirmé la modification.", "Der NVIDIA-Treiber hat die Änderung nicht bestätigt.", "El controlador NVIDIA no confirmó el cambio.", "Драйвер NVIDIA не подтвердил изменение."],
};
function label(key: keyof typeof labels) {
  // The later languages have these texts in their catalog under the same key.
  const column = ["en","it","fr","de","es","ru"].indexOf(language());
  return column >= 0 ? labels[key][column] : catalogText(key) ?? labels[key][0];
}
const name = (id: string) => id === "fxaa" ? "FXAA" : label(id as "vsync" | "power" | "triple");
function valueLabel(id: string, value: number) {
  if (id === "power") return label((["adaptive", "max", "driver", "stable", "min", "optimal"] as const)[value]);
  if (id === "vsync") return ({ 0x60925292: label("app"), 0x08416747: t("Off"), 0x47814940: t("On"),
    0x32610244: "½", 0x71271021: "⅓", 0x13245256: "¼", 0x18888888: label("fast") } as Record<number,string>)[value];
  return t(value === 1 ? "On" : "Off");
}

const updateEvent = "aster:nvidia-controls";
let writes = Promise.resolve();
let revision = 0;
function save(id: string, value: number) {
  ++revision;
  writes = writes.then(async () => {
    try {
      const controls = await invoke<RawControl[]>("nvidia_controls_set", { id, value });
      window.dispatchEvent(new CustomEvent(updateEvent, { detail: controls }));
    } catch { toast(label("rejected"), "warn"); }
  });
}

export function useNvidiaControls(active: boolean): Control[] {
  const [controls, setControls] = useState<RawControl[]>([]);
  useEffect(() => {
    if (!active || !isTauri) return;
    let alive = true;
    const version = revision;
    // The driver sometimes answers a write with fewer rows than it has: a control once shown keeps its last value.
    const merge = (rows: RawControl[] | null | undefined) => setControls(previous => {
      if (!rows?.length) return previous;
      const kept = previous.map(row => rows.find(({ id }) => id === row.id) ?? row);
      return [...kept, ...rows.filter(row => !previous.some(({ id }) => id === row.id))];
    });
    const receive = (event: Event) => merge((event as CustomEvent<RawControl[]>).detail);
    window.addEventListener(updateEvent, receive);
    void writes.then(() => invoke<RawControl[]>("nvidia_controls_status")).then(rows => {
      if (alive && version === revision) merge(rows);
    }).catch(() => {});
    return () => { alive = false; window.removeEventListener(updateEvent, receive); };
  }, [active]);
  return controls.map(({ id, value, options }) => ({
    id: "nvidia:" + id, label: name(id), value: String(value), toggle: id === "fxaa" || id === "triple",
    options: options.map(option => ({ id: String(option), label: valueLabel(id, option) })),
    select: next => { if (String(value) !== next && options.some(option => String(option) === next)) save(id, Number(next)); },
  }));
}
