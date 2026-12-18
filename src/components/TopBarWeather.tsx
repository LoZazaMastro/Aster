import { useEffect } from "react";
import { language, t } from "../i18n";
import { useStore } from "../store";
import { fetchWeatherForecast, useCachedForecast, WEATHER_REFRESH_MS, weatherCacheKey, weatherConditionName, weatherCoordinates } from "../weatherLocations";
import { WeatherMark } from "./WeatherMark";
import "./top-bar-weather.css";

export type ShellWeather = { code: number; temperature: string; place: string; isDay?: boolean };

export function useShellWeather(): ShellWeather | undefined {
  const city = useStore((state) => state.settings?.aster?.weatherCity)?.trim();
  const place = useStore((state) => state.settings?.aster?.weatherPlace);
  const imperial = useStore((state) => !!state.settings?.aster?.weatherImperial);
  const query = place ? weatherCoordinates(place) : city;
  const code = language();
  const key = query ? weatherCacheKey(query, code, imperial) : "";
  const forecast = useCachedForecast(key);

  useEffect(() => {
    if (!query) return;
    const refresh = () => {
      if (document.hidden) return;
      void fetchWeatherForecast(query, code, imperial).catch(() => {});
    };
    refresh();
    const timer = window.setInterval(refresh, WEATHER_REFRESH_MS);
    document.addEventListener("visibilitychange", refresh);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", refresh);
    };
  }, [query, code, imperial, key]);

  if (!forecast || !Number.isFinite(forecast.current.weather_code)) return undefined;
  const { weather_code, temperature_2m, is_day } = forecast.current;
  return { code: weather_code, temperature: `${Math.round(temperature_2m)}${forecast.unit}`, place: place?.name ?? forecast.place,
    isDay: typeof is_day === "number" ? is_day === 1 : undefined };
}

export function TopBarWeather({ weather }: { weather?: ShellWeather }) {
  if (!weather) return null;
  return <span className="topbar-weather" role="img" aria-label={[weather.place, t(weatherConditionName(weather.code)), weather.temperature].join(", ")}>
    <WeatherMark code={weather.code} isDay={weather.isDay} />
    <span>{weather.temperature}</span>
  </span>;
}
