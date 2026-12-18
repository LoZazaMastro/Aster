import { motion, useIsPresent, useReducedMotion } from "motion/react";
import { useEffect, useRef, useState } from "react";
import { patchAster } from "../aster";
import { errorText, language, t } from "../i18n";
import { Layer, navigationScrollBehavior, useInput } from "../input";
import { ease } from "../motion";
import { usePanelEntry } from "../panelMotion";
import { useStore } from "../store";
import { fetchWeatherForecast, searchWeatherPlaces, weatherCoordinates, weatherPlaceDetails, type WeatherPlace } from "../weatherLocations";
import { useHints } from "./Hints";
import { SetupScroll } from "./SetupScroll";
import { TextPrompt } from "./TextPrompt";
import { InlineKeyboard } from "./InlineKeyboard";
import { AsterSearchField } from "./AsterSearchField";
import { AsterSearching } from "./AsterSearching";
import { WeatherLocationIcon } from "./AsterIcon";
import "./setup-weather.css";

export function SetupWeather({ onBack, onNext, controlCenter = false, priority = Layer.setup + 1 }: {
  onBack: () => void; onNext: () => void; controlCenter?: boolean; priority?: number;
}) {
  const present = useIsPresent();
  const reducedMotion = useReducedMotion();
  const animateEntry = usePanelEntry();
  const prefs = useStore((state) => state.settings?.aster);
  const [query, setQuery] = useState(prefs?.weatherPlace?.name ?? prefs?.weatherCity ?? "");
  const [results, setResults] = useState<WeatherPlace[] | null>(null);
  const [focus, setFocus] = useState("location");
  const [typing, setTyping] = useState(false);
  const [phase, setPhase] = useState<"search" | "forecast" | null>(null);
  const [message, setMessage] = useState("");
  const [temperature, setTemperature] = useState<string | null>(null);
  const input = useRef<HTMLInputElement>(null);
  const screen = useRef<HTMLElement>(null);
  const run = useRef(0);
  const searchedPlace = useRef("");
  const places = results ?? [];
  const canContinue = !controlCenter || !!prefs?.weatherPlace;
  const ids = ["location", ...places.map(({ id }) => `place:${id}`), ...(canContinue ? ["next"] : [])];
  const position = Math.max(0, ids.indexOf(focus));
  const busy = phase === "forecast";

  useEffect(() => () => { run.current++; }, []);
  useEffect(() => {
    screen.current?.querySelector(".is-focused")?.scrollIntoView({ block: "nearest", inline: "nearest", behavior: navigationScrollBehavior(!!reducedMotion) });
  }, [focus, reducedMotion]);

  function clearResults() {
    run.current++;
    setPhase(null);
    setResults(null);
    setMessage("");
    setFocus("location");
  }

  async function search(inputText: string) {
    const value = inputText.trim().slice(0, 100);
    if (value === searchedPlace.current && (results !== null || phase === "search")) return;
    setQuery(value);
    clearResults();
    if (value.length < 2) {
      setMessage(t("Enter at least two characters"));
      return;
    }
    const request = run.current;
    searchedPlace.current = value;
    setPhase("search");
    try {
      const list = await searchWeatherPlaces(value, language());
      if (request !== run.current) return;
      setResults(list);
      if (list.length) {
        input.current?.blur();
        setFocus(`place:${list[0].id}`);
      }
    } catch {
      if (request === run.current) setMessage(t("Could not find locations"));
    } finally {
      if (request === run.current) setPhase(null);
    }
  }

  async function choose(place: WeatherPlace) {
    if (busy) return;
    const request = ++run.current;
    setPhase("forecast");
    setMessage("");
    try {
      const current = await fetchWeatherForecast(weatherCoordinates(place), language(), !!prefs?.weatherImperial);
      if (request !== run.current) return;
      const previous = useStore.getState().settings;
      const pending = patchAster({ weatherCity: place.name, weatherPlace: place });
      const attempted = useStore.getState().settings;
      try { await pending; }
      catch (reason) {
        if (useStore.getState().settings === attempted) useStore.setState({ settings: previous });
        throw reason;
      }
      if (request !== run.current) return;
      setQuery(place.name);
      setTemperature(`${Math.round(current.current.temperature_2m)} ${current.unit}`);
      setResults(null);
      setFocus("next");
    } catch (reason) {
      if (request === run.current) setMessage(errorText(reason));
    } finally {
      if (request === run.current) setPhase(null);
    }
  }

  useInput((action) => {
    if (busy) return "silent";
    if (action === "b") return results !== null || phase === "search" ? clearResults() : onBack();
    if (action === "y" && !controlCenter) return onNext();
    if (action === "a") {
      if (position === 0) return setTyping(true);
      if (ids[position] === "next") return onNext();
      return void choose(places[position - 1]);
    }
    if (action !== "up" && action !== "down") return "silent";
    const next = position + (action === "up" ? -1 : 1);
    if (next < 0 || next >= ids.length) return "edge";
    if (position === 0) input.current?.blur();
    setFocus(ids[next]);
  }, priority, present && !typing);
  useHints(busy ? [] : controlCenter ? [["a", "Select"], ["b", "Back"]] : [["a", "Select"], ["b", "Back"], ["y", "Skip", true]], priority, present && !typing);

  const saved = prefs?.weatherPlace;
  const savedDetails = saved ? weatherPlaceDetails(saved) : "";
  const savedLabel = [saved?.name, savedDetails, temperature].filter(Boolean).join(" · ");
  const showSaved = !phase && !results && saved;
  const feedbackKey = places.length ? "locations" : phase ? "loading" : results?.length === 0 ? "empty" : message ? "error" : showSaved ? "saved" : null;

  return <>
    <motion.section className="setup-extra setup-weather" ref={screen} aria-label={t("Weather")} inert={!present}
      initial={animateEntry ? { opacity: 0, y: 7 } : false} animate={{ opacity: 1, y: 0 }}
      transition={{ duration: animateEntry ? 0.28 : 0, ease }}>
      <div className="setup-extra-heading">
        {controlCenter ? <WeatherLocationIcon className="setup-weather-symbol" />
          : <><div className="setup-guide-slot is-weather" aria-hidden="true" /><div className="setup-guide-say" aria-hidden="true" /></>}
        <h1>{t("Weather")}</h1>
        <p>{t("Choose your city to see the forecast.")}</p>
      </div>
      <AsterSearchField className="setup-weather-entry" aria-label={t("Location")} ref={input}
        focused={position === 0} value={query} maxLength={100} placeholder={t("Search for a city")}
        disabled={busy} onFocus={() => setFocus("location")}
        onChange={(event) => { clearResults(); setQuery(event.target.value); }}
        submitLabel={t("Search")} submit={() => {
          if (busy) return;
          if (!query.trim()) setTyping(true);
          else { setTyping(false); void search(query); }
        }} />
      {/* Request 157: the results sit in the page's flow right under the field, and Continue right under them.
          Measured in the preview: the outgoing blocks («Searching locations…», the old list) never finished their
          exit and stayed in the page at opacity 0, holding room, so the list, the saved place and Continue landed
          somewhere else after every search. Now each block replaces the last one in place and fades in. */}
      <div className="setup-weather-feedback">
        <div className="setup-weather-feedback-measure">
          {feedbackKey && <motion.div key={feedbackKey} className="setup-weather-feedback-content"
              initial={reducedMotion ? false : { opacity: 0 }} animate={{ opacity: 1 }}
              transition={{ duration: reducedMotion ? 0 : 0.2, ease }}>
              {places.length > 0 && <SetupScroll label={t("Matching locations")} className="setup-weather-scroll">
                <ul className="setup-weather-results">
                  {places.map((place) => <li key={place.id}>
                    <button type="button" className={focus === `place:${place.id}` ? "is-focused" : ""} disabled={busy}
                      data-weather-place={place.id} onFocus={() => setFocus(`place:${place.id}`)} onClick={() => { void choose(place); }}>
                      <strong>{place.name}</strong>
                      <span>{weatherPlaceDetails(place)}</span>
                    </button>
                  </li>)}
                </ul>
              </SetupScroll>}
              {/* A search can take a moment: Aster looks with its lens (it shows up only if it does). */}
              {phase && <div className="setup-weather-status is-searching"><AsterSearching caption={t(phase === "search" ? "Searching locations…" : "Loading forecast…")} /></div>}
              {results?.length === 0 && !phase && <p className="setup-weather-status" role="status">{t("No matching locations")}</p>}
              {message && <p className="setup-weather-status is-error" role="alert">{message}</p>}
              {showSaved && <p className="setup-weather-saved" role="status"><span aria-hidden="true">✓</span> {t("Location saved")}
                <span className="setup-weather-saved-place">{savedLabel}</span></p>}
            </motion.div>}
        </div>
      </div>
      {canContinue && <motion.div className="setup-weather-actions">
        <button type="button" className={`setup-action setup-text-action ${focus === "next" ? "is-focused" : ""}`} disabled={busy}
          onFocus={() => setFocus("next")} onClick={onNext}>{t("Continue")}</button>
      </motion.div>}
    </motion.section>
    {present && typing && (controlCenter
      ? <InlineKeyboard search field={input} value={query} onChange={setQuery} maxLength={100} passHome
        inputPriority={priority + 1} onCancel={() => setTyping(false)} onConfirm={(value) => {
          setTyping(false);
          void search(value);
        }} />
      : <TextPrompt presentation="onboarding" title={t("Search for a city")} hint="" initial={query}
        onDone={(value) => {
          setTyping(false);
          if (value !== null) void search(value);
        }} />)}
  </>;
}
