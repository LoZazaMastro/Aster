import { AnimatePresence, motion, useIsPresent, useReducedMotion } from "motion/react";
import { useEffect, useRef, useState } from "react";
import { patchAster } from "../aster";
import { errorText, language, locale, t } from "../i18n";
import { Layer, navigationScrollBehavior, useInput } from "../input";
import { ease } from "../motion";
import { useStore } from "../store";
import { useHints } from "./Hints";
import { PreferenceDropdown } from "./PreferenceDropdown";
import { SetupAction } from "./SetupAction";
import { SetupScroll } from "./SetupScroll";
import { defaultNewsFeedsForCountry, NEWS_CATEGORIES, NEWS_COUNTRIES, NEWS_TOPICS, newsCountryFor, newsFeedsForCountry, removedNewsSource, type NewsCategory, type NewsFeed } from "./controlCenterNews";
import { nextNewsCard } from "./newsSpatialFocus";
import "./setup-news.css";

type Props = { onBack: () => void; onNext: () => void };
type Stage = "country" | "topics" | "sources";
type Picker = "continent" | "country";
type Option = { id: string; text: string; selected: boolean; run: () => void };
const stages = ["country", "topics", "sources"] as const;
const stageTitles = { country: "News", topics: "News topics", sources: "News sources" } as const;
const continents = ["Europe", "North America", "South America", "Asia", "Oceania"] as const;
type Continent = typeof continents[number];
const continentFor: Record<string, Continent> = {
  IT: "Europe", GB: "Europe", FR: "Europe", DE: "Europe", ES: "Europe",
  PT: "Europe", PL: "Europe", UA: "Europe", NL: "Europe", SE: "Europe", CZ: "Europe", RO: "Europe", GR: "Europe", DK: "Europe", BG: "Europe", HU: "Europe", FI: "Europe", NO: "Europe",
  CN: "Asia", KR: "Asia", TR: "Asia", ID: "Asia", TH: "Asia", VN: "Asia",
  MX: "North America", CR: "North America", PA: "North America", GT: "North America", HN: "North America", SV: "North America", NI: "North America", DO: "North America", CU: "North America", PR: "North America",
  BR: "South America", AR: "South America", CL: "South America", CO: "South America", PE: "South America", UY: "South America", EC: "South America", PY: "South America", BO: "South America", VE: "South America",
  US: "North America", CA: "North America", JP: "Asia", AU: "Oceania",
};
const feedCatalog = new Map(NEWS_COUNTRIES.map((country) => [country, newsFeedsForCountry(country)]));
const catalogUrls = new Set([...feedCatalog.values()].flatMap((items) => items.map(({ url }) => url)));

declare module "../types" {
  interface AsterSettings { newsCountry?: string }
}

function toggle<T>(items: T[], id: T) {
  return items.includes(id) ? items.filter((item) => item !== id) : [...items, id];
}

export function SetupNews({ onBack, onNext }: Props) {
  const present = useIsPresent();
  const reducedMotion = useReducedMotion();
  const savedCountry = useStore((state) => state.settings?.aster?.newsCountry);
  const savedFeeds = useStore((state) => state.settings?.aster?.newsFeeds);
  const savedTopics = useStore((state) => state.settings?.aster?.newsTopics);
  const [country, setCountry] = useState(() => savedCountry && feedCatalog.has(savedCountry) ? savedCountry : newsCountryFor(language()));
  const [stageIndex, setStageIndex] = useState(0);
  const [direction, setDirection] = useState(1);
  const stage = stages[stageIndex];
  const [topics, setTopics] = useState<NewsCategory[]>(() => savedTopics ?? [...NEWS_TOPICS]);
  const [sources, setSources] = useState<Record<string, string[]>>(() => {
    if (!savedFeeds) return {};
    const selected = new Set(savedFeeds.map(({ url }) => url));
    return Object.fromEntries([...feedCatalog].flatMap(([id, feeds]) => {
      const enabled = feeds.filter(({ url }) => selected.has(url)).map(({ url }) => url);
      return id === country || enabled.length ? [[id, enabled]] : [];
    }));
  });
  const initialCustom = useRef((savedFeeds ?? []).filter(({ url }) => !catalogUrls.has(url) && !removedNewsSource(url)));
  const [customSources, setCustomSources] = useState(() => initialCustom.current.map(({ url }) => url));
  const [focus, setFocus] = useState("continent");
  const [picker, setPicker] = useState<Picker | null>(null);
  const [pickerFocus, setPickerFocus] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [stageNode, setStageNode] = useState<HTMLElement | null>(null);
  const lastFocus = useRef<Partial<Record<Stage, string>>>({});
  const lastRegionField = useRef<"continent" | "country">("continent");
  const regionMemory = useRef<Partial<Record<Continent, string>>>({ [continentFor[country]]: country });
  const regionNames = new Intl.DisplayNames([locale()], { type: "region" });
  const collator = new Intl.Collator(locale());
  const countries = NEWS_COUNTRIES.map((id) => ({ id, label: regionNames.of(id) ?? id }))
    .sort((a, b) => collator.compare(a.label, b.label));
  const continent = continentFor[country];
  const countryChoices = countries.filter(({ id }) => continentFor[id] === continent);
  const pickerOptions = picker === "continent" ? continents.map((id) => ({ id, label: t(id) })) : countryChoices;
  // In alphabetical order, read across each row from left to right.
  const feeds: NewsFeed[] = [...(feedCatalog.get(country) ?? []), ...initialCustom.current]
    .sort((a, b) => collator.compare(a.name, b.name));
  const currentSources = sources[country] ?? defaultNewsFeedsForCountry(country).map(({ url }) => url);
  const selectedSources = new Set([...currentSources, ...customSources]);
  const options: Option[] = stage === "country" ? [] : stage === "topics" ? NEWS_CATEGORIES.map(([id, label]) => ({
    id: `topic:${id}`, text: t(label), selected: topics.includes(id), run: () => setTopics((items) => toggle(items, id)),
  })) : feeds.map((feed) => ({
    id: `feed:${feed.url}`, text: feed.name, selected: selectedSources.has(feed.url), run: () => {
      if (catalogUrls.has(feed.url)) setSources((previous) => ({ ...previous, [country]: toggle(previous[country] ?? currentSources, feed.url) }));
      else setCustomSources((previous) => toggle(previous, feed.url));
    },
  }));

  function findOption(id: string) {
    return [...(stageNode?.querySelectorAll<HTMLButtonElement>("[data-news-card]") ?? [])]
      .find((button) => button.dataset.newsCard === id);
  }

  function moveFocus(id: string) {
    setFocus(id);
    if (!stageNode?.contains(document.activeElement)) return;
    const target = id === "continue" ? stageNode.querySelector<HTMLButtonElement>(".setup-news-actions button")
      : id === "continent" || id === "country" ? stageNode.querySelector<HTMLButtonElement>(`[data-preference-picker="${id}"] button`)
        : findOption(id);
    target?.focus({ preventScroll: true });
  }

  function openPicker(next: Picker) {
    setFocus(next);
    setPicker(picker === next ? null : next);
    setPickerFocus(next === "continent" ? continent : country);
    return "silent" as const;
  }

  function dismissPicker() {
    stageNode?.querySelector<HTMLButtonElement>(`[data-preference-picker="${picker}"] .setup-news-select`)?.focus({ preventScroll: true });
    setPicker(null);
    return "silent" as const;
  }

  function chooseRegion(id: string) {
    if (picker === "continent") {
      const region = continents.find((value) => value === id);
      if (region && region !== continent) {
        const next = regionMemory.current[region] ?? countries.find((entry) => continentFor[entry.id] === region)?.id;
        if (next) setCountry(next);
      }
    } else if (picker === "country" && countryChoices.some((entry) => entry.id === id)) {
      regionMemory.current[continent] = id;
      setCountry(id);
    }
    return dismissPicker();
  }

  useEffect(() => {
    if (focus !== "continue") lastFocus.current[stage] = focus;
    const target = focus === "continue" ? stageNode?.querySelector(".setup-news-actions button") : findOption(focus);
    target?.scrollIntoView({ block: "nearest", inline: "nearest", behavior: navigationScrollBehavior(!!reducedMotion) });
  }, [focus, reducedMotion, stage, stageNode]);

  function moveTo(index: number) {
    const next = stages[index];
    const first = next === "country" ? "continent" : next === "topics" ? `topic:${NEWS_TOPICS[0]}`
      : feeds[0] ? `feed:${feeds[0].url}` : "continue";
    const remembered = lastFocus.current[next];
    const focusable = !remembered || next !== "sources" || feeds.some(({ url }) => `feed:${url}` === remembered);
    setDirection(index > stageIndex ? 1 : -1);
    setPicker(null);
    setFocus(focusable ? remembered ?? first : first);
    setStageIndex(index);
  }

  const save = async () => {
    const before = useStore.getState().settings;
    const byUrl = new Map(feeds.map((feed) => [feed.url, feed]));
    const newsFeeds = [...currentSources, ...customSources].flatMap((url) => {
      const feed = byUrl.get(url);
      return feed ? [feed] : [];
    });
    setError("");
    setBusy(true);
    const pending = patchAster({ newsCountry: country, newsTopics: topics.length === NEWS_TOPICS.length ? undefined : topics, newsFeeds });
    const attempted = useStore.getState().settings;
    try {
      await pending;
      onNext();
    } catch (reason) {
      if (useStore.getState().settings === attempted) useStore.setState({ settings: before });
      setError(errorText(reason));
      setBusy(false);
    }
  };
  const continueStep = () => stageIndex < stages.length - 1 ? moveTo(stageIndex + 1) : void save();

  useInput((action) => {
    if (busy) return "silent";
    if (action === "y") return onNext();
    if (picker) {
      if (action === "b") return dismissPicker();
      if (action === "a") return chooseRegion(pickerFocus);
      if (action === "up" || action === "down") {
        const i = pickerOptions.findIndex(({ id }) => id === pickerFocus);
        const option = pickerOptions[i + (action === "up" ? -1 : 1)];
        return option ? setPickerFocus(option.id) : "edge";
      }
      return "silent";
    }
    if (action === "b") return stageIndex > 0 ? moveTo(stageIndex - 1) : onBack();
    if (!stageNode || stageNode.dataset.setupNewsStage !== stage) return "silent";
    if (stage === "country") {
      if (action === "a") return focus === "continue" ? continueStep() : openPicker(focus === "country" ? "country" : "continent");
      // Continent and country sit side by side: left/right between them, down to Continue from
      // either, up from Continue back to the field it came from.
      if (focus === "continue") {
        if (action === "up") return moveFocus(lastRegionField.current);
        return "edge";
      }
      if (action === "left") return focus === "country" ? moveFocus("continent") : "edge";
      if (action === "right") return focus === "continent" ? moveFocus("country") : "edge";
      if (action === "down") { lastRegionField.current = focus === "country" ? "country" : "continent"; return moveFocus("continue"); }
      return "edge";
    }
    if (action === "a") return focus === "continue" ? continueStep() : findOption(focus)?.click();
    if (action === "left" || action === "right" || action === "up" || action === "down") {
      if (focus === "continue") {
        if (action === "up" && options.length) return moveFocus(lastFocus.current[stage] ?? options.at(-1)!.id);
        return "edge";
      }
      const adjacent = nextNewsCard(stageNode, focus, action);
      if (adjacent) return moveFocus(adjacent);
      if (action === "down") return moveFocus("continue");
      return "edge";
    }
    return "silent";
  }, Layer.setup + 1, present);
  useHints(busy ? [] : [["a", "Select"], ["b", "Back"], ["y", "Skip", true]], Layer.setup + 1, present);

  const buttons = options.map(({ id, text, selected, run }) => <SetupAction compact focused={focus === id} key={id}
    className="setup-news-option" data-news-card={id} aria-pressed={selected} disabled={busy}
    onFocus={() => setFocus(id)}
    onClick={() => { setFocus(id); run(); }}>
    <span className="setup-news-tick" aria-hidden="true">{selected ? "✓" : ""}</span><span>{text}</span>
  </SetupAction>);

  const regionField = (id: Picker, label: string) => <PreferenceDropdown id={id} label={label}
    selected={id === "continent" ? continent : country} options={id === "continent" ? continents.map((value) => ({ id: value, label: t(value) })) : countryChoices}
    open={picker === id} focused={focus === id} optionFocus={pickerFocus}
    onOpen={() => openPicker(id)} onFocus={() => setFocus(id)} onFocusOption={setPickerFocus}
    onSelect={chooseRegion} onDismiss={() => setPicker(null)} />;

  return <motion.section className="setup-extra setup-extra-news" aria-label={t("News")} inert={!present}
    initial={reducedMotion ? false : { opacity: 0, y: 7 }} animate={{ opacity: 1, y: 0 }} transition={{ duration: reducedMotion ? 0 : 0.28, ease }}>
    {/* Aster and its line stay put while the three pages (country, topics, sources) turn under them. */}
    <div className="setup-extra-heading setup-news-guide">
      {/* The page title sits above Aster; it cross-fades in place when the page turns. */}
      <div className="setup-news-title">
        <AnimatePresence initial={false}>
          <motion.h1 key={stage} initial={reducedMotion ? false : { opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
            transition={{ duration: reducedMotion ? 0 : 0.24, ease }}>{t(stageTitles[stage])}</motion.h1>
        </AnimatePresence>
      </div>
      <div className="setup-guide-slot is-news" aria-hidden="true" />
      <div className="setup-guide-say" aria-hidden="true" />
    </div>
    <AnimatePresence initial={false} mode="wait">
      <motion.section key={stage} ref={setStageNode} data-setup-news-stage={stage} className="setup-news-page"
        initial={reducedMotion ? false : { opacity: 0, x: 18 * direction, filter: "blur(5px)" }}
        animate={{ opacity: 1, x: 0, filter: "blur(0px)" }} exit={{ opacity: 0, pointerEvents: "none", transition: { duration: reducedMotion ? 0 : 0.16 } }}
        transition={{ duration: reducedMotion ? 0 : 0.44, ease }}>
        {stage === "sources" && <div className="setup-extra-heading"><p>{regionNames.of(country)}</p></div>}
        {stage === "country" ? <div className="setup-news-region-fields">
          {regionField("continent", t("Continent"))}
          {regionField("country", t("News country"))}
        </div> : stage === "sources" ? <SetupScroll label={t("News sources")} className="setup-news-sources">
          <div className="setup-news-grid">{buttons}</div>
        </SetupScroll> : <div className="setup-news-grid" role="group" aria-label={t(stageTitles[stage])}>{buttons}</div>}
        <div className="setup-news-actions">
          <SetupAction focused={focus === "continue"} disabled={busy} onFocus={() => setFocus("continue")} onClick={continueStep}>
            {t(busy ? "Saving…" : "Continue")}
          </SetupAction>
        </div>
        {error && <p className="setup-extra-status is-error" role="alert">{error}</p>}
      </motion.section>
    </AnimatePresence>
  </motion.section>;
}
