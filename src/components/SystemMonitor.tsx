import { AnimatePresence } from "motion/react";
import { ActionConfirmation } from "./ActionConfirmation";
import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { isTauri } from "../api";
import { failureCode } from "../failureCodes";
import { language, locale, t } from "../i18n";
import { navigationScrollBehavior, useInput } from "../input";
import { AsterIcon, SetupScroll, useHints, type Hint } from "../ui";
import "./system-monitor.css";

type Metric = number | null;
type Process = { pid: number; name: string; cpu: Metric; memory: number; startedAt: number; canEnd: boolean };
type DiskSample = { name: string; read: Metric; write: Metric };
type Telemetry = {
  cpu: Metric; gpu: Metric; memory: number; memoryTotal: number;
  download: Metric; upload: Metric; diskRead: Metric; diskWrite: Metric;
  disks?: DiskSample[];
};
type Sample = Telemetry & { processes: Process[] };
type TimedTelemetry = Telemetry & { at: number };
type Reading = { at: number; value: Metric };
type Sort = "name" | "pid" | "cpu" | "memory";
const fields = ["name", "pid", "cpu", "memory"] as const;
const labels: Record<Sort, string> = { name: "Name", pid: "PID", cpu: "CPU", memory: "Memory" };
const headings = new Map<string, string[]>([
  ["Memory", ["Memoria", "Mémoire", "Arbeitsspeicher", "Memoria", "Память"]],
  ["Network", ["Rete", "Réseau", "Netzwerk", "Red", "Сеть"]],
  ["Disk", ["Disco", "Disque", "Datenträger", "Disco", "Диск"]],
  ["Processes", ["Processi", "Processus", "Prozesse", "Procesos", "Процессы"]],
  ["Name", ["Nome", "Nom", "Name", "Nombre", "Имя"]],
  ["Upload", ["Invio", "Envoi", "Senden", "Envío", "Отправка"]],
  ["Write", ["Scrittura", "Écriture", "Schreiben", "Escritura", "Запись"]],
  ["Waiting for a sample", ["In attesa dei dati", "En attente des données", "Warte auf Messwerte", "Esperando datos", "Ожидание данных"]],
  ["System monitor unavailable", ["Monitor di sistema non disponibile", "Moniteur système indisponible", "Systemmonitor nicht verfügbar", "Monitor del sistema no disponible", "Монитор системы недоступен"]],
  ["This process is protected", ["Questo processo è protetto", "Ce processus est protégé", "Dieser Prozess ist geschützt", "Este proceso está protegido", "Этот процесс защищён"]],
  ["This process has already ended", ["Questo processo è già terminato", "Ce processus est déjà arrêté", "Dieser Prozess wurde bereits beendet", "Este proceso ya ha finalizado", "Этот процесс уже завершён"]],
  ["Could not end the process", ["Impossibile terminare il processo", "Impossible d’arrêter le processus", "Der Prozess konnte nicht beendet werden", "No se pudo finalizar el proceso", "Не удалось завершить процесс"]],
  ["Process ended", ["Processo terminato", "Processus arrêté", "Prozess beendet", "Proceso finalizado", "Процесс завершён"]],
]);
const locales = ["it", "fr", "de", "es", "ru"];
function label(key: string) { return headings.get(key)?.[locales.indexOf(language())] || t(key); }

function bytes(value: Metric | undefined, rate = false) {
  if (value == null || !Number.isFinite(value)) return "—";
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  const index = value > 0 ? Math.min(units.length - 1, Math.max(0, Math.floor(Math.log(value) / Math.log(1024)))) : 0;
  const result = new Intl.NumberFormat(locale(), { maximumFractionDigits: index ? 1 : 0 }).format(value / 1024 ** index);
  return `${result} ${units[index]}${rate ? "/s" : ""}`;
}

function percent(value: Metric | undefined) {
  return value == null || !Number.isFinite(value) ? "—" : new Intl.NumberFormat(locale(), { style: "percent", maximumFractionDigits: 0 }).format(value / 100);
}

const sampleInterval = 1200;
const windowLength = 41 * sampleInterval;
const maxReadings = 54;
const plotWidth = 240;
const plotHeight = 72;
const overscan = 20;
const pixelsPerMs = plotWidth / windowLength;
type Point = { x: number; y: number };
function hasReading(reading: Reading | undefined): reading is Reading & { value: number } {
  return reading?.value != null && Number.isFinite(reading.value);
}

function spark(values: Reading[], max: number) {
  const newest = values.at(-1);
  if (!newest) return [];
  const segments: Point[][] = [];
  let current: Point[] | null = null;
  let previousAt: number | undefined;
  for (const reading of values) {
    if (previousAt !== undefined && reading.at - previousAt > 3 * sampleInterval) current = null;
    previousAt = reading.at;
    if (!hasReading(reading)) { current = null; continue; }
    if (current == null) { current = []; segments.push(current); }
    const x = plotWidth + (reading.at - newest.at) * pixelsPerMs;
    const y = plotHeight - 3 - Math.min(1, Math.max(0, reading.value / max)) * (plotHeight - 9);
    current.push({ x, y });
  }
  if (hasReading(values[0])) {
    const first = segments[0][0];
    segments[0].unshift({ x: Math.min(-overscan, first.x - overscan), y: first.y });
  }
  if (hasReading(newest) && current) {
    // Hold the newest observation while waiting for telemetry. The entire tail
    // can leave the chart after a long idle without an exposed right endpoint.
    current.push({ x: 2 * plotWidth + overscan, y: current.at(-1)!.y });
  }
  return segments;
}

// The horizontal tangents keep every curve between its adjacent observed values.
function curve(points: Point[]) {
  return points.slice(1).reduce((path, point, index) => {
    const previous = points[index];
    const middle = ((previous.x + point.x) / 2).toFixed(1);
    return `${path} C${middle},${previous.y.toFixed(1)} ${middle},${point.y.toFixed(1)} ${point.x.toFixed(1)},${point.y.toFixed(1)}`;
  }, `M${points[0].x.toFixed(1)},${points[0].y.toFixed(1)}`);
}

function Sparkline({ history, second, limit }: { history: Reading[]; second?: Reading[]; limit?: number }) {
  const id = useId();
  const safeLimit = limit ?? Math.max(1, ...[...history, ...(second ?? [])].filter(hasReading).map(({ value }) => value));
  const first = spark(history, safeLimit);
  const secondary = second ? spark(second, safeLimit) : [];
  const gradientPath = first.filter((points) => points.length > 1).map((points) =>
    `${curve(points)} L${points.at(-1)!.x},${plotHeight} L${points[0].x},${plotHeight}Z`).join(" ");
  const paths = (segments: Point[][], dimmed = false) => segments.map((points, index) =>
    points.length === 1 ? <circle key={index} className={dimmed ? "monitor-point is-secondary" : "monitor-point"}
      cx={points[0].x} cy={points[0].y} r="2.3" /> :
      <path key={index} d={curve(points)} className={dimmed ? "monitor-line is-secondary" : "monitor-line"} />);
  return <svg className="monitor-sparkline" viewBox={`0 0 ${plotWidth} ${plotHeight}`} preserveAspectRatio="none" aria-hidden="true">
    <defs>
      <linearGradient id={id} x2="0" y2="1">
        <stop offset="0" stopColor="var(--accent)" stopOpacity=".3" />
        <stop offset="1" stopColor="var(--accent)" stopOpacity="0" />
      </linearGradient>
    </defs>
    <path d="M0 19h240M0 38h240M0 57h240" className="monitor-gridlines" />
    <g className="monitor-plot">
      <path d={gradientPath} fill={`url(#${id})`} />
      {paths(secondary, true)}
      {paths(first)}
    </g>
  </svg>;
}

type MetricCardData = { id: string; name: string; value: string; detail?: ReactNode; history: Reading[]; second?: Reading[]; limit?: number };
const metricIcons: Record<string, string> = { cpu: "emulator", gpu: "graphicsCard", memory: "memoryModule", network: "networkLink" };

function MetricCard({ id, name, value, detail, history, second, limit, focused, select }: MetricCardData & {
  focused: boolean; select(): void;
}) {
  return <section className={`monitor-metric${focused ? " is-focused" : ""}`} data-monitor-metric={id}
    aria-label={name} tabIndex={focused ? 0 : -1} onFocus={select}>
    <div className="monitor-metric-surface">
      <div className="monitor-metric-copy"><h3 title={name}><AsterIcon name={metricIcons[id] ?? "diskDrive"} /><span>{name}</span></h3>
        <strong>{value}</strong>{detail && <small>{detail}</small>}</div>
      <Sparkline history={history} second={second} limit={limit} />
    </div>
  </section>;
}

function memRatio(sample: Telemetry): Metric {
  return sample.memoryTotal ? 100 * sample.memory / sample.memoryTotal : null;
}

const processKey = ({ pid, startedAt }: Process) => `${pid}:${startedAt}`;

function updateMetricRailEdges(viewport: HTMLDivElement) {
  viewport.toggleAttribute("data-before", viewport.scrollLeft > 1);
  viewport.toggleAttribute("data-after", viewport.scrollWidth - viewport.clientWidth - viewport.scrollLeft > 1);
}

function revealMetric(viewport: HTMLDivElement, card: HTMLElement, behavior: ScrollBehavior) {
  const frame = viewport.getBoundingClientRect();
  const bounds = card.getBoundingClientRect();
  const style = getComputedStyle(viewport);
  const left = viewport.scrollLeft;
  const start = bounds.left - frame.left + left - parseFloat(style.scrollPaddingLeft);
  const end = bounds.right - frame.left + left - viewport.clientWidth + parseFloat(style.scrollPaddingRight);
  const target = Math.max(0, Math.min(start, Math.max(end, left), viewport.scrollWidth - viewport.clientWidth));
  // Cancel a previous scroll when the new focused card is already visible.
  viewport.scrollTo({ left: target, behavior: Math.abs(target - left) > .5 ? behavior : "instant" });
}

export function SystemMonitor({ back, priority }: { back: () => void; priority: number }) {
  const [history, setHistory] = useState<TimedTelemetry[]>([]);
  const [failed, setFailed] = useState(false);
  const [processes, setProcesses] = useState<Process[]>([]);
  const [metricId, setMetricId] = useState("cpu");
  const [metricDirection, setMetricDirection] = useState<"left" | "right">();
  const [selected, setSelected] = useState<string | null>(null);
  const [confirmation, setConfirmation] = useState<Process | null>(null);
  const [result, setResult] = useState("");
  const rail = useRef<HTMLDivElement>(null);
  const tableFrame = useRef<HTMLDivElement>(null);
  const previousIndex = useRef(0);
  const lastMove = useRef<"pad" | "pointer">("pad");
  const ending = useRef(false);

  useEffect(() => {
    if (!isTauri) { setFailed(true); return; }
    let live = true;
    let timer = 0;
    let captured = false;
    const poll = async () => {
      if (!document.hidden) {
        try {
          const data = await invoke<Sample>("system_monitor_sample", { includeProcesses: !captured });
          if (live) {
            const { processes, ...telemetry } = data;
            const at = performance.now();
            setHistory((previous) => {
              const cutoff = at - windowLength - overscan / pixelsPerMs;
              const earlier = previous.findLastIndex((item) => item.at < cutoff);
              return [...previous.slice(Math.max(0, earlier, previous.length - maxReadings + 1)), { ...telemetry, at }];
            });
            if (!captured) {
              setProcesses(processes.slice().sort((left, right) => right.memory - left.memory || left.pid - right.pid));
              captured = true;
            }
            setFailed(false);
          }
        } catch {
          if (live) setFailed(true);
        }
      }
      if (live) timer = window.setTimeout(poll, sampleInterval);
    };
    void poll();
    return () => { live = false; window.clearTimeout(timer); };
  }, []);

  const sample = history.at(-1);
  const latestAt = sample?.at;
  useLayoutEffect(() => {
    const viewport = rail.current;
    if (!viewport || latestAt === undefined) return;
    const motion = matchMedia("(prefers-reduced-motion: reduce)");
    let frame = 0;
    const update = (now: number) => {
      const advance = Math.max(0, Math.min(plotWidth, (now - latestAt) * pixelsPerMs));
      viewport.style.setProperty("--monitor-chart-shift", `${-advance}px`);
      if (advance < plotWidth) frame = requestAnimationFrame(update);
    };
    const applyPreference = () => {
      cancelAnimationFrame(frame);
      if (motion.matches) viewport.style.removeProperty("--monitor-chart-shift");
      else update(performance.now());
    };
    applyPreference();
    motion.addEventListener("change", applyPreference);
    return () => {
      cancelAnimationFrame(frame);
      motion.removeEventListener("change", applyPreference);
    };
  }, [latestAt]);
  const matchingIndex = selected === null ? -1 : processes.findIndex((process) => processKey(process) === selected);
  const activeIndex = matchingIndex >= 0 ? matchingIndex : Math.min(previousIndex.current, processes.length - 1);
  const active = selected === null ? undefined : processes[activeIndex];
  const activeKey = active && processKey(active);
  const readings = (measure: (item: Telemetry) => Metric) => history.map((item) => ({ at: item.at, value: measure(item) }));
  const trend = (field: keyof Pick<Sample, "cpu" | "gpu" | "download" | "upload" | "diskRead" | "diskWrite">) => readings((item) => item[field]);
  const subtitle = (key: string, value: Metric | undefined) => <>{label(key)} <b>{bytes(value, true)}</b></>;
  const metrics: MetricCardData[] = [
    { id: "cpu", name: "CPU", value: percent(sample?.cpu), history: trend("cpu"), limit: 100 },
    { id: "gpu", name: "GPU", value: percent(sample?.gpu), history: trend("gpu"), limit: 100 },
    { id: "memory", name: label("Memory"), value: percent(sample && memRatio(sample)),
      detail: sample && `${bytes(sample.memory)} / ${bytes(sample.memoryTotal)}`, history: readings(memRatio), limit: 100 },
    { id: "network", name: label("Network"), value: bytes(sample?.download, true), detail: subtitle("Upload", sample?.upload),
      history: trend("download"), second: trend("upload") },
    ...(sample?.disks?.length ? sample.disks.map((disk) => ({ id: `disk:${disk.name}`, name: `${label("Disk")} ${disk.name}`,
      value: bytes(disk.read, true), detail: subtitle("Write", disk.write),
      history: readings((item) => item.disks?.find(({ name }) => name === disk.name)?.read ?? null),
      second: readings((item) => item.disks?.find(({ name }) => name === disk.name)?.write ?? null),
    })) : [{ id: "disk", name: label("Disk"), value: bytes(sample?.diskRead, true), detail: subtitle("Write", sample?.diskWrite),
      history: trend("diskRead"), second: trend("diskWrite") }]),
  ];
  const metricIndex = Math.max(0, metrics.findIndex(({ id }) => id === metricId));
  const activeMetric = metrics[metricIndex].id;

  useLayoutEffect(() => {
    const viewport = rail.current;
    if (!viewport) return;
    updateMetricRailEdges(viewport);
    let width = viewport.clientWidth;
    const observer = new ResizeObserver(() => {
      updateMetricRailEdges(viewport);
      if (width !== viewport.clientWidth) {
        width = viewport.clientWidth;
        const metric = viewport.querySelector<HTMLElement>(".monitor-metric.is-focused");
        if (metric) revealMetric(viewport, metric, "instant");
      }
    });
    observer.observe(viewport);
    const wheel = (event: WheelEvent) => {
      if (event.ctrlKey || event.shiftKey || event.deltaX || !event.deltaY) return;
      const scale = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? viewport.clientWidth : 1;
      const max = viewport.scrollWidth - viewport.clientWidth;
      const left = Math.max(0, Math.min(max, viewport.scrollLeft + event.deltaY * scale));
      if (left === viewport.scrollLeft) return;
      event.preventDefault();
      viewport.scrollTo({ left, behavior: "instant" });
    };
    viewport.addEventListener("wheel", wheel, { passive: false });
    return () => { observer.disconnect(); viewport.removeEventListener("wheel", wheel); };
  }, []);

  useLayoutEffect(() => {
    const viewport = rail.current;
    if (!viewport) return;
    updateMetricRailEdges(viewport);
    if (activeKey || confirmation) return;
    const card = Array.from(viewport.children).find((child) => (child as HTMLElement).dataset.monitorMetric === activeMetric) as HTMLElement | undefined;
    if (!card) return;
    if (lastMove.current === "pad") card.focus({ preventScroll: true });
    revealMetric(viewport, card, navigationScrollBehavior(matchMedia("(prefers-reduced-motion: reduce)").matches, "x"));
  }, [activeKey, activeMetric, confirmation, metricIndex, metrics.length]);

  useLayoutEffect(() => {
    if (!activeKey) return;
    previousIndex.current = activeIndex;
    if (selected !== activeKey) { setSelected(activeKey); return; }
    if (lastMove.current === "pad" && !confirmation) {
      tableFrame.current?.querySelector("tr.is-focused")?.scrollIntoView({ block: "nearest",
        behavior: navigationScrollBehavior(matchMedia("(prefers-reduced-motion: reduce)").matches) });
    }
  }, [activeKey, activeIndex, selected, confirmation]);

  const selectRow = useCallback((process: Process, source: "pad" | "pointer") => {
    lastMove.current = source;
    setSelected(processKey(process));
  }, []);

  const askEnd = useCallback((process: Process) => {
    if (!process.canEnd || ending.current) return "edge";
    setResult("");
    setConfirmation(process);
  }, []);
  const endProcess = async (process: Process) => {
    if (ending.current) return;
    ending.current = true;
    setConfirmation(null);
    try {
      await invoke("system_monitor_end_process", { pid: process.pid, startedAt: process.startedAt });
      const ended = processKey(process);
      setProcesses((previous) => previous.filter((entry) => processKey(entry) !== ended));
      setResult("Process ended");
    } catch (error) {
      const message = String(error);
      const failure = failureCode(message);
      setResult(failure === "process.protected" || failure === "process.gone" ? message : "Could not end the process");
    } finally {
      ending.current = false;
    }
  };

  useInput((action, repeat) => {
    if (action === "home") return false;
    if (action === "b") return back();
    if (action === "left" || action === "right") {
      if (active) return "edge";
      const next = metrics[metricIndex + (action === "left" ? -1 : 1)];
      if (!next) return "edge";
      lastMove.current = "pad";
      setMetricDirection(action);
      setMetricId(next.id);
      return;
    }
    if (action === "a") return active && !repeat ? askEnd(active) : "silent";
    if (action === "up" || action === "down") {
      if (action === "up" && active && activeIndex === 0) {
        lastMove.current = "pad";
        return setSelected(null);
      }
      const step = action === "up" ? -1 : 1;
      const next = processes[(active ? activeIndex : -1) + step];
      if (next) return selectRow(next, "pad");
      return "edge";
    }
    return "silent";
  }, priority, !confirmation);
  const hints: Hint[] = [["dpad", "Move", true], ["b", "Back"]];
  if (active?.canEnd) hints.splice(1, 0, ["a", t("End process")]);
  useHints(hints, priority);

  const table = useMemo(() => <table>
          <thead><tr>{fields.map((field) => <th key={field} scope="col" aria-sort={field === "memory" ? "descending" : undefined}>
            {label(labels[field])}
          </th>)}<th scope="col" aria-label={t("End process")} /></tr></thead>
          <tbody>{processes.map((process) => {
            const key = processKey(process);
            const rowFocused = key === activeKey;
            return <tr key={key} data-monitor-process={key} className={rowFocused ? "is-focused" : undefined}
              tabIndex={rowFocused || (!active && process === processes[0]) ? 0 : -1}
              onClick={() => selectRow(process, "pointer")} onFocus={() => selectRow(process, "pointer")}>
              <td title={process.name}>{process.name}</td><td>{process.pid}</td><td>{percent(process.cpu)}</td><td>{bytes(process.memory)}</td>
              <td>{process.canEnd && <button type="button" className="monitor-end-process" tabIndex={rowFocused ? 0 : -1}
                aria-label={`${t("End process")} ${process.name}`} title={t("End process")}
                onClick={(event) => { event.stopPropagation(); selectRow(process, "pointer"); askEnd(process); }}>
                <span aria-hidden="true">×</span>
              </button>}</td>
            </tr>;
          })}</tbody>
        </table>, [active, activeKey, askEnd, processes, selectRow]);

  return <section className="system-monitor" aria-labelledby="system-monitor-title">
    <header className="monitor-heading"><h2 id="system-monitor-title">{t("System monitor")}</h2></header>
    <div className="monitor-metrics" ref={rail} data-monitor-direction={metricDirection}
      onScroll={(event) => updateMetricRailEdges(event.currentTarget)}>
      {metrics.map((metric) => <MetricCard key={metric.id} {...metric} focused={!active && activeMetric === metric.id}
        select={() => {
          if (!active && activeMetric === metric.id) return;
          lastMove.current = "pointer";
          setMetricDirection(undefined);
          setSelected(null);
          setMetricId(metric.id);
        }} />)}
    </div>
    <div className="monitor-processes">
      <header className="monitor-process-heading"><h3>{label("Processes")}{sample && <small>{processes.length}</small>}</h3>
        {result && <p className="monitor-state" role="status">{label(result)}</p>}
      </header>
      {!sample && <p className="monitor-state" role="status">{label(failed ? "System monitor unavailable" : "Waiting for a sample")}</p>}
      {!!sample && <SetupScroll label={label("Processes")} className="monitor-table-frame"
        frameClassName="is-panel-list monitor-table-scroll" viewportRef={tableFrame}>
        {table}
      </SetupScroll>}
    </div>
    <AnimatePresence>{confirmation && <ActionConfirmation key={processKey(confirmation)} title={t("End {name}?", { name: confirmation.name })}
      description={t("Unsaved changes in this process may be lost.")} confirmLabel={t("End process")}
      close={() => setConfirmation(null)} confirm={() => void endProcess(confirmation)} priority={priority + 1} />}</AnimatePresence>
  </section>;
}
