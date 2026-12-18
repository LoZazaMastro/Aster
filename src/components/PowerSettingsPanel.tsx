import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";
import { patchAster } from "../aster";
import { language, t } from "../i18n";
import { useStore } from "../store";
import { PanelList, type PanelRow, type PreferenceOption } from "../ui";
import { AsterIcon } from "./AsterIcon";
import { AsterLoader } from "./AsterLoader";
import "./power-settings.css";

declare module "../types" {
  interface AsterSettings { keepAwakeForSteamDownloads?: boolean }
}

type Plan = { id: string; name: string };
type Source = "ac" | "battery";
const powerModes = ["efficiency", "balanced", "performance"] as const;
type Mode = typeof powerModes[number];
type Status = {
  activePlan: string;
  plans: Plan[];
  boost?: { source: Source; mode: number; modes: number[] } | null;
  profile?: { source: Source; mode: Mode } | null;
};
type Control = "plan" | "profile" | "boost";
const modeLabels: Record<Mode, string> = { efficiency: "Best power efficiency", balanced: "Balanced", performance: "Best performance" };

const labels: Record<string, string[]> = {
  "Power and processor": ["Alimentazione e processore", "Alimentation et processeur", "Stromversorgung und Prozessor", "Energía y procesador", "Питание и процессор"],
  "Windows power plan": ["Piano di alimentazione Windows", "Mode de gestion de l’alimentation Windows", "Windows-Energiesparplan", "Plan de energía de Windows", "План электропитания Windows"],
  "Windows power mode": ["Modalità di alimentazione Windows", "Mode d’alimentation Windows", "Windows-Energiemodus", "Modo de energía de Windows", "Режим питания Windows"],
  "Best power efficiency": ["Massima efficienza energetica", "Efficacité énergétique optimale", "Beste Energieeffizienz", "Máxima eficiencia energética", "Максимальная энергоэффективность"],
  "Balanced": ["Bilanciata", "Équilibré", "Ausbalanciert", "Equilibrado", "Сбалансированный"],
  "Best performance": ["Prestazioni migliori", "Performances optimales", "Beste Leistung", "Máximo rendimiento", "Максимальная производительность"],
  "CPU boost": ["Boost CPU", "Boost du processeur", "CPU-Boost", "Impulso de CPU", "Ускорение процессора"],
  "Plugged in": ["Alimentazione da rete", "Sur secteur", "Netzbetrieb", "Conectado a la corriente", "Питание от сети"],
  "On battery": ["Alimentazione a batteria", "Sur batterie", "Akkubetrieb", "Con batería", "Питание от батареи"],
  "Maximum": ["Massimo", "Maximum", "Maximum", "Máximo", "Максимум"],
  "Efficient": ["Efficiente", "Efficace", "Effizient", "Eficiente", "Эффективный"],
  "Efficient maximum": ["Massimo efficiente", "Maximum efficace", "Effizientes Maximum", "Máximo eficiente", "Эффективный максимум"],
  "Windows preset {n}": ["Profilo Windows {n}", "Profil Windows {n}", "Windows-Vorgabe {n}", "Perfil de Windows {n}", "Профиль Windows {n}"],
  "Power settings unavailable": ["Impostazioni di alimentazione non disponibili", "Paramètres d’alimentation indisponibles", "Energieeinstellungen nicht verfügbar", "Los ajustes de energía no están disponibles", "Параметры питания недоступны"],
  "The active power plan or power source changed": ["Il piano o la fonte di alimentazione è cambiata. Seleziona di nuovo.", "Le mode ou la source d’alimentation a changé. Sélectionnez à nouveau.", "Energiesparplan oder Stromquelle wurden geändert. Bitte erneut auswählen.", "Cambió el plan o la fuente de energía. Vuelve a seleccionar.", "План или источник питания изменился. Повторите выбор."],
  "Windows could not apply that power setting": ["Windows non è riuscito ad applicare l’impostazione", "Windows n’a pas pu appliquer ce paramètre d’alimentation", "Windows konnte diese Energieeinstellung nicht anwenden", "Windows no pudo aplicar el ajuste de energía", "Windows не удалось применить параметр питания"],
  "Windows could not restore the previous processor boost setting": ["Windows non è riuscito a ripristinare il boost CPU precedente", "Windows n’a pas pu rétablir le réglage de boost précédent", "Windows konnte die vorherige CPU-Boost-Einstellung nicht wiederherstellen", "Windows no pudo restaurar el ajuste anterior del impulso de CPU", "Windows не удалось восстановить прежний режим ускорения процессора"],
  "Stay awake during Steam downloads": ["Evita la sospensione durante i download di Steam", "Éviter la veille pendant les téléchargements Steam", "Ruhezustand bei Steam-Downloads verhindern", "Evitar la suspensión durante descargas de Steam", "Не переходить в сон при загрузках Steam"],
  "Could not save the Steam download setting": ["Impossibile salvare l’impostazione per i download di Steam", "Impossible d’enregistrer le réglage de téléchargement Steam", "Die Einstellung für Steam-Downloads konnte nicht gespeichert werden", "No se pudo guardar el ajuste de descargas de Steam", "Не удалось сохранить настройку загрузок Steam"],
  "How Windows trades speed for consumption right now.": ["Come Windows bilancia velocità e consumi in questo momento.", "L’équilibre actuel de Windows entre vitesse et consommation.", "Wie Windows gerade Tempo und Verbrauch abwägt.", "Cómo equilibra Windows ahora velocidad y consumo.", "Как Windows сейчас сочетает скорость и расход энергии."],
  "The set of Windows power rules in use.": ["L’insieme di regole di alimentazione di Windows in uso.", "L’ensemble de règles d’alimentation Windows utilisé.", "Der Satz von Windows-Energieregeln, der gerade gilt.", "El conjunto de reglas de energía de Windows en uso.", "Действующий набор правил электропитания Windows."],
  "How far the processor may push past its base speed.": ["Quanto il processore può spingersi oltre la sua velocità di base.", "Jusqu’où le processeur peut dépasser sa vitesse de base.", "Wie weit der Prozessor über sein Grundtempo hinausgehen darf.", "Cuánto puede superar el procesador su velocidad base.", "Насколько процессор может превышать базовую скорость."],
  "The PC stays on until Steam has finished downloading.": ["Il PC resta acceso finché Steam non ha finito di scaricare.", "Le PC reste allumé jusqu’à la fin des téléchargements Steam.", "Der PC bleibt an, bis Steam fertig heruntergeladen hat.", "El PC sigue encendido hasta que Steam termina de descargar.", "ПК не засыпает, пока Steam не закончит загрузку."],
};
const languages = ["it", "fr", "de", "es", "ru"];
const supportedNames = ["Off", "On", "Maximum", "Efficient", "Efficient maximum"];
const label = (key: string) => labels[key]?.[languages.indexOf(language())] || t(key);
const modeName = (mode: number) => supportedNames[mode] ? label(supportedNames[mode]) : label("Windows preset {n}").replace("{n}", String(mode));
const sourceName = (source: Source) => label(source === "ac" ? "Plugged in" : "On battery");
const errorLabel = (error: unknown) => Object.hasOwn(labels, String(error)) ? String(error) : "Windows could not apply that power setting";

export function PowerSettingsPanel({ onClose, priority }: { onClose: () => void; priority: number }) {
  const keepAwake = useStore((state) => state.settings?.aster?.keepAwakeForSteamDownloads) === true;
  const [status, setStatus] = useState<Status>();
  const [error, setError] = useState("");
  const [pending, setPending] = useState(false);
  const selectionContext = useRef<{ plan: string; source?: Source } | null>(null);
  const active = useRef(false);
  const writing = useRef(false);
  const revision = useRef(0);

  const refresh = async () => {
    const readRevision = revision.current;
    try {
      const current = await invoke<Status>("power_settings_status");
      if (active.current && readRevision === revision.current && !writing.current) {
        setStatus(current);
        setError((message) => message === "Power settings unavailable" ? "" : message);
      }
    } catch {
      if (active.current && readRevision === revision.current && !writing.current) {
        setError((message) => message || "Power settings unavailable");
      }
    }
  };

  useEffect(() => {
    active.current = true;
    void refresh();
    const timer = window.setInterval(() => { if (!writing.current && !document.hidden) void refresh(); }, 5000);
    return () => { active.current = false; revision.current++; window.clearInterval(timer); };
  }, []);

  const write = async (apply: () => Promise<Status | void>, failure = errorLabel) => {
    if (writing.current) return;
    writing.current = true;
    revision.current++;
    setPending(true);
    setError("");
    try {
      const current = await apply();
      if (current && active.current) setStatus(current);
    } catch (cause) {
      if (active.current) {
        setError(failure(cause));
      }
    } finally {
      writing.current = false;
      if (active.current) { setPending(false); void refresh(); }
    }
  };

  const select = (key: Control, args: { plan: string } | { mode: Mode | number }) => {
    const context = selectionContext.current;
    if (!status || !context) return;
    void write(() => invoke<Status>(`power_settings_set_${key}`, { ...args, expectedPlan: context.plan, source: context.source }));
  };

  const selectStayAwake = (enabled: boolean) => {
    if (enabled === keepAwake) return;
    void write(async () => {
      try {
        await patchAster({ keepAwakeForSteamDownloads: enabled });
      } catch (error) {
        useStore.setState(({ settings }) => {
          if (settings?.aster?.keepAwakeForSteamDownloads !== enabled) return {};
          return { settings: { ...settings, aster: { ...settings.aster, keepAwakeForSteamDownloads: keepAwake } } };
        });
        throw error;
      }
    }, () => "Could not save the Steam download setting");
  };

  const boost = status?.boost;
  const profile = status?.profile;
  const commonSource = profile && boost && profile.source !== boost.source ? undefined : profile?.source ?? boost?.source;
  const describe = (key: Control, rowLabel: string, icon: string, about: string, value: string, options: PreferenceOption[], source?: Source): PanelRow => {
    const display = options.find((item) => item.id === value)?.label;
    return {
      id: key,
      label: label(rowLabel),
      leading: <AsterIcon name={icon} />,
      detail: source && source !== commonSource ? ` · ` : label(about),
      choice: {
        value,
        display,
        // Keep the trigger focused while Windows applies the change.
        options: pending ? [] : options,
        onOpen: () => {
          if (!status) return;
          selectionContext.current = { plan: status.activePlan, source };
          setError("");
        },
        onSelect: (id) => {
          if (id === value || !options.some((item) => item.id === id)) return;
          const args = key === "plan" ? { plan: id } : { mode: key === "boost" ? Number(id) : id as Mode };
          void select(key, args);
        },
      },
    };
  };
  const rows: PanelRow[] = [
    ...(profile ? [describe("profile", "Windows power mode", "battery", "How Windows trades speed for consumption right now.", profile.mode, powerModes.map((mode) => ({
      id: mode, label: label(modeLabels[mode]),
    })), profile.source)] : []),
    ...(status?.plans.length ? [describe("plan", "Windows power plan", "plug", "The set of Windows power rules in use.", status.activePlan,
      status.plans.map(({ id, name }) => ({ id, label: name })))] : []),
    ...(boost ? [describe("boost", "CPU boost", "activity", "How far the processor may push past its base speed.", String(boost.mode),
      boost.modes.map((mode) => ({ id: String(mode), label: modeName(mode) })), boost.source)] : []),
    ...(status ? [{ id: "steam-awake", label: label("Stay awake during Steam downloads"), leading: <AsterIcon name="download" />,
      detail: label("The PC stays on until Steam has finished downloading."),
      choice: {
        value: keepAwake ? "on" : "off",
        options: pending ? [] : [{ id: "off", label: t("Off") }, { id: "on", label: t("On") }],
        onSelect: (id: string) => selectStayAwake(id === "on"),
      },
    }] : []),
  ];
  const loading = !error && (!status || pending);
  const description = error ? label(error) : undefined;

  return <div className="power-settings-panel">
    <PanelList title={label("Power and processor")} rows={rows} onClose={onClose}
      overlay={false} inputPriority={priority} themedScroll>
      {commonSource && <p className="power-settings-source">{sourceName(commonSource)}</p>}
      {(description || loading) && <p className="power-settings-status" role={error ? "alert" : "status"} aria-label={loading ? t("Loading…") : undefined}>{loading ? <AsterLoader decorative delay={200} /> : description}</p>}
    </PanelList>
  </div>;
}
