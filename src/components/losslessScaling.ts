import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { isTauri } from "../api";
import { language } from "../i18n";
import { toast, useStore } from "../store";
import { chooseActiveSession } from "./ControlCenterSession";
import type { RadeonScale } from "./amdControls";

export type LosslessValue = boolean | number | string;

export interface LosslessProfile {
  title: string;
  path?: string | null;
  frameGeneration: string;
  lsfgMode: string;
  lsfgMultiplier: number;
  lsfgTarget: number;
  lsfgFlowScale: number;
  lsfgPerformance: boolean;
  scalingType: string;
  scaleFactor: string;
  sharpness: number;
  drawFps: boolean;
  autoScale: boolean;
  autoScaleDelay: number;
  syncMode: string;
  captureApi: string;
}

export interface LosslessStatus {
  installed: boolean;
  running: boolean;
  scalingActive: boolean;
  elevatedMismatch: boolean;
  hotkey: string;
  executablePath?: string | null;
  configPath?: string | null;
  activeProfile: string;
  profiles: LosslessProfile[];
}

export type LosslessOption = { id: string; label: string };
export type LosslessControl = { id: string; field: keyof LosslessProfile; label: string } & (
  | { kind: "toggle"; value: boolean; set: (value: boolean) => void }
  | { kind: "choice"; value: string; options: readonly LosslessOption[]; select: (value: string) => void }
  | { kind: "slider"; value: number; scale: RadeonScale; set: (value: number) => void; adjust: (direction: -1 | 1) => void }
);

const DEFAULT_PROFILE: LosslessProfile = {
  title: "Default",
  path: null,
  frameGeneration: "Off",
  lsfgMode: "X2",
  lsfgMultiplier: 2,
  lsfgTarget: 120,
  lsfgFlowScale: 100,
  lsfgPerformance: false,
  scalingType: "Off",
  scaleFactor: "1",
  sharpness: 0,
  drawFps: false,
  autoScale: false,
  autoScaleDelay: 5,
  syncMode: "Default",
  captureApi: "DXGI",
};

const EMPTY_STATUS: LosslessStatus = {
  installed: false,
  running: false,
  scalingActive: false,
  elevatedMismatch: false,
  hotkey: "Ctrl+Alt+S",
  executablePath: null,
  configPath: null,
  activeProfile: "Default",
  profiles: [],
};

const MOCK_STATUS: LosslessStatus = {
  installed: true,
  running: true,
  scalingActive: false,
  elevatedMismatch: false,
  hotkey: "Ctrl+Alt+S",
  executablePath: "C:\\Program Files (x86)\\Steam\\steamapps\\common\\Lossless Scaling\\LosslessScaling.exe",
  configPath: "C:\\Users\\Player\\AppData\\Local\\Lossless Scaling\\Settings.xml",
  activeProfile: "Default",
  profiles: [
    { ...DEFAULT_PROFILE, frameGeneration: "LSFG3", lsfgMode: "Fixed", lsfgMultiplier: 2, scalingType: "LS1", drawFps: true },
  ],
};

const eventName = "aster-lossless-scaling-changed";
const languages = ["it", "fr", "de", "es", "ru"];

const labels: Record<string, string[]> = {
  "Scale now": ["Attiva scaling", "Activer le scaling", "Skalierung starten", "Activar escalado", "Включить масштабирование"],
  "Stop scaling": ["Interrompi scaling", "Arrêter le scaling", "Skalierung stoppen", "Detener escalado", "Остановить масштабирование"],
  "Start app": ["Avvia app", "Lancer l’app", "App starten", "Iniciar app", "Запустить"],
  "Close app": ["Chiudi app", "Fermer l’app", "App schließen", "Cerrar app", "Закрыть"],
  "Scaling active": ["Scaling attivo", "Scaling actif", "Skalierung aktiv", "Escalado activo", "Масштабирование активно"],
  "Ready": ["Pronto", "Prêt", "Bereit", "Listo", "Готово"],
  "Not running": ["Non in esecuzione", "Arrêté", "Nicht aktiv", "Detenido", "Не запущено"],
  "Profile": ["Profilo", "Profil", "Profil", "Perfil", "Профиль"],
  "Global": ["Globale", "Global", "Global", "Global", "Общий"],
  "Frame generation": ["Generazione fotogrammi", "Génération d’images", "Bildgenerierung", "Generación de fotogramas", "Генерация кадров"],
  "Mode": ["Modalità", "Mode", "Modus", "Modo", "Режим"],
  "Multiplier": ["Moltiplicatore", "Multiplicateur", "Multiplikator", "Multiplicador", "Множитель"],
  "Target frame rate": ["FPS obiettivo", "FPS cible", "Ziel-Bildrate", "FPS objetivo", "Целевой FPS"],
  "Flow scale": ["Scala flusso", "Échelle de flux", "Fluss-Skalierung", "Escala de flujo", "Масштаб потока"],
  "Performance mode": ["Modalità prestazioni", "Mode performance", "Leistungsmodus", "Modo rendimiento", "Режим производительности"],
  "Upscaling": ["Upscaling", "Mise à l’échelle", "Hochskalierung", "Reescalado", "Масштабирование"],
  "Sharpness": ["Nitidezza", "Netteté", "Schärfe", "Nitidez", "Резкость"],
  "Show FPS": ["Mostra FPS", "Afficher les FPS", "FPS anzeigen", "Mostrar FPS", "Показать FPS"],
  "Auto-scale": ["Scaling automatico", "Scaling automatique", "Automatisch skalieren", "Escalado automático", "Автомасштабирование"],
  "Auto-scale delay": ["Ritardo scaling automatico", "Délai auto-scaling", "Verzögerung", "Retraso de autoescalado", "Задержка автомасштабирования"],
  "Sync mode": ["Sincronizzazione", "Synchronisation", "Synchronisierung", "Sincronización", "Синхронизация"],
  "Capture API": ["API di cattura", "API de capture", "Aufnahme-API", "API de captura", "API захвата"],
  "Off": ["Disattivo", "Désactivé", "Aus", "Desactivado", "Выкл"],
  "Default": ["Predefinito", "Par défaut", "Standard", "Predeterminado", "По умолчанию"],
  "Fixed": ["Fisso", "Fixe", "Fest", "Fijo", "Фиксированный"],
  "Adaptive": ["Adattivo", "Adaptatif", "Adaptiv", "Adaptativo", "Адаптивный"],
  "Allow tearing": ["Consenti tearing", "Autoriser le tearing", "Tearing zulassen", "Permitir tearing", "Разрешить разрывы"],
  "VSync": ["VSync", "VSync", "VSync", "VSync", "VSync"],
  "Half refresh": ["Metà frequenza", "Demi-fréquence", "Halbe Bildrate", "Mitad de frecuencia", "Половина частоты"],
  "Lossless Scaling is not installed": [
    "Lossless Scaling non è installato",
    "Lossless Scaling n’est pas installé",
    "Lossless Scaling ist nicht installiert",
    "Lossless Scaling no está instalado",
    "Lossless Scaling не установлен",
  ],
  "Lossless Scaling is running as administrator": [
    "Lossless Scaling è eseguito come amministratore: disattiva i privilegi elevati per controllarlo da Aster",
    "Lossless Scaling s’exécute en administrateur : désactivez l’élévation pour le contrôler depuis Aster",
    "Lossless Scaling läuft als Administrator: Deaktiviere erhöhte Rechte zur Steuerung über Aster",
    "Lossless Scaling se ejecuta como administrador: desactiva los privilegios elevados para controlarlo desde Aster",
    "Lossless Scaling запущен от имени администратора: отключите повышенные права для управления из Aster",
  ],
  "Could not save Lossless Scaling settings": [
    "Impossibile salvare le impostazioni di Lossless Scaling",
    "Impossible d’enregistrer les paramètres de Lossless Scaling",
    "Lossless-Scaling-Einstellungen konnten nicht gespeichert werden",
    "No se pudieron guardar los ajustes de Lossless Scaling",
    "Не удалось сохранить настройки Lossless Scaling",
  ],
  "Could not start Lossless Scaling": [
    "Impossibile avviare Lossless Scaling",
    "Impossible de démarrer Lossless Scaling",
    "Lossless Scaling konnte nicht gestartet werden",
    "No se pudo iniciar Lossless Scaling",
    "Не удалось запустить Lossless Scaling",
  ],
  "Could not toggle Lossless Scaling": [
    "Impossibile attivare o disattivare Lossless Scaling",
    "Impossible d’activer ou désactiver Lossless Scaling",
    "Lossless Scaling konnte nicht umgeschaltet werden",
    "No se pudo alternar Lossless Scaling",
    "Не удалось переключить Lossless Scaling",
  ],
  "Run without administrator privileges to control scaling from Aster.": [
    "Avvia senza privilegi di amministratore per controllarlo da Aster.",
    "Lancez sans droits administrateur pour le contrôler depuis Aster.",
    "Ohne Administratorrechte starten, um es aus Aster zu steuern.",
    "Ejecuta sin privilegios de administrador para controlarlo desde Aster.",
    "Запустите без прав администратора для управления из Aster.",
  ],
};

export function lsLabel(key: string): string {
  const idx = languages.indexOf(language());
  return (idx >= 0 ? labels[key]?.[idx] : undefined) ?? key;
}

function isMockEnabled(): boolean {
  if (isTauri) return false;
  try {
    return new URLSearchParams(window.location.search).get("losslessMock") === "1"
      || localStorage.getItem("aster.lossless.mock") === "1";
  } catch {
    return false;
  }
}

let cachedStatus: LosslessStatus | null = null;
let pendingRead: Promise<LosslessStatus> | undefined;
let mockState: LosslessStatus = structuredClone(MOCK_STATUS);

function publish(next: LosslessStatus) {
  cachedStatus = next;
  window.dispatchEvent(new CustomEvent(eventName, { detail: next }));
}

export function readLosslessStatus(activeGameTitle?: string | null, activeGameDir?: string | null): Promise<LosslessStatus> {
  if (!isTauri) {
    const result = isMockEnabled() ? structuredClone(mockState) : EMPTY_STATUS;
    cachedStatus = result;
    return Promise.resolve(result);
  }
  if (pendingRead) return pendingRead;
  const task = invoke<LosslessStatus>("lossless_scaling_status", {
    activeGameTitle: activeGameTitle ?? null,
    activeGameDir: activeGameDir ?? null,
  })
    .then((value) => {
      const normalized = value ?? EMPTY_STATUS;
      cachedStatus = normalized;
      return normalized;
    })
    .catch(() => cachedStatus ?? EMPTY_STATUS)
    .finally(() => {
      if (pendingRead === task) pendingRead = undefined;
    });
  pendingRead = task;
  return task;
}

export function useLosslessAvailable(): boolean {
  const [installed, setInstalled] = useState(() => cachedStatus?.installed ?? isMockEnabled());
  useEffect(() => {
    let alive = true;
    const sync = (event: Event) => {
      const detail = event instanceof CustomEvent ? (event.detail as LosslessStatus | undefined) : undefined;
      if (alive && detail && typeof detail.installed === "boolean") setInstalled(detail.installed);
    };
    window.addEventListener(eventName, sync);
    void readLosslessStatus().then((status) => {
      if (alive) setInstalled(status.installed);
    });
    return () => {
      alive = false;
      window.removeEventListener(eventName, sync);
    };
  }, []);
  return installed;
}

function ensureOption(options: LosslessOption[], current: string): LosslessOption[] {
  if (!current || options.some((opt) => opt.id === current)) return options;
  return [...options, { id: current, label: current }];
}

function formatFgLabel(value: string): string {
  switch (value) {
    case "Off": return lsLabel("Off");
    case "LSFG3": return "LSFG 3";
    case "LSFG31": return "LSFG 3.1";
    case "LSFG2": return "LSFG 2";
    case "LSFG1": return "LSFG 1";
    default: return value;
  }
}

export function profileSummaryText(profile: LosslessProfile): string {
  const parts: string[] = [];
  if (profile.frameGeneration && profile.frameGeneration !== "Off") {
    const mode = profile.lsfgMode === "Fixed"
      ? `${profile.lsfgMultiplier}x`
      : profile.lsfgMode === "Adaptive"
        ? `${profile.lsfgTarget} FPS`
        : profile.lsfgMode;
    parts.push(`${formatFgLabel(profile.frameGeneration)} · ${mode}`);
  }
  if (profile.scalingType && profile.scalingType !== "Off") {
    parts.push(profile.scalingType);
  }
  if (profile.drawFps) parts.push("FPS");
  return parts.length ? parts.join(" · ") : lsLabel("Off");
}

export function useLosslessScaling(active: boolean) {
  const running = useStore((s) => s.running);
  const games = useStore((s) => s.games);
  const session = useMemo(() => chooseActiveSession(running, games), [running, games]);
  const gameTitle = session?.game.name ?? null;
  const gameDir = session?.game.installDir ?? null;

  const [status, setStatus] = useState<LosslessStatus>(() => cachedStatus ?? EMPTY_STATUS);
  const [selectedProfile, setSelectedProfile] = useState<string>("");
  const [busy, setBusy] = useState(false);
  const writing = useRef(false);
  const live = useRef(false);
  const queue = useRef(new Map<string, { profile: string; field: string; value: LosslessValue }>());

  useEffect(() => {
    live.current = true;
    return () => { live.current = false; };
  }, []);

  const refresh = useCallback(async () => {
    pendingRead = undefined;
    const next = await readLosslessStatus(gameTitle, gameDir);
    if (live.current) setStatus(next);
    return next;
  }, [gameTitle, gameDir]);

  useEffect(() => {
    if (!active) return;
    let alive = true;
    const load = () => {
      if (writing.current) return;
      void readLosslessStatus(gameTitle, gameDir).then((next) => {
        if (alive) setStatus(next);
      });
    };
    load();
    const onChange = (event: Event) => {
      if (writing.current) return;
      const detail = event instanceof CustomEvent ? (event.detail as LosslessStatus | undefined) : undefined;
      if (detail && typeof detail.installed === "boolean") {
        if (alive) setStatus(detail);
      } else {
        load();
      }
    };
    window.addEventListener(eventName, onChange);
    return () => {
      alive = false;
      window.removeEventListener(eventName, onChange);
    };
  }, [active, gameTitle, gameDir]);

  const effectiveProfileName = useMemo(() => {
    if (selectedProfile && status.profiles.some((p) => p.title === selectedProfile)) {
      return selectedProfile;
    }
    if (status.activeProfile && status.profiles.some((p) => p.title === status.activeProfile)) {
      return status.activeProfile;
    }
    return status.profiles[0]?.title ?? "Default";
  }, [selectedProfile, status.activeProfile, status.profiles]);

  const profile = useMemo<LosslessProfile>(
    () => status.profiles.find((p) => p.title === effectiveProfileName) ?? status.profiles[0] ?? DEFAULT_PROFILE,
    [status.profiles, effectiveProfileName],
  );

  const reportError = (cause: unknown, fallback: string) => {
    const raw = String(cause);
    toast(lsLabel(Object.hasOwn(labels, raw) ? raw : fallback), "warn");
  };

  const setField = useCallback((field: keyof LosslessProfile, value: LosslessValue) => {
    const targetProfile = effectiveProfileName;
    if (!isTauri) {
      if (!isMockEnabled()) return;
      mockState = {
        ...mockState,
        profiles: mockState.profiles.map((p) => (p.title === targetProfile ? { ...p, [field]: value } : p)),
      };
      setStatus(mockState);
      publish(mockState);
      return;
    }

    const key = `${targetProfile}:${field}`;
    queue.current.set(key, { profile: targetProfile, field, value });
    if (writing.current) return;
    writing.current = true;
    pendingRead = undefined;
    if (live.current) setBusy(true);

    void (async () => {
      let latest = status;
      try {
        while (queue.current.size > 0) {
          const [nextKey, job] = queue.current.entries().next().value!;
          queue.current.delete(nextKey);
          try {
            latest = await invoke<LosslessStatus>("lossless_scaling_set", job);
            if (live.current) setStatus(latest);
            publish(latest);
          } catch (cause) {
            reportError(cause, "Could not save Lossless Scaling settings");
          }
        }
      } finally {
        pendingRead = undefined;
        writing.current = false;
        if (live.current) setBusy(false);
      }
    })();
  }, [effectiveProfileName, status]);

  const toggleScale = useCallback(async (delayMs = 240) => {
    if (!isTauri) {
      if (!isMockEnabled()) return;
      mockState = { ...mockState, running: true, scalingActive: !mockState.scalingActive };
      setStatus(mockState);
      publish(mockState);
      return;
    }
    if (live.current) setBusy(true);
    try {
      const next = await invoke<LosslessStatus>("lossless_scaling_toggle", { delayMs });
      if (live.current) setStatus(next);
      publish(next);
    } catch (cause) {
      reportError(cause, "Could not toggle Lossless Scaling");
    } finally {
      if (live.current) setBusy(false);
    }
  }, []);

  const launch = useCallback(async () => {
    if (!isTauri) {
      if (!isMockEnabled()) return;
      mockState = { ...mockState, running: true };
      setStatus(mockState);
      publish(mockState);
      return;
    }
    if (live.current) setBusy(true);
    try {
      const next = await invoke<LosslessStatus>("lossless_scaling_launch");
      if (live.current) setStatus(next);
      publish(next);
    } catch (cause) {
      reportError(cause, "Could not start Lossless Scaling");
    } finally {
      if (live.current) setBusy(false);
    }
  }, []);

  const close = useCallback(async () => {
    if (!isTauri) {
      if (!isMockEnabled()) return;
      mockState = { ...mockState, running: false, scalingActive: false };
      setStatus(mockState);
      publish(mockState);
      return;
    }
    if (live.current) setBusy(true);
    try {
      const next = await invoke<LosslessStatus>("lossless_scaling_close");
      if (live.current) setStatus(next);
      publish(next);
    } catch (cause) {
      reportError(cause, "Could not toggle Lossless Scaling");
    } finally {
      if (live.current) setBusy(false);
    }
  }, []);

  const controls = useMemo<LosslessControl[]>(() => {
    if (!status.installed) return [];

    const fgOptions = ensureOption([
      { id: "Off", label: lsLabel("Off") },
      { id: "LSFG3", label: "LSFG 3" },
      { id: "LSFG2", label: "LSFG 2" },
      { id: "LSFG1", label: "LSFG 1" },
    ], profile.frameGeneration);

    const fgActive = profile.frameGeneration !== "Off";
    const modeOptions = ensureOption([
      { id: "X2", label: "2x" },
      { id: "X3", label: "3x" },
      { id: "X4", label: "4x" },
      { id: "Fixed", label: lsLabel("Fixed") },
      { id: "Adaptive", label: lsLabel("Adaptive") },
    ], profile.lsfgMode);

    const scalingOptions = ensureOption([
      { id: "Off", label: lsLabel("Off") },
      { id: "LS1", label: "LS1" },
      { id: "FSR", label: "AMD FSR" },
      { id: "NIS", label: "NVIDIA NIS" },
      { id: "SGSR", label: "SGSR" },
      { id: "BCAS", label: "BCAS" },
      { id: "Anime4K", label: "Anime4K" },
      { id: "Integer", label: "Integer" },
      { id: "Nearest", label: "Nearest" },
    ], profile.scalingType);

    const syncOptions = ensureOption([
      { id: "Default", label: lsLabel("Default") },
      { id: "Off", label: lsLabel("Off") },
      { id: "AllowTearing", label: lsLabel("Allow tearing") },
      { id: "Vsync", label: lsLabel("VSync") },
      { id: "HalfRefreshRate", label: lsLabel("Half refresh") },
    ], profile.syncMode);

    const captureOptions = ensureOption([
      { id: "DXGI", label: "DXGI" },
      { id: "WGC", label: "WGC" },
      { id: "GDI", label: "GDI" },
    ], profile.captureApi);

    const list: LosslessControl[] = [
      {
        id: "lossless:frameGeneration",
        field: "frameGeneration",
        label: lsLabel("Frame generation"),
        kind: "choice",
        value: profile.frameGeneration,
        options: fgOptions,
        select: (next) => setField("frameGeneration", next),
      },
    ];

    if (fgActive) {
      list.push({
        id: "lossless:lsfgMode",
        field: "lsfgMode",
        label: lsLabel("Mode"),
        kind: "choice",
        value: profile.lsfgMode,
        options: modeOptions,
        select: (next) => setField("lsfgMode", next),
      });

      if (profile.lsfgMode === "Fixed") {
        const min = 2;
        const max = 20;
        const step = 1;
        const limit = max - min;
        const setMult = (offset: number) => {
          const clamped = Math.max(0, Math.min(limit, Math.round(offset)));
          setField("lsfgMultiplier", min + clamped);
        };
        list.push({
          id: "lossless:lsfgMultiplier",
          field: "lsfgMultiplier",
          label: lsLabel("Multiplier"),
          kind: "slider",
          value: Math.max(0, Math.min(limit, profile.lsfgMultiplier - min)),
          scale: { max: limit, step, text: (offset) => `${min + offset}x` },
          set: setMult,
          adjust: (dir) => setMult(profile.lsfgMultiplier - min + dir * step),
        });
      }

      if (profile.lsfgMode === "Adaptive") {
        const min = 30;
        const max = 360;
        const step = 5;
        const limit = max - min;
        const setTarget = (offset: number) => {
          const clamped = Math.max(0, Math.min(limit, Math.round(offset / step) * step));
          setField("lsfgTarget", min + clamped);
        };
        list.push({
          id: "lossless:lsfgTarget",
          field: "lsfgTarget",
          label: lsLabel("Target frame rate"),
          kind: "slider",
          value: Math.max(0, Math.min(limit, profile.lsfgTarget - min)),
          scale: { max: limit, step, text: (offset) => `${min + offset} FPS` },
          set: setTarget,
          adjust: (dir) => setTarget(profile.lsfgTarget - min + dir * step),
        });
      }

      const flowMin = 25;
      const flowMax = 100;
      const flowStep = 5;
      const flowLimit = flowMax - flowMin;
      const setFlow = (offset: number) => {
        const clamped = Math.max(0, Math.min(flowLimit, Math.round(offset / flowStep) * flowStep));
        setField("lsfgFlowScale", flowMin + clamped);
      };
      list.push({
        id: "lossless:lsfgFlowScale",
        field: "lsfgFlowScale",
        label: lsLabel("Flow scale"),
        kind: "slider",
        value: Math.max(0, Math.min(flowLimit, profile.lsfgFlowScale - flowMin)),
        scale: { max: flowLimit, step: flowStep, text: (offset) => `${flowMin + offset}%` },
        set: setFlow,
        adjust: (dir) => setFlow(profile.lsfgFlowScale - flowMin + dir * flowStep),
      });

      list.push({
        id: "lossless:lsfgPerformance",
        field: "lsfgPerformance",
        label: lsLabel("Performance mode"),
        kind: "toggle",
        value: profile.lsfgPerformance,
        set: (next) => setField("lsfgPerformance", next),
      });
    }

    list.push({
      id: "lossless:scalingType",
      field: "scalingType",
      label: lsLabel("Upscaling"),
      kind: "choice",
      value: profile.scalingType,
      options: scalingOptions,
      select: (next) => setField("scalingType", next),
    });

    if (profile.scalingType !== "Off") {
      const setSharp = (val: number) => setField("sharpness", Math.max(0, Math.min(10, Math.round(val))));
      list.push({
        id: "lossless:sharpness",
        field: "sharpness",
        label: lsLabel("Sharpness"),
        kind: "slider",
        value: Math.max(0, Math.min(10, profile.sharpness)),
        scale: { max: 10, step: 1, text: (v) => String(v) },
        set: setSharp,
        adjust: (dir) => setSharp(profile.sharpness + dir),
      });
    }

    list.push(
      {
        id: "lossless:drawFps",
        field: "drawFps",
        label: lsLabel("Show FPS"),
        kind: "toggle",
        value: profile.drawFps,
        set: (next) => setField("drawFps", next),
      },
      {
        id: "lossless:autoScale",
        field: "autoScale",
        label: lsLabel("Auto-scale"),
        kind: "toggle",
        value: profile.autoScale,
        set: (next) => setField("autoScale", next),
      },
      {
        id: "lossless:syncMode",
        field: "syncMode",
        label: lsLabel("Sync mode"),
        kind: "choice",
        value: profile.syncMode,
        options: syncOptions,
        select: (next) => setField("syncMode", next),
      },
      {
        id: "lossless:captureApi",
        field: "captureApi",
        label: lsLabel("Capture API"),
        kind: "choice",
        value: profile.captureApi,
        options: captureOptions,
        select: (next) => setField("captureApi", next),
      },
    );

    return list;
  }, [status.installed, profile, setField]);

  return {
    status,
    session,
    profile,
    selectedProfile: effectiveProfileName,
    setSelectedProfile,
    controls,
    busy,
    toggleScale,
    launch,
    close,
    setField,
    refresh,
  };
}
