import { useSyncExternalStore } from "react";
import { isTauri } from "./api";
import { publicJson, weather, type Weather } from "./asterApi";

export type WeatherPlace = {
  id: number;
  name: string;
  latitude: number;
  longitude: number;
  district?: string;
  region?: string;
  country?: string;
};

declare module "./types" {
  interface AsterSettings { weatherPlace?: WeatherPlace }
}

type GeocodingResult = Pick<WeatherPlace, "id" | "name" | "latitude" | "longitude" | "country"> & {
  admin1?: string;
  admin2?: string;
};

const optionalName = (value: unknown) => typeof value === "string" ? value.trim() || undefined : undefined;

export async function searchWeatherPlaces(query: string, language: string): Promise<WeatherPlace[]> {
  const name = query.trim();
  if (name.length < 2) return [];
  const params = new URLSearchParams({ name, language, count: "8", format: "json" });
  const response = await publicJson<{ results?: GeocodingResult[] }>(`https://geocoding-api.open-meteo.com/v1/search?${params}`);
  const entries = new Map<number, WeatherPlace>();
  for (const result of Array.isArray(response?.results) ? response.results : []) {
    if (!result || !Number.isSafeInteger(result.id) || typeof result.name !== "string" || !result.name.trim()
      || !Number.isFinite(result.latitude) || Math.abs(result.latitude) > 90
      || !Number.isFinite(result.longitude) || Math.abs(result.longitude) > 180 || entries.has(result.id)) continue;
    entries.set(result.id, {
      id: result.id, name: result.name.trim(), latitude: result.latitude, longitude: result.longitude,
      district: optionalName(result.admin2), region: optionalName(result.admin1), country: optionalName(result.country),
    });
  }
  return [...entries.values()].slice(0, 8);
}

export function weatherCoordinates(place: WeatherPlace) {
  return `${place.latitude},${place.longitude}`;
}

export function weatherPlaceDetails(place: WeatherPlace) {
  const names = new Set([place.name.toLocaleLowerCase()]);
  const details = [place.district, place.region, place.country].filter((name): name is string => {
    if (!name || names.has(name.toLocaleLowerCase())) return false;
    names.add(name.toLocaleLowerCase());
    return true;
  });
  return details.length ? details.join(", ") : `${place.latitude.toFixed(3)}, ${place.longitude.toFixed(3)}`;
}

export const WEATHER_REFRESH_MS = 15 * 60_000;
const cache = new Map<string, { until: number; forecast: Weather }>();
const pending = new Map<string, Promise<Weather>>();
const weatherListeners = new Set<() => void>();

export const weatherCacheKey = (place: string, language: string, imperial: boolean) => `${place}|${imperial}|${language}`;
export const cachedForecast = (key: string) => cache.get(key)?.forecast;
function subscribeToWeather(listener: () => void) {
  weatherListeners.add(listener);
  return () => { weatherListeners.delete(listener); };
}

export function useCachedForecast(key: string) {
  return useSyncExternalStore(subscribeToWeather, () => cachedForecast(key));
}

/** In the browser preview, localStorage «aster.weatherMock» swaps in a realistic scenario
 *  (see devWeatherMock.ts). Development builds only: production always asks Aster. */
function loadForecast(place: string, language: string, imperial: boolean): Promise<Weather> {
  const mock = import.meta.env.DEV && !isTauri ? localStorage.getItem("aster.weatherMock") : null;
  if (mock) return import("./devWeatherMock").then(({ devWeather }) => devWeather(mock, place, imperial));
  return weather(place, language, imperial);
}

export function fetchWeatherForecast(place: string, language: string, imperial: boolean, force = false) {
  const key = weatherCacheKey(place, language, imperial);
  const found = cache.get(key);
  if (!force && found && found.until > Date.now()) return Promise.resolve(found.forecast);
  const existing = pending.get(key);
  if (existing) return existing;
  const request = loadForecast(place, language, imperial).then((forecast) => {
    if (!Number.isFinite(forecast?.current?.temperature_2m)) throw new Error("Weather is unavailable");
    // A little short of the refresh: the next timed refresh came just before this and was served the
    // same copy, so the weather was renewed every other time (30 minutes instead of 15).
    cache.set(key, { forecast, until: Date.now() + WEATHER_REFRESH_MS - 60_000 });
    const oldest = cache.keys().next().value;
    if (cache.size > 16 && oldest !== undefined) cache.delete(oldest);
    weatherListeners.forEach((listener) => listener());
    return forecast;
  }).finally(() => pending.delete(key));
  pending.set(key, request);
  return request;
}

export function weatherConditionName(code: number) {
  if (code === 0) return "Clear";
  if (code <= 2) return "Partly cloudy";
  if (code === 3) return "Overcast";
  if (code <= 48) return "Fog";
  if (code >= 95) return "Thunderstorms";
  if ((code >= 71 && code <= 77) || code >= 85) return "Snow";
  return "Rain";
}
