// Development only: realistic Open-Meteo-shaped forecasts for the browser preview, picked with
// localStorage «aster.weatherMock» = "night" | "rain" | "sun", optionally "@HH:MM" for the local
// time (e.g. "rain@14:10"). weatherLocations.ts imports this file only under import.meta.env.DEV.
import type { Weather } from "./asterApi";

const ZONE = "Europe/Rome";
const pad = (value: number) => String(value).padStart(2, "0");

function wallClock(ms: number) {
  const parts = Object.fromEntries(new Intl.DateTimeFormat("en-GB", {
    timeZone: ZONE, year: "numeric", month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit", hourCycle: "h23",
  }).formatToParts(new Date(ms)).map(({ type, value }) => [type, value]));
  return `${parts.year}-${parts.month}-${parts.day}T${parts.hour}:${parts.minute}`;
}

type Scenario = {
  code: (hour: number) => number;
  /** By hour of the forecast (0 = today 00:00), so the curve follows the day. */
  temp: (hour: number) => number;
  rain: (hour: number) => number;
  current: { apparent: number; humidity: number; wind: number; gusts: number; direction: number; precipitation: number; pressure: number; visibility: number };
  days: { min: number; max: number; code: number; rain: number; uv: number }[];
  sunrise: string; sunset: string;
};

const wave = (hour: number, low: number, high: number) =>
  low + (high - low) * (1 - Math.cos(((hour % 24) - 4) / 24 * Math.PI * 2)) / 2;

const SCENARIOS: Record<string, Scenario> = {
  // A clear late-November night in Milan, the case Andrea saw: cold, still, dry.
  night: {
    code: (h) => h < 30 ? 0 : h < 40 ? 2 : h < 60 ? 3 : h < 80 ? 61 : 1,
    temp: (h) => Math.round(wave(h, 1, 10) * 10) / 10,
    rain: (h) => h < 40 ? 0 : h < 60 ? 10 : h < 80 ? 55 + (h % 5) * 6 : 5,
    current: { apparent: 2, humidity: 82, wind: 6, gusts: 11, direction: 98, precipitation: 0, pressure: 1027, visibility: 24_140 },
    days: [{ min: 2, max: 9, code: 0, rain: 0, uv: 1.4 }, { min: 1, max: 10, code: 2, rain: 5, uv: 1.6 },
      { min: 3, max: 8, code: 3, rain: 20, uv: 0.9 }, { min: 5, max: 9, code: 61, rain: 80, uv: 0.6 }, { min: 2, max: 11, code: 1, rain: 10, uv: 1.8 }],
    sunrise: "07:34", sunset: "16:44",
  },
  // A rainy, windy afternoon: rain now, easing in the evening, back tomorrow; gusts over 70 km/h.
  rain: {
    code: (h) => h < 4 ? 63 : h < 6 ? 61 : h < 9 ? 3 : h < 16 ? 2 : h < 24 ? 61 : h < 30 ? 95 : 3,
    temp: (h) => Math.round(wave(h, 5, 10) * 10) / 10,
    rain: (h) => h < 4 ? 90 - h * 4 : h < 6 ? 60 - (h - 4) * 20 : h < 16 ? 10 - (h % 3) * 5 : h < 30 ? 70 + (h % 4) * 5 : 25,
    current: { apparent: 2, humidity: 94, wind: 46, gusts: 74, direction: 215, precipitation: 2.4, pressure: 994, visibility: 3_200 },
    days: [{ min: 5, max: 10, code: 63, rain: 95, uv: 0.8 }, { min: 6, max: 12, code: 95, rain: 85, uv: 1.1 },
      { min: 4, max: 9, code: 3, rain: 30, uv: 1.3 }, { min: 1, max: 7, code: 71, rain: 60, uv: 0.7 }, { min: -2, max: 6, code: 0, rain: 0, uv: 2.1 }],
    sunrise: "07:34", sunset: "16:44",
  },
  // A hot summer day: strong sun, high UV, a storm on the third day.
  sun: {
    code: (h) => h < 30 ? 0 : h < 50 ? 1 : h < 60 ? 95 : 0,
    temp: (h) => Math.round(wave(h, 21, 34) * 10) / 10,
    rain: (h) => h < 50 ? 0 : h < 60 ? 65 : 0,
    current: { apparent: 36, humidity: 41, wind: 12, gusts: 22, direction: 300, precipitation: 0, pressure: 1016, visibility: 42_000 },
    days: [{ min: 21, max: 34, code: 0, rain: 0, uv: 8.6 }, { min: 22, max: 35, code: 1, rain: 5, uv: 9.1 },
      { min: 20, max: 29, code: 95, rain: 70, uv: 5.2 }, { min: 18, max: 27, code: 2, rain: 15, uv: 7.4 }, { min: 19, max: 31, code: 0, rain: 0, uv: 11.2 }],
    sunrise: "05:42", sunset: "21:12",
  },
};

export function devWeather(spec: string, place: string, imperial: boolean): Weather & { devOffset: number } {
  const [name, time] = spec.split("@");
  const scenario = SCENARIOS[name] ?? SCENARIOS.night;
  let now = Date.now();
  if (/^\d{2}:\d{2}$/.test(time ?? "")) {
    const today = wallClock(now).slice(0, 10);
    // Shift «now» so the local wall clock reads the requested time today.
    const [hh, mm] = time.split(":").map(Number);
    const [ch, cm] = wallClock(now).slice(11).split(":").map(Number);
    now += ((hh * 60 + mm) - (ch * 60 + cm)) * 60_000;
    if (wallClock(now).slice(0, 10) !== today) now -= 86_400_000;
  }
  const local = wallClock(now);
  const day0 = local.slice(0, 10);
  const startHour = Number(local.slice(11, 13));
  const days = Array.from({ length: 5 }, (_, index) => {
    const date = new Date(day0 + "T12:00:00Z");
    date.setUTCDate(date.getUTCDate() + index);
    return date.toISOString().slice(0, 10);
  });
  const hours = days.flatMap((day) => Array.from({ length: 24 }, (_, hour) => `${day}T${pad(hour)}:00`));
  const f = (celsius: number) => imperial ? Math.round((celsius * 1.8 + 32) * 10) / 10 : celsius;
  const offset = (index: number) => index - startHour;
  const isDay = (stamp: string) => {
    const clock = stamp.slice(11, 16);
    return clock >= scenario.sunrise && clock < scenario.sunset ? 1 : 0;
  };
  const currentTime = local.slice(0, 14) + pad(Math.floor(Number(local.slice(14, 16)) / 15) * 15);
  const { current } = scenario;
  const kmh = (value: number) => imperial ? Math.round(value / 1.609) : value;
  return {
    place, unit: imperial ? "°F" : "°C", zone: ZONE, retrievedAt: now / 1000, devOffset: now - Date.now(),
    windUnit: imperial ? "mph" : "km/h", precipitationUnit: imperial ? "in" : "mm", pressureUnit: "hPa", visibilityUnit: imperial ? "ft" : "m",
    current: {
      time: currentTime, temperature_2m: f(scenario.temp(startHour)), apparent_temperature: f(current.apparent), weather_code: scenario.code(0),
      relative_humidity_2m: current.humidity, wind_speed_10m: kmh(current.wind), wind_gusts_10m: kmh(current.gusts),
      wind_direction_10m: current.direction, precipitation: imperial ? Math.round(current.precipitation / 25.4 * 100) / 100 : current.precipitation,
      pressure_msl: current.pressure, visibility: imperial ? current.visibility / .3048 : current.visibility, is_day: isDay(currentTime),
    },
    hourly: {
      time: hours,
      temperature_2m: hours.map((_, index) => f(scenario.temp(index))),
      weather_code: hours.map((_, index) => scenario.code(Math.max(0, offset(index)))),
      precipitation_probability: hours.map((_, index) => Math.max(0, Math.min(100, Math.round(scenario.rain(Math.max(0, offset(index))))))),
      is_day: hours.map(isDay),
    },
    daily: {
      time: days,
      temperature_2m_min: scenario.days.map(({ min }) => f(min)),
      temperature_2m_max: scenario.days.map(({ max }) => f(max)),
      weather_code: scenario.days.map(({ code }) => code),
      precipitation_probability_max: scenario.days.map(({ rain }) => rain),
      sunrise: days.map((day) => `${day}T${scenario.sunrise}`),
      sunset: days.map((day) => `${day}T${scenario.sunset}`),
      uv_index_max: scenario.days.map(({ uv }) => uv),
    },
  };
}
