import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, isTauri } from "../api";
import { language } from "../i18n";
import { notify } from "../notifications";
import { toast, useStore } from "../store";
import { chooseActiveSession } from "./ControlCenterSession";
import type { RadeonScale } from "./amdControls";

export type LosslessValue = boolean | number | string;

export interface LosslessProfile {
  title: string;
  path?: string | null;
  frameGeneration: string;
  lsfgMode: string;
  lsfg2Mode: string;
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
  exclusiveFullscreen: boolean;
  debugHud: boolean;
  captureSize?: string | null;
  lastEvent: string;
  hotkey: string;
  backend: string;
  dllSource: string;
  dllVersion?: string | null;
  dllPath?: string | null;
  executablePath?: string | null;
  configPath?: string | null;
  activeProfile: string;
  profiles: LosslessProfile[];
}

export type LosslessOption = { id: string; label: string };
export type LosslessControl = { id: string; field: keyof LosslessProfile | "debugHud"; label: string } & (
  | { kind: "toggle"; value: boolean; set: (value: boolean) => void }
  | { kind: "choice"; value: string; options: readonly LosslessOption[]; select: (value: string) => void }
  | { kind: "slider"; value: number; scale: RadeonScale; set: (value: number) => void; adjust: (direction: -1 | 1) => void }
);

const DEFAULT_PROFILE: LosslessProfile = {
  title: "Default",
  path: null,
  frameGeneration: "Off",
  lsfgMode: "FIXED",
  lsfg2Mode: "X2",
  lsfgMultiplier: 2,
  lsfgTarget: 120,
  lsfgFlowScale: 100,
  lsfgPerformance: false,
  scalingType: "Off",
  scaleFactor: "1",
  sharpness: 0,
  drawFps: false,
  autoScale: false,
  autoScaleDelay: 0,
  syncMode: "DEFAULT",
  captureApi: "WGC",
};

const EMPTY_STATUS: LosslessStatus = {
  installed: false,
  running: false,
  scalingActive: false,
  elevatedMismatch: false,
  exclusiveFullscreen: false,
  debugHud: false,
  captureSize: null,
  lastEvent: "",
  hotkey: "",
  backend: "dll",
  dllSource: "",
  dllVersion: null,
  dllPath: null,
  executablePath: null,
  configPath: null,
  activeProfile: "Default",
  profiles: [],
};

const MOCK_STATUS: LosslessStatus = {
  installed: true,
  running: false,
  scalingActive: false,
  elevatedMismatch: false,
  exclusiveFullscreen: false,
  debugHud: false,
  captureSize: null,
  lastEvent: "Pronto",
  hotkey: "DLL 3.3.0.0",
  backend: "dll",
  dllSource: "steam",
  dllVersion: "3.3.0.0",
  dllPath: "C:\\Program Files (x86)\\Steam\\steamapps\\common\\Lossless Scaling\\Lossless.dll",
  executablePath: "C:\\Program Files (x86)\\Steam\\steamapps\\common\\Lossless Scaling\\Lossless.dll",
  configPath: "C:\\Users\\Player\\AppData\\Roaming\\Aster\\lossless-scaling.json",
  activeProfile: "Default",
  profiles: [
    { ...DEFAULT_PROFILE, frameGeneration: "LSFG4", lsfgMode: "ADAPTIVE", lsfgTarget: 60, scalingType: "Off", drawFps: true },
  ],
};

const eventName = "aster-lossless-scaling-changed";
const languages = ["it", "fr", "de", "es", "ru"];

const labels: Record<string, string[]> = {
  "Scale now": ["Attiva scaling", "Activer le scaling", "Skalierung starten", "Activar escalado", "Включить масштабирование"],
  "Stop scaling": ["Disattiva scaling", "Arrêter le scaling", "Skalierung stoppen", "Detener escalado", "Остановить масштабирование"],
  "Enable": ["Attiva", "Activer", "Aktivieren", "Activar", "Включить"],
  "Disable": ["Disattiva", "Désactiver", "Deaktivieren", "Desactivar", "Выключить"],
  "Options": ["Opzioni", "Options", "Optionen", "Opciones", "Параметры"],
  "Active": ["Attivo", "Actif", "Aktiv", "Activo", "Активно"],
  "Inactive": ["Spento", "Inactif", "Aus", "Inactivo", "Выкл"],
  "Launch a game to scale": [
    "Avvia un gioco per attivare",
    "Lancez un jeu pour activer",
    "Starte ein Spiel zum Skalieren",
    "Inicia un juego para activar",
    "Запустите игру для включения",
  ],
  "Profile": ["Profilo", "Profil", "Profil", "Perfil", "Профиль"],
  "Global": ["Globale", "Global", "Global", "Global", "Общий"],
  "Frame generation": ["Frame Generation", "Génération d’images", "Bildgenerierung", "Generación de fotogramas", "Генерация кадров"],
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
  "Off (allow tearing)": ["Off (consenti tearing)", "Désactivé (tearing)", "Aus (Tearing zulassen)", "Desactivado (tearing)", "Выкл (разрывы)"],
  "VSync (1x)": ["VSync (1x)", "VSync (1x)", "VSync (1x)", "VSync (1x)", "VSync (1x)"],
  "VSync (1/2)": ["VSync (1/2)", "VSync (1/2)", "VSync (1/2)", "VSync (1/2)", "VSync (1/2)"],
  "VSync (1/3)": ["VSync (1/3)", "VSync (1/3)", "VSync (1/3)", "VSync (1/3)", "VSync (1/3)"],
  "VSync (1/4)": ["VSync (1/4)", "VSync (1/4)", "VSync (1/4)", "VSync (1/4)", "VSync (1/4)"],
  "Switch to a game before enabling scaling": [
    "Torna a un gioco per attivare lo scaling",
    "Revenez sur un jeu avant d’activer le scaling",
    "Wechsle zu einem Spiel, bevor du Skalierung aktivierst",
    "Vuelve a un juego antes de activar el escalado",
    "Переключитесь на игру перед включением масштабирования",
  ],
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
  "Game is in Exclusive Fullscreen — switch to Borderless": [
    "Gioco in Fullscreen Esclusivo — passa a Finestra senza bordi",
    "Jeu en plein écran exclusif — passez en sans bordures",
    "Spiel im exklusiven Vollbild — wechsle zu Rahmenlos",
    "Juego en pantalla completa exclusiva — cambia a Sin bordes",
    "Игра в эксклюзивном полном экране — переключите на Без рамки",
  ],
  "Requires Borderless Windowed mode (not Fullscreen)": [
    "Richiede Finestra senza bordi (no Fullscreen esclusivo)",
    "Nécessite le mode sans bordures (pas plein écran exclusif)",
    "Erfordert rahmenloses Fenster (kein exklusives Vollbild)",
    "Requiere ventana sin bordes (no pantalla completa exclusiva)",
    "Требуется окно без рамки (не эксклюзивный полный экран)",
  ],
  "Games must run in Borderless Windowed mode (not Exclusive Fullscreen).": [
    "I giochi devono essere in Finestra senza bordi (non in Fullscreen esclusivo).",
    "Les jeux doivent être en mode fenêtré sans bordures (pas en plein écran exclusif).",
    "Spiele müssen im rahmenlosen Fenstermodus laufen (nicht im exklusiven Vollbild).",
    "Los juegos deben ejecutarse en ventana sin bordes (no en pantalla completa exclusiva).",
    "Игры должны работать в окне без рамки (не в эксклюзивном полноэкранном режиме).",
  ],
  "Install Lossless.dll": [
    "Installa Lossless.dll",
    "Installer Lossless.dll",
    "Lossless.dll installieren",
    "Instalar Lossless.dll",
    "Установить Lossless.dll",
  ],
  "Change Lossless.dll": [
    "Cambia Lossless.dll",
    "Remplacer Lossless.dll",
    "Lossless.dll ändern",
    "Cambiar Lossless.dll",
    "Заменить Lossless.dll",
  ],
  "Remove imported Lossless.dll": [
    "Rimuovi Lossless.dll importata",
    "Supprimer Lossless.dll importée",
    "Importierte Lossless.dll entfernen",
    "Eliminar Lossless.dll importada",
    "Удалить импортированную Lossless.dll",
  ],
  "Select Lossless.dll": [
    "Seleziona Lossless.dll",
    "Sélectionner Lossless.dll",
    "Lossless.dll auswählen",
    "Seleccionar Lossless.dll",
    "Выберите Lossless.dll",
  ],
  "Lossless.dll installed": [
    "Lossless.dll installata",
    "Lossless.dll installée",
    "Lossless.dll installiert",
    "Lossless.dll instalada",
    "Lossless.dll установлена",
  ],
  "Imported Lossless.dll removed": [
    "Lossless.dll importata rimossa",
    "Lossless.dll importée supprimée",
    "Importierte Lossless.dll entfernt",
    "Lossless.dll importada eliminada",
    "Импортированная Lossless.dll удалена",
  ],
  "Could not install Lossless.dll": [
    "Impossibile installare Lossless.dll",
    "Impossible d’installer Lossless.dll",
    "Lossless.dll konnte nicht installiert werden",
    "No se pudo instalar Lossless.dll",
    "Не удалось установить Lossless.dll",
  ],
  "Selected file is not a valid Lossless.dll": [
    "Il file selezionato non è una Lossless.dll valida",
    "Le fichier sélectionné n’est pas une Lossless.dll valide",
    "Die ausgewählte Datei ist keine gültige Lossless.dll",
    "El archivo seleccionado no es una Lossless.dll válida",
    "Выбранный файл не является допустимой Lossless.dll",
  ],
  "Capture failed — switch the game to Borderless Windowed mode": [
    "Cattura fallita — imposta il gioco in Finestra senza bordi",
    "Échec de capture — passez le jeu en mode fenêtré sans bordures",
    "Aufnahme fehlgeschlagen — wechsle im Spiel zu Rahmenlos",
    "Error de captura — cambia el juego a ventana sin bordes",
    "Ошибка захвата — переключите игру в режим окна без рамки",
  ],
  "Detected from Steam": [
    "Rilevata da Steam",
    "Détectée depuis Steam",
    "Von Steam erkannt",
    "Detectada desde Steam",
    "Найдена в Steam",
  ],
  "Imported DLL": [
    "DLL importata",
    "DLL importée",
    "Importierte DLL",
    "DLL importada",
    "Импортированная DLL",
  ],
  "Auto-detected from Steam or import Lossless.dll manually. Games must run in Borderless Windowed mode (not Exclusive Fullscreen).": [
    "Rilevata automaticamente da Steam oppure importa manualmente Lossless.dll. I giochi devono essere in Finestra senza bordi (non Fullscreen esclusivo).",
    "Détectée automatiquement depuis Steam ou importez Lossless.dll manuellement. Les jeux doivent être en mode sans bordures (pas plein écran exclusif).",
    "Automatisch über Steam erkannt oder Lossless.dll manuell importieren. Spiele müssen im rahmenlosen Fenster laufen (kein exklusives Vollbild).",
    "Detectada automáticamente desde Steam o importa Lossless.dll manualmente. Los juegos deben estar en ventana sin bordes (no pantalla completa exclusiva).",
    "Определяется автоматически из Steam или импортируйте Lossless.dll вручную. Игры должны работать в окне без рамки (не эксклюзивный полный экран).",
  ],
  "Select your Lossless.dll from a Lossless Scaling installation. Games must run in Borderless Windowed mode (not Exclusive Fullscreen).": [
    "Seleziona Lossless.dll dalla tua installazione di Lossless Scaling. I giochi devono essere in Finestra senza bordi (non Fullscreen esclusivo).",
    "Sélectionnez Lossless.dll depuis votre installation de Lossless Scaling. Les jeux doivent être en sans bordures (pas plein écran exclusif).",
    "Wähle Lossless.dll aus deiner Lossless-Scaling-Installation. Spiele müssen im rahmenlosen Fenster laufen (kein exklusives Vollbild).",
    "Selecciona Lossless.dll desde tu instalación de Lossless Scaling. Los juegos deben estar en ventana sin bordes (no pantalla completa exclusiva).",
    "Выберите Lossless.dll из вашей установки Lossless Scaling. Игры должны работать в окне без рамки (не эксклюзивный полный экран).",
  ],
  "Removes Aster's copied Lossless.dll (falls back to Steam if installed).": [
    "Rimuove la copia di Lossless.dll importata in Aster (usa quella di Steam se presente).",
    "Supprime la copie de Lossless.dll importée dans Aster (revient à celle de Steam si installée).",
    "Entfernt die von Aster kopierte Lossless.dll (nutzt Steam, falls installiert).",
    "Elimina la copia de Lossless.dll importada en Aster (usa Steam si está instalado).",
    "Удаляет скопированную в Aster Lossless.dll (использует версию Steam, если установлена).",
  ],
  "Debug HUD": [
    "Overlay debug (HUD)",
    "Overlay debug (HUD)",
    "Debug-Overlay (HUD)",
    "Overlay de depuración (HUD)",
    "Отладочный оверлей (HUD)",
  ],
  "Lossless Scaling active": [
    "Lossless Scaling attivo",
    "Lossless Scaling actif",
    "Lossless Scaling aktiv",
    "Lossless Scaling activo",
    "Lossless Scaling активен",
  ],
  "Lossless Scaling disabled": [
    "Lossless Scaling disattivato",
    "Lossless Scaling désactivé",
    "Lossless Scaling deaktiviert",
    "Lossless Scaling desactivado",
    "Lossless Scaling отключён",
  ],
};

export function lsLabel(key: string): string {
  const idx = languages.indexOf(language());
  return (idx >= 0 ? labels[key]?.[idx] : undefined) ?? key;
}

export function formatProfileTitle(title: string): string {
  const lower = title.trim().toLowerCase();
  if (lower === "default" || lower === "predefinito") return lsLabel("Global");
  return title;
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

export async function triggerLosslessToggle(delayMs = 550, desired?: boolean, gameId?: string): Promise<LosslessStatus | null> {
  if (!isTauri) {
    if (!isMockEnabled()) return null;
    const nextActive = desired ?? !mockState.scalingActive;
    mockState = {
      ...mockState,
      running: nextActive,
      scalingActive: nextActive,
      captureSize: nextActive ? "2560×1440" : null,
      lastEvent: nextActive ? "Scaling attivo (mock)" : "Scaling spento (mock)",
    };
    publish(mockState);
    return mockState;
  }
  const runToggle = async (waitMs: number) => invoke<LosslessStatus>("lossless_scaling_toggle", {
    delayMs: waitMs,
    desired: desired ?? null,
  });
  try {
    let next: LosslessStatus;
    try {
      next = await runToggle(delayMs);
    } catch (firstCause) {
      if (String(firstCause) === "Switch to a game before enabling scaling" && desired !== false && gameId) {
        const focused = await api.switchToGame(gameId).catch(() => false);
        if (focused) {
          next = await runToggle(600);
        } else {
          throw firstCause;
        }
      } else {
        throw firstCause;
      }
    }
    publish(next);
    const activeProf = next.profiles.find((p) => p.title === next.activeProfile) ?? next.profiles[0];
    if (next.scalingActive) {
      const detail = [
        activeProf ? profileSummaryText(activeProf) : "",
        next.captureSize ?? "",
      ].filter(Boolean).join(" · ");
      notify(lsLabel("Lossless Scaling active"), "good", "system", false, {
        brand: "lossless",
        detail: detail || undefined,
        duration: 3000,
      });
    } else if (desired === false || desired === undefined) {
      notify(lsLabel("Lossless Scaling disabled"), "info", "system", false, {
        brand: "lossless",
        duration: 2400,
      });
    }
    return next;
  } catch (cause) {
    const raw = String(cause);
    toast(lsLabel(Object.hasOwn(labels, raw) ? raw : "Could not toggle Lossless Scaling"), "warn");
    return null;
  }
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

export function formatFgLabel(value: string): string {
  switch (value) {
    case "Off": return lsLabel("Off");
    case "LSFG4": return "LSFG 4";
    case "LSFG3": return "LSFG 3";
    case "LSFG31": return "LSFG 3.1";
    case "LSFG2": return "LSFG 2";
    case "LSFG1": return "LSFG 1";
    default: return value;
  }
}

function isLsfg3Or4(fg: string): boolean {
  return fg === "LSFG3" || fg === "LSFG31" || fg === "LSFG4";
}

export function profileSummaryText(profile: LosslessProfile): string {
  const parts: string[] = [];
  if (profile.frameGeneration && profile.frameGeneration !== "Off") {
    if (isLsfg3Or4(profile.frameGeneration)) {
      const mode = profile.lsfgMode.toUpperCase() === "ADAPTIVE"
        ? `${profile.lsfgTarget} FPS`
        : `${profile.lsfgMultiplier}x`;
      parts.push(`${formatFgLabel(profile.frameGeneration)} · ${mode}`);
    } else if (profile.frameGeneration === "LSFG2") {
      parts.push(`LSFG 2 · ${profile.lsfg2Mode}`);
    } else {
      parts.push(formatFgLabel(profile.frameGeneration));
    }
  }
  if (profile.scalingType && profile.scalingType !== "Off") {
    parts.push(profile.scalingType === "BicubicCAS" ? "Bicubic CAS" : profile.scalingType === "SharpBilinear" ? "Sharp Bilinear" : profile.scalingType);
  }
  if (profile.drawFps) parts.push("FPS");
  return parts.length ? parts.join(" · ") : lsLabel("Off");
}

function isLosslessAppId(id: string): boolean {
  return id === "steam:993090";
}

export function useLosslessScaling(active: boolean, pausePoll = false) {
  const running = useStore((s) => s.running);
  const games = useStore((s) => s.games);
  const session = useMemo(() => {
    const filteredRunning = running.filter((entry) => !isLosslessAppId(entry.id));
    return chooseActiveSession(filteredRunning, games);
  }, [running, games]);
  const gameTitle = session?.game.name ?? null;
  const gameDir = session?.game.installDir ?? null;

  const [status, setStatus] = useState<LosslessStatus>(() => cachedStatus ?? EMPTY_STATUS);
  const [selectedProfile, setSelectedProfile] = useState<string>("");
  const [busy, setBusy] = useState(false);
  const writing = useRef(false);
  const live = useRef(false);
  const queue = useRef(new Map<string, { profile: string; field: string; value: LosslessValue }>());

  const applyStatus = useCallback((next: LosslessStatus) => {
    setStatus((prev) => (JSON.stringify(prev) === JSON.stringify(next) ? prev : next));
  }, []);

  useEffect(() => {
    live.current = true;
    return () => { live.current = false; };
  }, []);

  const refresh = useCallback(async () => {
    pendingRead = undefined;
    const next = await readLosslessStatus(gameTitle, gameDir);
    if (live.current) applyStatus(next);
    return next;
  }, [gameTitle, gameDir, applyStatus]);

  useEffect(() => {
    if (!active) return;
    let alive = true;
    const load = () => {
      if (writing.current || pausePoll) return;
      pendingRead = undefined;
      void readLosslessStatus(gameTitle, gameDir).then((next) => {
        if (alive) applyStatus(next);
      });
    };
    load();
    const poll = window.setInterval(load, 1500);
    const onChange = (event: Event) => {
      if (writing.current) return;
      const detail = event instanceof CustomEvent ? (event.detail as LosslessStatus | undefined) : undefined;
      if (detail && typeof detail.installed === "boolean") {
        if (alive) applyStatus(detail);
      } else {
        load();
      }
    };
    window.addEventListener(eventName, onChange);
    return () => {
      alive = false;
      window.clearInterval(poll);
      window.removeEventListener(eventName, onChange);
    };
  }, [active, pausePoll, gameTitle, gameDir, applyStatus]);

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
      try {
        while (queue.current.size > 0) {
          const [nextKey, job] = queue.current.entries().next().value!;
          queue.current.delete(nextKey);
          try {
            const latest = await invoke<LosslessStatus>("lossless_scaling_set", job);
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
  }, [effectiveProfileName]);

  const toggleScale = useCallback(async (delayMs = 300, desired?: boolean) => {
    if (live.current) setBusy(true);
    try {
      const gameId = session?.running.detected ? session.game.id : undefined;
      const next = await triggerLosslessToggle(delayMs, desired, gameId);
      if (next && live.current) setStatus(next);
    } finally {
      if (live.current) setBusy(false);
    }
  }, [session]);

  const installDll = useCallback(async () => {
    if (!isTauri) {
      if (!isMockEnabled()) return null;
      mockState = {
        ...mockState,
        installed: true,
        dllSource: "imported",
        dllVersion: "3.3.0.0",
        hotkey: "DLL 3.3.0.0",
      };
      setStatus(mockState);
      publish(mockState);
      toast(lsLabel("Lossless.dll installed"));
      return mockState;
    }
    if (live.current) setBusy(true);
    try {
      const picked = await open({
        title: lsLabel("Select Lossless.dll"),
        multiple: false,
        directory: false,
        filters: [{ name: "Lossless.dll", extensions: ["dll"] }],
      });
      const sourcePath = typeof picked === "string" ? picked : Array.isArray(picked) ? picked[0] : null;
      if (!sourcePath) return null;
      const next = await invoke<LosslessStatus>("lossless_scaling_install_dll", { sourcePath });
      if (live.current) setStatus(next);
      publish(next);
      toast(lsLabel("Lossless.dll installed"));
      return next;
    } catch (cause) {
      reportError(cause, "Could not install Lossless.dll");
      return null;
    } finally {
      if (live.current) setBusy(false);
    }
  }, []);

  const removeDll = useCallback(async () => {
    if (!isTauri) {
      if (!isMockEnabled()) return null;
      mockState = { ...mockState, dllSource: "steam" };
      setStatus(mockState);
      publish(mockState);
      toast(lsLabel("Imported Lossless.dll removed"));
      return mockState;
    }
    if (live.current) setBusy(true);
    try {
      const next = await invoke<LosslessStatus>("lossless_scaling_remove_dll");
      if (live.current) setStatus(next);
      publish(next);
      toast(lsLabel("Imported Lossless.dll removed"));
      return next;
    } catch (cause) {
      reportError(cause, "Could not save Lossless Scaling settings");
      return null;
    } finally {
      if (live.current) setBusy(false);
    }
  }, []);

  const setDebugHud = useCallback(async (enabled: boolean) => {
    if (!isTauri) {
      if (!isMockEnabled()) return;
      mockState = { ...mockState, debugHud: enabled };
      setStatus(mockState);
      publish(mockState);
      return;
    }
    try {
      const next = await invoke<LosslessStatus>("lossless_scaling_set_debug_hud", { enabled });
      if (live.current) setStatus(next);
      publish(next);
    } catch (cause) {
      reportError(cause, "Could not save Lossless Scaling settings");
    }
  }, []);

  const { quickControls, controls } = useMemo<{ quickControls: LosslessControl[]; controls: LosslessControl[] }>(() => {
    if (!status.installed) return { quickControls: [], controls: [] };

    const fgOptions = ensureOption([
      { id: "Off", label: lsLabel("Off") },
      { id: "LSFG4", label: "LSFG 4" },
      { id: "LSFG3", label: "LSFG 3" },
      { id: "LSFG2", label: "LSFG 2" },
    ], profile.frameGeneration);

    const fgActive = profile.frameGeneration !== "Off";
    const fg34 = isLsfg3Or4(profile.frameGeneration);
    const fg2 = profile.frameGeneration === "LSFG2";
    const lsfgModeUpper = profile.lsfgMode.toUpperCase();

    const mode34Options = ensureOption([
      { id: "FIXED", label: lsLabel("Fixed") },
      { id: "ADAPTIVE", label: lsLabel("Adaptive") },
    ], lsfgModeUpper);

    const mode2Options = ensureOption([
      { id: "X2", label: "2x" },
      { id: "X3", label: "3x" },
      { id: "X4", label: "4x" },
    ], profile.lsfg2Mode.toUpperCase());

    const scalingOptions = ensureOption([
      { id: "Off", label: lsLabel("Off") },
      { id: "LS1", label: "LS1" },
      { id: "FSR", label: "AMD FSR" },
      { id: "NIS", label: "NVIDIA NIS" },
      { id: "SGSR", label: "SGSR" },
      { id: "BicubicCAS", label: "Bicubic CAS" },
      { id: "Anime4K", label: "Anime4K" },
      { id: "SharpBilinear", label: "Sharp Bilinear" },
      { id: "Integer", label: "Integer" },
      { id: "Nearest", label: "Nearest" },
    ], profile.scalingType);

    const syncOptions = ensureOption([
      { id: "DEFAULT", label: lsLabel("Default") },
      { id: "OFF", label: lsLabel("Off (allow tearing)") },
      { id: "VSYNC1", label: lsLabel("VSync (1x)") },
      { id: "VSYNC2", label: lsLabel("VSync (1/2)") },
      { id: "VSYNC3", label: lsLabel("VSync (1/3)") },
      { id: "VSYNC4", label: lsLabel("VSync (1/4)") },
    ], profile.syncMode);

    const captureOptions = ensureOption([
      { id: "WGC", label: "WGC" },
      { id: "DXGI", label: "DXGI" },
      { id: "GDI", label: "GDI" },
    ], profile.captureApi);

    const essential: LosslessControl[] = [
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

    if (fg34) {
      essential.push({
        id: "lossless:lsfgMode",
        field: "lsfgMode",
        label: lsLabel("Mode"),
        kind: "choice",
        value: lsfgModeUpper,
        options: mode34Options,
        select: (next) => setField("lsfgMode", next),
      });

      if (lsfgModeUpper === "ADAPTIVE") {
        const min = 30;
        const max = 360;
        const step = 5;
        const limit = max - min;
        const setTarget = (offset: number) => {
          const clamped = Math.max(0, Math.min(limit, Math.round(offset / step) * step));
          setField("lsfgTarget", min + clamped);
        };
        essential.push({
          id: "lossless:lsfgTarget",
          field: "lsfgTarget",
          label: lsLabel("Target frame rate"),
          kind: "slider",
          value: Math.max(0, Math.min(limit, profile.lsfgTarget - min)),
          scale: { max: limit, step, text: (offset) => `${min + offset} FPS` },
          set: setTarget,
          adjust: (dir) => setTarget(profile.lsfgTarget - min + dir * step),
        });
      } else {
        const min = 2;
        const max = 20;
        const step = 1;
        const limit = max - min;
        const setMult = (offset: number) => {
          const clamped = Math.max(0, Math.min(limit, Math.round(offset)));
          setField("lsfgMultiplier", min + clamped);
        };
        essential.push({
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
    } else if (fg2) {
      essential.push({
        id: "lossless:lsfg2Mode",
        field: "lsfg2Mode",
        label: lsLabel("Multiplier"),
        kind: "choice",
        value: profile.lsfg2Mode.toUpperCase(),
        options: mode2Options,
        select: (next) => setField("lsfg2Mode", next),
      });
    }

    essential.push(
      {
        id: "lossless:scalingType",
        field: "scalingType",
        label: lsLabel("Upscaling"),
        kind: "choice",
        value: profile.scalingType,
        options: scalingOptions,
        select: (next) => setField("scalingType", next),
      },
      {
        id: "lossless:drawFps",
        field: "drawFps",
        label: lsLabel("Show FPS"),
        kind: "toggle",
        value: profile.drawFps,
        set: (next) => setField("drawFps", next),
      },
    );

    const advanced: LosslessControl[] = [];

    if (fgActive) {
      const flowMin = 25;
      const flowMax = 100;
      const flowStep = 5;
      const flowLimit = flowMax - flowMin;
      const setFlow = (offset: number) => {
        const clamped = Math.max(0, Math.min(flowLimit, Math.round(offset / flowStep) * flowStep));
        setField("lsfgFlowScale", flowMin + clamped);
      };
      advanced.push(
        {
          id: "lossless:lsfgFlowScale",
          field: "lsfgFlowScale",
          label: lsLabel("Flow scale"),
          kind: "slider",
          value: Math.max(0, Math.min(flowLimit, profile.lsfgFlowScale - flowMin)),
          scale: { max: flowLimit, step: flowStep, text: (offset) => `${flowMin + offset}%` },
          set: setFlow,
          adjust: (dir) => setFlow(profile.lsfgFlowScale - flowMin + dir * flowStep),
        },
        {
          id: "lossless:lsfgPerformance",
          field: "lsfgPerformance",
          label: lsLabel("Performance mode"),
          kind: "toggle",
          value: profile.lsfgPerformance,
          set: (next) => setField("lsfgPerformance", next),
        },
      );
    }

    if (profile.scalingType !== "Off") {
      const setSharp = (val: number) => setField("sharpness", Math.max(0, Math.min(10, Math.round(val))));
      advanced.push({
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

    advanced.push(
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
      {
        id: "lossless:debugHud",
        field: "debugHud",
        label: lsLabel("Debug HUD"),
        kind: "toggle",
        value: status.debugHud,
        set: (next) => { void setDebugHud(next); },
      },
    );

    return { quickControls: essential, controls: [...essential, ...advanced] };
  }, [status.installed, status.debugHud, profile, setField, setDebugHud]);

  return {
    status,
    session,
    profile,
    selectedProfile: effectiveProfileName,
    setSelectedProfile,
    quickControls,
    controls,
    busy,
    toggleScale,
    installDll,
    removeDll,
    setField,
    refresh,
  };
}
