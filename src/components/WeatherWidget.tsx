import { formatCalendarDate } from "../clock";
import { AsterLoader } from "./AsterLoader";
import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode, type RefObject } from "react";
import { useIsPresent, useReducedMotion } from "motion/react";
import type { Weather } from "../asterApi";
import { Panel } from "../design";
import { language, locale, t } from "../i18n";
import { navigationScrollBehavior, useInput } from "../input";
import { useStore } from "../store";
import { fetchWeatherForecast, useCachedForecast, WEATHER_REFRESH_MS, weatherCacheKey, weatherConditionName, weatherCoordinates } from "../weatherLocations";
import { AsterIcon } from "./AsterIcon";
import { useHints, type Hint } from "./Hints";
import { SetupScroll } from "./SetupScroll";
import { SetupWeather } from "./SetupWeather";
import { WeatherMark } from "./WeatherMark";
import "./weather-widget.css";

/* The weather page is one bento board that scrolls with the pad, after Apple Weather's and Pixel
   Weather's modules: «Now» and «Next days» side by side, «Next hours» as a full-width strip with
   the temperature curve and the rain bars drawn through it, then one card per kind of detail
   (wind, sun, UV, air, pressure, precipitation). Every card is a focus stop, so the D-pad walks
   the board in four directions and the scroll follows the focus. */

type Clock = Intl.DateTimeFormatOptions;
const number = (value: unknown): value is number => typeof value === "number" && Number.isFinite(value);
const degrees = (value: unknown) => number(value) ? Math.round(value) + "°" : "";
const clamp = (value: number, low = 0, high = 1) => Math.min(high, Math.max(low, value));
const capitalize = (text: string) => text ? text[0].toLocaleUpperCase(locale()) + text.slice(1) : text;
const isWet = (code: unknown) => number(code) && code >= 51;

function localTimestamp(value: string | null | undefined, options: Intl.DateTimeFormatOptions) {
  if (!value) return "";
  // Open-Meteo supplies wall-clock times for the location, so formatting in UTC
  // preserves the displayed hour and date across the viewer's own time zone.
  const date = new Date(value.length === 10 ? value + "T12:00:00Z" : value + "Z");
  return Number.isFinite(date.getTime())
    ? formatCalendarDate(new Intl.DateTimeFormat(locale(), { ...options, timeZone: "UTC" }), date) : "";
}

/** The wall clock at the forecast's place, as Open-Meteo writes it ("2026-11-30T23:27"). */
function placeClock(ms: number, zone: string) {
  try {
    const parts = Object.fromEntries(new Intl.DateTimeFormat("en-GB", {
      timeZone: zone, year: "numeric", month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit", hourCycle: "h23",
    }).formatToParts(new Date(ms)).map(({ type, value }) => [type, value]));
    return `${parts.year}-${parts.month}-${parts.day}T${parts.hour}:${parts.minute}`;
  } catch { return ""; }
}
const minutesOf = (stamp: string | null | undefined) => stamp && stamp.length >= 16 ? Number(stamp.slice(11, 13)) * 60 + Number(stamp.slice(14, 16)) : NaN;

function fetchTime(forecast: Weather, options: Intl.DateTimeFormatOptions) {
  if (!number(forecast.retrievedAt)) return "";
  const date = new Date(forecast.retrievedAt * 1000);
  if (!Number.isFinite(date.getTime())) return "";
  try { return date.toLocaleTimeString(locale(), { ...options, timeZone: forecast.zone }); }
  catch { return date.toLocaleTimeString(locale(), options); }
}

const celsius = (value: number, unit: string) => unit.includes("F") ? (value - 32) / 1.8 : value;
/** Apple-style temperature scale: violet below freezing, blue, teal, green, yellow, orange, red. */
const TEMPERATURE_STOPS: [number, [number, number, number]][] = [
  [-10, [124, 124, 255]], [0, [74, 168, 255]], [9, [60, 201, 180]], [16, [150, 214, 84]],
  [22, [255, 207, 58]], [28, [255, 138, 61]], [36, [255, 77, 77]],
];
function temperatureColor(value: number) {
  const first = TEMPERATURE_STOPS[0], last = TEMPERATURE_STOPS[TEMPERATURE_STOPS.length - 1];
  if (value <= first[0]) return `rgb(${first[1].join(" ")})`;
  if (value >= last[0]) return `rgb(${last[1].join(" ")})`;
  const upper = TEMPERATURE_STOPS.findIndex(([stop]) => stop >= value);
  const [a, from] = TEMPERATURE_STOPS[upper - 1], [b, to] = TEMPERATURE_STOPS[upper];
  const mix = (value - a) / (b - a);
  return `rgb(${from.map((channel, index) => Math.round(channel + (to[index] - channel) * mix)).join(" ")})`;
}
function temperatureGradient(low: number, high: number) {
  const stops = [0, .33, .66, 1].map((step) => temperatureColor(low + (high - low) * step));
  return `linear-gradient(90deg, ${stops.join(", ")})`;
}

type HourCell = { key: string; time: string; label: string; dayMark: boolean; temperature?: number; code?: number; isDay?: boolean; rain?: number };

function hourCells(forecast: Weather, clock: Clock): HourCell[] {
  const { hourly, current } = forecast;
  const times = hourly?.time ?? [];
  const start = times.findIndex((time) => time > current.time);
  if (start < 0) return [];
  const isDay = (index: number) => number(hourly.is_day?.[index]) ? hourly.is_day?.[index] === 1 : undefined;
  const now: HourCell = {
    key: "now", time: current.time, label: t("Now"), dayMark: false, temperature: current.temperature_2m, code: current.weather_code,
    isDay: number(current.is_day) ? current.is_day === 1 : undefined, rain: start > 0 ? hourly.precipitation_probability?.[start - 1] : undefined,
  };
  return [now, ...times.slice(start, start + 24).map((time, offset) => {
    const index = start + offset;
    const dayMark = time.slice(11, 13) === "00";
    return {
      key: time, time, dayMark,
      label: dayMark ? capitalize(localTimestamp(time.slice(0, 10), { weekday: "short" })) : localTimestamp(time, clock),
      temperature: hourly.temperature_2m?.[index], code: hourly.weather_code?.[index], isDay: isDay(index), rain: hourly.precipitation_probability?.[index],
    };
  })];
}

function speedText(value: unknown, unit: string | undefined) {
  return number(value) && unit ? Math.round(value) + " " + unit : "";
}
const kmh = (value: number, unit: string | undefined) => unit === "mph" ? value * 1.609 : unit === "m/s" ? value * 3.6 : unit === "kn" ? value * 1.852 : value;

/** One or two short sentences under the temperature: what the next hours hold. */
function summary(forecast: Weather, cells: HourCell[], clock: Clock) {
  const hours = cells.slice(1);
  const at = (cell: HourCell) => localTimestamp(cell.time, clock);
  const now = forecast.current;
  const lines: string[] = [];
  if (isWet(now.weather_code)) {
    const dry = hours.slice(0, 12).find((cell) => !isWet(cell.code) && (!number(cell.rain) || cell.rain < 40));
    lines.push(dry ? t("Rain easing around {time}.", { time: at(dry) }) : t("Rain for the next few hours."));
  } else {
    const rain = hours.slice(0, 12).find((cell) => isWet(cell.code) || (number(cell.rain) && cell.rain >= 50));
    if (rain) lines.push(t("Rain likely from around {time}.", { time: at(rain) }));
    else if (number(now.weather_code)) {
      const condition = weatherConditionName(now.weather_code);
      const change = hours.slice(0, 12).findIndex((cell) => number(cell.code) && weatherConditionName(cell.code) !== condition);
      if (change < 0 || change >= 3) lines.push(t("{condition} for the next {hours} hours.", { condition: t(condition), hours: change < 0 ? Math.min(12, hours.length) : change }));
      else {
        const next = hours[change];
        lines.push(t("{condition} from around {time}.", { condition: t(weatherConditionName(next.code as number)), time: at(next) }));
      }
    }
  }
  // Then the temperature still to come: tonight's low after dark, the afternoon's high by day.
  const coming = hours.slice(0, 12).map(({ temperature }) => temperature).filter(number);
  if (coming.length && number(now.temperature_2m)) {
    const night = now.is_day === 0;
    const low = Math.min(...coming), high = Math.max(...coming);
    if (night && low < now.temperature_2m - .5) lines.push(t("Low of {temperature} overnight.", { temperature: degrees(low) }));
    else if (!night && high > now.temperature_2m + .5 && Number(now.time.slice(11, 13)) < 16) lines.push(t("Up to {temperature} later today.", { temperature: degrees(high) }));
  }
  if (number(now.wind_gusts_10m) && kmh(now.wind_gusts_10m, forecast.windUnit) >= 50)
    lines.push(t("Gusts up to {speed}.", { speed: speedText(now.wind_gusts_10m, forecast.windUnit) }));
  return lines.join(" ");
}

const COMPASS = ["From the north", "From the northeast", "From the east", "From the southeast", "From the south", "From the southwest", "From the west", "From the northwest"];
function windStrength(speed: number) {
  return speed < 2 ? "Calm" : speed < 20 ? "Light breeze" : speed < 39 ? "Moderate wind" : speed < 62 ? "Strong wind" : "Gale";
}
function uvLevel(value: number) {
  return value < 3 ? "Low" : value < 6 ? "Moderate" : value < 8 ? "High" : value < 11 ? "Very high" : "Extreme";
}

/** Magnus formula: the dew point from temperature and relative humidity, good to ±0.4 °C. */
function dewPoint(temperature: number, humidity: number, unit: string) {
  const c = celsius(temperature, unit);
  const gamma = Math.log(clamp(humidity, 1, 100) / 100) + 17.62 * c / (243.12 + c);
  const dew = 243.12 * gamma / (17.62 - gamma);
  return unit.includes("F") ? dew * 1.8 + 32 : dew;
}

function Value({ value, unit, className = "" }: { value: string; unit?: string; className?: string }) {
  return <p className={`cc-wx-value ${className}`}><strong>{value}</strong>{unit && <span>{unit}</span>}</p>;
}

function DetailCard({ id, icon, title, focused, onFocusCard, className = "", children }: {
  id: string; icon: string; title: string; focused: boolean; onFocusCard: (id: string) => void; className?: string; children: ReactNode;
}) {
  return <Panel className={`cc-wx-card cc-wx-detail ${className}`} focusable focused={focused} tabIndex={-1} data-weather-nav={id}
    aria-label={title} eyebrow={<><AsterIcon name={icon} />{title}</>}
    onFocus={() => onFocusCard(id)} onPointerDown={() => onFocusCard(id)}>
    {children}
  </Panel>;
}

function Compass({ direction }: { direction: number }) {
  const letters = [["N", 0], ["E", 90], ["S", 180], ["W", 270]] as const;
  return <svg className="cc-wx-compass" viewBox="0 0 120 120" aria-hidden="true">
    <circle className="cc-wx-compass-ring" cx="60" cy="60" r="52" />
    {Array.from({ length: 36 }, (_, index) => <line key={index} className={index % 9 === 0 ? "is-major" : ""}
      x1="60" y1={index % 9 === 0 ? 8 : 10} x2="60" y2="15" transform={`rotate(${index * 10} 60 60)`} />)}
    {letters.map(([letter, angle]) => {
      const radians = angle * Math.PI / 180;
      return <text key={letter} x={60 + Math.sin(radians) * 37} y={60 - Math.cos(radians) * 37} dominantBaseline="central" textAnchor="middle">{t(letter)}</text>;
    })}
    {/* The arrow travels with the wind: it points where the air is going, its tail where it comes from. */}
    <g transform={`rotate(${direction + 180} 60 60)`}>
      <line className="cc-wx-compass-shaft" x1="60" y1="80" x2="60" y2="46" />
      <path className="cc-wx-compass-head" d="M60 34 68 50H52Z" />
      <circle className="cc-wx-compass-tail" cx="60" cy="83" r="4" />
    </g>
  </svg>;
}

/** A day drawn as a wave: above the line while the sun is up, the dot is now. */
function SunArc({ sunrise, sunset, now }: { sunrise: number; sunset: number; now: number }) {
  const day = sunset - sunrise;
  const night = 1440 - day;
  const height = (minute: number) => {
    if (minute >= sunrise && minute <= sunset) return Math.sin(Math.PI * (minute - sunrise) / day);
    const since = (minute - sunset + 1440) % 1440;
    return -.45 * Math.sin(Math.PI * since / night);
  };
  const x = (minute: number) => 4 + minute / 1440 * 392;
  const y = (minute: number) => 62 - height(minute) * 50;
  const points = Array.from({ length: 97 }, (_, index) => index * 15);
  const curve = points.map((minute, index) => `${index ? "L" : "M"}${x(minute).toFixed(1)} ${y(minute).toFixed(1)}`).join(" ");
  const daylight = points.filter((minute) => minute >= sunrise && minute <= sunset);
  const lit = [sunrise, ...daylight, sunset].map((minute, index) => `${index ? "L" : "M"}${x(minute).toFixed(1)} ${y(minute).toFixed(1)}`).join(" ");
  const up = now >= sunrise && now <= sunset;
  return <div className="cc-wx-sun-plot"><svg className="cc-wx-sun-arc" viewBox="0 0 400 90" preserveAspectRatio="none" aria-hidden="true">
    <path className="cc-wx-sun-fill" d={`${lit} Z`} />
    <path className="cc-wx-sun-curve" d={curve} vectorEffect="non-scaling-stroke" />
    <line className="cc-wx-sun-horizon" x1="0" x2="400" y1="62" y2="62" vectorEffect="non-scaling-stroke" />
  </svg>
  <i className={`cc-wx-sun-dot${up ? " is-up" : ""}`} style={{ left: `${x(now) / 4}%`, top: `${y(now) / 90 * 100}%` }} /></div>;
}

function Meter({ value, className = "", style }: { value: number; className?: string; style?: CSSProperties }) {
  return <span className={`cc-wx-meter ${className}`} style={style} aria-hidden="true"><i style={{ left: `${clamp(value) * 100}%` }} /></span>;
}

export function WeatherWidget({ back, priority }: { back: () => void; priority: number }) {
  const city = useStore((state) => state.settings?.aster?.weatherCity)?.trim() ?? "";
  const place = useStore((state) => state.settings?.aster?.weatherPlace);
  const imperial = useStore((state) => !!state.settings?.aster?.weatherImperial);
  const timeFormat = useStore((state) => state.settings?.aster?.timeFormat);
  const query = place ? weatherCoordinates(place) : city;
  const code = language();
  const key = weatherCacheKey(query, code, imperial);
  const data = useCachedForecast(key);
  const [failedKey, setFailedKey] = useState<string>();
  const [editing, setEditing] = useState(false);
  const [focus, setFocus] = useState("");
  const [tick, setTick] = useState(0);
  const panel = useRef<HTMLElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const strip = useRef<HTMLDivElement>(null);
  const lastMove = useRef(-Infinity);
  const present = useIsPresent();
  const reduced = useReducedMotion();
  const active = present && !!query && !editing;
  const clock: Clock = {
    hour: "2-digit", minute: "2-digit",
    hourCycle: timeFormat === "12" ? "h12" : timeFormat === "24" ? "h23" : undefined,
  };

  useEffect(() => {
    if (!query || !present) return;
    let active = true;
    let refreshing = false;
    const refresh = () => {
      if (document.hidden || refreshing) return;
      refreshing = true;
      void fetchWeatherForecast(query, code, imperial).then(() => {
        if (active) setFailedKey(undefined);
      }, () => {
        if (active) setFailedKey(key);
      }).finally(() => { refreshing = false; });
    };
    refresh();
    const timer = window.setInterval(refresh, WEATHER_REFRESH_MS);
    document.addEventListener("visibilitychange", refresh);
    return () => {
      active = false;
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", refresh);
    };
  }, [query, code, imperial, key, present]);
  // The local clock and the sun's place move while the page is open.
  useEffect(() => {
    if (!active) return;
    const timer = window.setInterval(() => setTick((value) => value + 1), 30_000);
    return () => window.clearInterval(timer);
  }, [active]);

  const failed = failedKey === key;
  const element = (id: string) => panel.current?.querySelector<HTMLElement>(`[data-weather-nav="${CSS.escape(id)}"]`) ?? null;

  /** Keeps the focused stop in view: the whole card when it fits, with its header. */
  const reveal = (target: HTMLElement, smooth: boolean) => {
    const viewport = scroller.current;
    const behavior = smooth ? navigationScrollBehavior(!!reduced) : "instant";
    const row = strip.current;
    if (row?.contains(target)) {
      const cell = target.getBoundingClientRect();
      const bounds = row.getBoundingClientRect();
      const margin = cell.width * .75;
      const delta = cell.left < bounds.left + margin ? cell.left - bounds.left - margin
        : cell.right > bounds.right - margin ? cell.right - bounds.right + margin : 0;
      if (Math.abs(delta) > 1) row.scrollBy({ left: delta, behavior: smooth ? navigationScrollBehavior(!!reduced, "x") : "instant" });
    }
    if (!viewport?.contains(target)) return;
    const card = (target.closest(".cc-wx-card") as HTMLElement | null) ?? target;
    const box = card.getBoundingClientRect();
    const view = viewport.getBoundingClientRect();
    const pad = Math.max(12, view.height * .035);
    let delta = 0;
    if (box.top < view.top + pad) delta = box.top - view.top - pad;
    else if (box.bottom > view.bottom - pad) delta = Math.min(box.bottom - view.bottom + pad, box.top - view.top - pad);
    // The last row takes the source line under it along, so the board ends cleanly.
    const rest = viewport.scrollHeight - viewport.clientHeight - viewport.scrollTop - delta;
    if (delta > 0 && rest < view.height * .2) delta += rest;
    if (Math.abs(delta) > 1) viewport.scrollBy({ top: delta, behavior });
  };

  const moveTo = (id: string, smooth = true) => {
    const target = element(id);
    if (!target) return "edge" as const;
    setFocus(id);
    target.focus({ preventScroll: true });
    reveal(target, smooth);
  };

  /** Spatial navigation over the board's focus stops; the hour strip moves cell by cell. */
  const nextStop = (from: HTMLElement, direction: "up" | "down" | "left" | "right") => {
    const row = strip.current;
    if (row?.contains(from) && (direction === "left" || direction === "right")) {
      const next = direction === "left" ? from.previousElementSibling : from.nextElementSibling;
      return next instanceof HTMLElement && next.dataset.weatherNav ? next : null;
    }
    const origin = from.getBoundingClientRect();
    const rowBounds = row?.getBoundingClientRect();
    const vertical = direction === "up" || direction === "down";
    const sign = direction === "down" || direction === "right" ? 1 : -1;
    let best: HTMLElement | null = null;
    let score = Infinity;
    for (const candidate of panel.current?.querySelectorAll<HTMLElement>("[data-weather-nav]") ?? []) {
      if (candidate === from) continue;
      const box = candidate.getBoundingClientRect();
      // Only the hours the strip shows are reachable from outside it.
      if (row?.contains(candidate) && rowBounds && (box.left < rowBounds.left - 1 || box.right > rowBounds.right + 1)) continue;
      const along = vertical ? (sign > 0 ? box.top - origin.bottom : origin.top - box.bottom) : (sign > 0 ? box.left - origin.right : origin.left - box.right);
      const centre = vertical ? (box.top + box.bottom - origin.top - origin.bottom) / 2 : (box.left + box.right - origin.left - origin.right) / 2;
      if (centre * sign <= 1 || along < -Math.min(origin.height, origin.width) / 2) continue;
      const across = vertical ? Math.max(0, box.left - origin.right, origin.left - box.right) : Math.max(0, box.top - origin.bottom, origin.top - box.bottom);
      // Sideways moves stay on the same row of cards: nothing beside means the edge.
      if (!vertical && across > 0) continue;
      const offset = vertical ? Math.abs((box.left + box.right - origin.left - origin.right) / 2) : Math.abs((box.top + box.bottom - origin.top - origin.bottom) / 2);
      const value = Math.max(0, along) + across * 4 + offset * .05;
      if (value < score) { score = value; best = candidate; }
    }
    return best;
  };

  /** The board opens on its first stop, scrolled to the top; the location is changed with Start. */
  const firstStop = () => {
    const first = panel.current?.querySelector<HTMLElement>("[data-weather-nav]");
    if (!first?.dataset.weatherNav) return;
    setFocus(first.dataset.weatherNav);
    first.focus({ preventScroll: true });
    scroller.current?.scrollTo({ top: 0, behavior: "instant" });
  };
  useLayoutEffect(() => {
    if (active) firstStop();
  }, [active]);
  // The forecast can arrive after the page opens, and a stop can vanish when it refreshes.
  useLayoutEffect(() => {
    if (active && !element(focus)) firstStop();
  });

  useInput((action, repeat) => {
    if (action === "home") return false;
    if (action === "b") return back();
    if (action === "menu") return repeat ? "silent" : setEditing(true);
    const current = element(focus);
    if (!current) return "silent";
    if (action === "up" || action === "down" || action === "left" || action === "right") {
      const next = nextStop(current, action);
      if (!next?.dataset.weatherNav) return "edge";
      const now = performance.now();
      const smooth = !repeat && now - lastMove.current >= 200;
      lastMove.current = now;
      return moveTo(next.dataset.weatherNav, smooth);
    }
    return "silent";
  }, priority, active);
  const hints: Hint[] = [["menu", "Change location"], ["b", "Back"], ["home", "Close"]];
  useHints(hints, priority, active);

  if (editing || !query) return <div className="cc-weather-location">
    <SetupWeather controlCenter priority={priority} onBack={query ? () => setEditing(false) : back} onNext={() => setEditing(false)} />
  </div>;

  const subtitle = place?.name ?? data?.place ?? city;
  const pick = (id: string) => setFocus(id);

  return <section className="cc-widget-page cc-weather-page" ref={panel} aria-label={t("Weather")}>
    {data ? <SetupScroll label={t("Weather")} className="cc-wx-scroll" frameClassName="is-panel-list cc-wx-scroll-frame" viewportRef={scroller}>
      <Board data={data} subtitle={subtitle} clock={clock} imperial={imperial} focus={focus} pick={pick} strip={strip} failed={failed} tick={tick} />
    </SetupScroll> : <div className="cc-wx-waiting">
      {failed ? <p className="cc-weather-status" role="status">{t("Weather is unavailable")}</p>
        : <AsterLoader variant="block" delay={200} label={t("Loading weather…")} />}
    </div>}
  </section>;
}

function Board({ data, subtitle, clock, imperial, focus, pick, strip, failed, tick }: {
  data: Weather; subtitle: string; clock: Clock; imperial: boolean; focus: string; pick: (id: string) => void;
  strip: RefObject<HTMLDivElement | null>; failed: boolean; tick: number;
}) {
  const { current: now, daily, unit } = data;
  void tick;
  // The browser preview's scenarios can pretend another time of day (devWeatherMock.ts).
  const offset = (data as Weather & { devOffset?: number }).devOffset;
  const instant = Date.now() + (number(offset) ? offset : 0);
  const wall = placeClock(instant, data.zone) || now.time;
  const today = Math.max(0, (daily?.time ?? []).indexOf(wall.slice(0, 10)) >= 0 ? daily.time.indexOf(wall.slice(0, 10)) : daily?.time?.indexOf(now.time.slice(0, 10)) ?? 0);
  const cells = hourCells(data, clock);
  const numeric = new Intl.NumberFormat(locale(), { maximumFractionDigits: 1 });
  const high = daily?.temperature_2m_max?.[today];
  const low = daily?.temperature_2m_min?.[today];
  const temperatureLabel = number(now.temperature_2m) ? Math.round(now.temperature_2m) + " " + unit : undefined;
  const sentence = summary(data, cells, clock);
  const updated = fetchTime(data, clock);
  const condition = number(now.weather_code) ? t(weatherConditionName(now.weather_code)) : "";

  // Hourly strip: one shared scale for the curve, rain bars scaled to 100%.
  const temperatures = cells.map(({ temperature }) => temperature).filter(number);
  const coldest = Math.min(...temperatures), warmest = Math.max(...temperatures);
  const spread = Math.max(1, warmest - coldest);
  const level = (value: number) => 80 - (value - coldest) / spread * 48;
  // A dry day folds the rain row away instead of drawing 25 empty bars.
  const showRain = cells.some(({ rain }) => number(rain) && rain > 0);

  // Days: a shared range so every bar sits on the same scale.
  const days = (daily?.time ?? []).slice(today, today + 5).map((time, offset) => {
    const index = today + offset;
    return { time, index, low: daily.temperature_2m_min?.[index], high: daily.temperature_2m_max?.[index], code: daily.weather_code?.[index], rain: daily.precipitation_probability_max?.[index] };
  });
  const lows = days.map(({ low }) => low).filter(number), highs = days.map(({ high }) => high).filter(number);
  const floor = Math.min(...lows, ...highs), ceiling = Math.max(...lows, ...highs);
  const range = Math.max(1, ceiling - floor);

  // Details.
  const windUnit = data.windUnit;
  const windSpeed = now.wind_speed_10m;
  const direction = now.wind_direction_10m;
  const sunrise = daily?.sunrise?.[today], sunset = daily?.sunset?.[today];
  const rise = minutesOf(sunrise), set = minutesOf(sunset), minute = minutesOf(wall);
  const sunUp = minute >= rise && minute < set;
  const beforeSunrise = minute < rise;
  const tomorrowRise = daily?.sunrise?.[today + 1];
  const daylight = set - rise;
  const uv = daily?.uv_index_max?.[today];
  const humidity = now.relative_humidity_2m;
  const dew = number(humidity) && number(now.temperature_2m) ? dewPoint(now.temperature_2m, humidity, unit) : undefined;
  const distance = imperial ? 1609.344 : 1000;
  const visibilityKm = number(now.visibility) && now.visibility >= 0 ? now.visibility * (data.visibilityUnit === "ft" ? .3048 : 1) / 1000 : undefined;
  const visibility = visibilityKm === undefined ? undefined : visibilityKm * 1000 / distance;
  const pressureUnit = data.pressureUnit ?? "hPa";
  const pressure = now.pressure_msl;
  const hpa = number(pressure) ? (pressureUnit.toLowerCase().includes("inhg") ? pressure * 33.8639 : pressure) : undefined;
  const todayRain = daily?.precipitation_probability_max?.[today];
  const nextRain = cells.slice(1).find((cell) => isWet(cell.code) || (number(cell.rain) && cell.rain >= 50));
  const precipitation = number(now.precipitation) && data.precipitationUnit
    ? new Intl.NumberFormat(locale(), { maximumFractionDigits: 2 }).format(now.precipitation) + " " + data.precipitationUnit : "";

  const card = (id: string) => ({ id, focused: focus === id, onFocusCard: pick });

  return <div className="cc-wx-board">
    {failed && <p className="cc-weather-status cc-wx-wide" role="status">{t("Showing the last available forecast")}</p>}

    <section className="cc-wx-card cc-wx-now" aria-label={t("Now")}>
      <header className="cc-wx-now-head">
        <h3>{subtitle}</h3>
        {wall && <span>{t("Local time {time}", { time: localTimestamp(wall, clock) })}</span>}
      </header>
      <div className="cc-wx-now-main">
        {number(now.weather_code) && <WeatherMark code={now.weather_code} isDay={number(now.is_day) ? now.is_day === 1 : undefined} />}
        <p className="cc-wx-now-temperature" aria-label={temperatureLabel}><strong>{degrees(now.temperature_2m)}</strong></p>
        <div className="cc-wx-now-facts">
          {condition && <b>{condition}</b>}
          {(number(high) || number(low)) && <span>{[number(high) && t("High {temperature}", { temperature: degrees(high) }), number(low) && t("Low {temperature}", { temperature: degrees(low) })].filter(Boolean).join("  ·  ")}</span>}
          {number(now.apparent_temperature) && <span>{t("Feels like {temperature}", { temperature: degrees(now.apparent_temperature) })}</span>}
        </div>
      </div>
      {sentence && <p className="cc-wx-now-summary">{sentence}</p>}
    </section>

    {days.length > 0 && <Panel className="cc-wx-card cc-wx-days" aria-label={t("Next days")} eyebrow={<><AsterIcon name="weather" />{t("Next days")}</>}>
      <ol>
        {days.map((day, offset) => {
          const id = "day-" + day.time;
          const label = offset === 0 ? t("Today") : capitalize(localTimestamp(day.time, { weekday: "long" }));
          const name = number(day.code) ? t(weatherConditionName(day.code)) : "";
          const from = number(day.low) ? (day.low - floor) / range : 0;
          const to = number(day.high) ? (day.high - floor) / range : 1;
          const showNow = offset === 0 && number(now.temperature_2m);
          return <li key={day.time} className={`ui-row cc-wx-day${focus === id ? " is-focused" : ""}`} tabIndex={-1} data-weather-nav={id}
            aria-label={[label, name, number(day.rain) && day.rain > 0 && t("Precipitation chance {percent}%", { percent: day.rain }),
              t("High {temperature}", { temperature: degrees(day.high) }), t("Low {temperature}", { temperature: degrees(day.low) })].filter(Boolean).join(", ")}
            onFocus={() => pick(id)} onPointerDown={() => pick(id)}>
            <b className="cc-wx-day-name">{label}</b>
            <span className="cc-wx-day-icon">{number(day.code) && <WeatherMark code={day.code} />}</span>
            <span className={`cc-wx-rain-chance${number(day.rain) && day.rain >= 30 ? " is-likely" : ""}`}>{number(day.rain) && day.rain > 0 ? day.rain + "%" : ""}</span>
            <span className="cc-wx-day-low">{degrees(day.low)}</span>
            <span className="cc-wx-range" aria-hidden="true">
              <i style={{ left: `${from * 100}%`, right: `${(1 - to) * 100}%`,
                backgroundImage: number(day.low) && number(day.high) ? temperatureGradient(celsius(day.low, unit), celsius(day.high, unit)) : undefined }} />
              {showNow && <b style={{ left: `${clamp((now.temperature_2m - floor) / range) * 100}%` }} />}
            </span>
            <span className="cc-wx-day-high">{degrees(day.high)}</span>
          </li>;
        })}
      </ol>
    </Panel>}

    {cells.length > 1 && <Panel className="cc-wx-card cc-wx-hours cc-wx-wide" aria-label={t("Next hours")}
      eyebrow={<><AsterIcon name="clock" />{t("Next hours")}</>}
      aside={<span className="cc-wx-legend" aria-hidden="true"><i className="is-line" />{t("Temperature")}{showRain && <><i className="is-rain" />{t("Precipitation chance")}</>}</span>}>
      <div className={`cc-wx-strip${showRain ? "" : " is-dry"}`} ref={strip} role="list" aria-label={t("Hourly forecast")}>
        {cells.map((cell, index) => {
          const id = "hour-" + cell.key;
          const value = cell.temperature;
          const previous = cells[index - 1]?.temperature, following = cells[index + 1]?.temperature;
          const y = number(value) ? level(value) : undefined;
          const from = number(previous) && y !== undefined ? (level(previous) + y) / 2 : y;
          const to = number(following) && y !== undefined ? (level(following) + y) / 2 : y;
          const rain = number(cell.rain) ? Math.round(cell.rain) : undefined;
          const name = number(cell.code) ? t(weatherConditionName(cell.code)) : "";
          return <div key={cell.key} role="listitem" tabIndex={-1} data-weather-nav={id}
            className={`cc-wx-hour${focus === id ? " is-focused" : ""}${cell.dayMark ? " is-day-start" : ""}${index === 0 ? " is-now" : ""}`}
            aria-label={[cell.dayMark ? localTimestamp(cell.time, { weekday: "long", hour: "2-digit", minute: "2-digit" }) : cell.label, name, degrees(value),
              rain ? t("Precipitation chance {percent}%", { percent: rain }) : ""].filter(Boolean).join(", ")}
            onFocus={() => pick(id)} onPointerDown={() => pick(id)}>
            <time dateTime={cell.time}>{cell.label}</time>
            <span className="cc-wx-hour-icon">{number(cell.code) && <WeatherMark code={cell.code} isDay={cell.isDay} />}</span>
            <span className="cc-wx-hour-plot">
              {y !== undefined && <>
                <svg viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">
                  <path d={`M0 ${from} L50 ${y} L100 ${to}`} vectorEffect="non-scaling-stroke" />
                </svg>
                <i className="cc-wx-hour-dot" style={{ top: `${y}%` }} />
                <b style={{ top: `${y}%` }}>{degrees(value)}</b>
              </>}
            </span>
            {showRain && <span className={`cc-wx-hour-rain${rain && rain >= 30 ? " is-likely" : ""}${!rain ? " is-dry" : ""}`}>
              <i style={{ height: `${rain ?? 0}%` }} />
              <small>{rain ? rain + "%" : ""}</small>
            </span>}
          </div>;
        })}
      </div>
    </Panel>}

    {number(windSpeed) && <DetailCard {...card("wind")} icon="weatherWind" title={t("Wind")} className="cc-wx-wind">
      <div className="cc-wx-split">
        <div className="cc-wx-facts">
          <Value value={String(Math.round(windSpeed))} unit={windUnit} />
          <b className="cc-wx-label">{t(windStrength(kmh(windSpeed, windUnit)))}</b>
          {number(now.wind_gusts_10m) && <span>{t("Gusts {speed}", { speed: speedText(now.wind_gusts_10m, windUnit) })}</span>}
          {number(direction) && <span>{t(COMPASS[Math.round(((direction % 360) + 360) % 360 / 45) % 8])}</span>}
        </div>
        {number(direction) && <Compass direction={direction} />}
      </div>
    </DetailCard>}

    {number(rise) && number(set) && set > rise && <DetailCard {...card("sun")} icon={sunUp ? "weatherSunset" : "weatherSunrise"} title={t("Sun")} className="cc-wx-sun">
      <Value className="is-sentence" value={sunUp ? t("Sunset at {time}", { time: localTimestamp(sunset, clock) })
        : t("Sunrise at {time}", { time: localTimestamp(beforeSunrise ? sunrise : tomorrowRise ?? sunrise, clock) })} />
      <span className="cc-wx-caption">{t("{hours} h {minutes} min of daylight", { hours: Math.floor(daylight / 60), minutes: daylight % 60 })}</span>
      <div className="cc-wx-sun-chart">
        <SunArc sunrise={rise} sunset={set} now={number(minute) ? minute : rise} />
        <span style={{ left: `${(4 + rise / 1440 * 392) / 4}%` }}><AsterIcon name="weatherSunrise" />{t("Sunrise")} <b>{localTimestamp(sunrise, clock)}</b></span>
        <span style={{ left: `${(4 + set / 1440 * 392) / 4}%` }}><AsterIcon name="weatherSunset" />{t("Sunset")} <b>{localTimestamp(sunset, clock)}</b></span>
      </div>
    </DetailCard>}

    {number(uv) && <DetailCard {...card("uv")} icon="displayBrightness" title={t("UV index")} className="cc-wx-uv">
      <Value value={numeric.format(Math.round(uv))} unit={t("Today’s peak")} />
      <b className="cc-wx-label">{t(uvLevel(uv))}</b>
      <Meter className="is-uv" value={uv / 12} />
      <span className="cc-wx-caption">{t(uv >= 3 ? "Sun protection recommended" : "No protection needed")}</span>
    </DetailCard>}

    {(number(humidity) || visibility !== undefined) && <DetailCard {...card("air")} icon="weatherHumidity" title={t("Air and humidity")} className="cc-wx-air">
      <div className="cc-wx-pair">
        {number(humidity) && <div>
          <span className="cc-wx-caption">{t("Humidity")}</span>
          <Value value={Math.round(humidity) + "%"} />
          <Meter className="is-fill" value={humidity / 100} />
          {dew !== undefined && <span>{t("Dew point {temperature}", { temperature: degrees(dew) })}</span>}
        </div>}
        {visibility !== undefined && visibilityKm !== undefined && <div>
          <span className="cc-wx-caption">{t("Visibility")}</span>
          <Value value={numeric.format(visibility >= 10 ? Math.round(visibility) : visibility)} unit={imperial ? "mi" : "km"} />
          <Meter className="is-fill" value={visibilityKm / 20} />
          <span>{t(visibilityKm >= 20 ? "Excellent" : visibilityKm >= 10 ? "Good" : visibilityKm >= 4 ? "Reduced" : "Poor")}</span>
        </div>}
      </div>
    </DetailCard>}

    {hpa !== undefined && number(pressure) && <DetailCard {...card("pressure")} icon="activity" title={t("Pressure")} className="cc-wx-pressure">
      <Value value={numeric.format(Math.round(pressure * (pressureUnit.toLowerCase().includes("inhg") ? 100 : 1)) / (pressureUnit.toLowerCase().includes("inhg") ? 100 : 1))} unit={pressureUnit} />
      <b className="cc-wx-label">{t(hpa < 1005 ? "Low pressure" : hpa > 1022 ? "High pressure" : "Normal pressure")}</b>
      <Meter className="is-pressure" value={(hpa - 970) / 80} />
      <span className="cc-wx-caption">{hpa < 1005 ? t("Often unsettled weather") : hpa > 1022 ? t("Usually settled weather") : t("At sea level")}</span>
    </DetailCard>}

    <DetailCard {...card("rain")} icon="weatherHumidity" title={t("Precipitation")} className="cc-wx-rain">
      {number(todayRain) ? <>
        <Value value={Math.round(todayRain) + "%"} className={todayRain >= 30 ? "is-rain" : ""} />
        <b className="cc-wx-label">{t("Chance today")}</b>
      </> : <Value value={precipitation || "–"} />}
      {precipitation && number(todayRain) && <span>{t("{amount} now", { amount: precipitation })}</span>}
      <span className="cc-wx-caption">{isWet(now.weather_code) ? summary({ ...data, current: { ...now, wind_gusts_10m: null } }, cells, clock)
        : nextRain ? t("Next rain around {time}", { time: localTimestamp(nextRain.time, clock) }) : t("No rain expected in the next 24 hours")}</span>
    </DetailCard>

    <p className="cc-weather-attribution cc-wx-wide">Open-Meteo{updated && <span> · {t("Updated at {time}", { time: updated })}</span>}</p>
  </div>;
}
