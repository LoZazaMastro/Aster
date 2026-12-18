import { PanelSection } from "./PanelSection";
import { AsterLoader } from "./AsterLoader";
import { motion, useReducedMotion } from "motion/react";
import { useEffect, useRef, useState } from "react";
import { patchAster } from "../aster";
import { publicText } from "../asterApi";
import { errorText, language, locale, t } from "../i18n";
import { Layer, useInput } from "../input";
import { toast, useStore } from "../store";
import type { AsterSettings } from "../types";
import { useScrollFocus } from "../hooks";
import { defaultNewsFeedsForCountry, feedFetchAddress, feedUrl, migrateNewsFeeds, NEWS_CATEGORIES, NEWS_COUNTRIES, NEWS_TOPICS, newsCountryFor, newsFeedsForCountry, readFeed, newsFeedName, type NewsFeed } from "./controlCenterNews";
import { FilterRibbon } from "./FilterRibbon";
import { useHints } from "./Hints";
import { nextNewsCard } from "./newsSpatialFocus";
import { SetupAction } from "./SetupAction";
import { SetupScroll } from "./SetupScroll";
import { TextPrompt } from "./TextPrompt";
import "./control-center-news-preferences.css";

declare module "../types" {
  interface AsterSettings { newsCustomFeeds?: NewsFeed[] }
}

const TABS = [["country", "News country"], ["topics", "News topics"], ["sources", "News sources"]] as const;
type Section = typeof TABS[number][0];
type Choice = { id: string; label: string; selected: boolean; run: () => void };
const sources = new Map(NEWS_COUNTRIES.map((id) => [id, newsFeedsForCountry(id)]));
const catalog = new Set([...sources.values()].flatMap((entries) => entries.map(({ url }) => url)));

async function persist(update: Partial<AsterSettings>) {
  const before = useStore.getState().settings;
  const request = patchAster(update);
  const attempted = useStore.getState().settings;
  try { await request; }
  catch (reason) {
    if (useStore.getState().settings === attempted) useStore.setState({ settings: before });
    toast(errorText(reason), "warn");
  }
}

/** The news country as a single choice (Settings → General): the countries in the interface language,
 *  in alphabetical order, and what picking one does (the same as the country page below). */
export function newsCountryChoice(prefs: AsterSettings | undefined) {
  const current = prefs?.newsCountry && sources.has(prefs.newsCountry) ? prefs.newsCountry : newsCountryFor(language());
  const names = new Intl.DisplayNames([locale()], { type: "region" });
  const sort = new Intl.Collator(locale());
  const options = NEWS_COUNTRIES.map((id) => [id, names.of(id) ?? id] as const).sort((a, b) => sort.compare(a[1], b[1]));
  const choose = (id: string) => {
    if (id === current) return;
    const feeds = migrateNewsFeeds(prefs?.newsFeeds ?? defaultNewsFeedsForCountry(current));
    void persist({ newsCountry: id, newsFeeds: [...defaultNewsFeedsForCountry(id), ...feeds.filter(({ url }) => !catalog.has(url))] });
  };
  return { current, options, choose };
}

export function NewsPreferences({ page, fixedSection = false, onClose }: { page: "country" | "topics" | "feeds"; fixedSection?: boolean; onClose: () => void }) {
  const priority = Layer.modal + 1;
  const prefs = useStore((state) => state.settings?.aster);
  const configuredCountry = prefs?.newsCountry;
  const country = configuredCountry && sources.has(configuredCountry) ? configuredCountry : newsCountryFor(language());
  const feeds = migrateNewsFeeds(prefs?.newsFeeds ?? defaultNewsFeedsForCountry(country));
  const topics = prefs?.newsTopics ?? NEWS_TOPICS;
  const [section, setSection] = useState<Section>(page === "feeds" ? "sources" : page);
  const [focused, setFocused] = useState<string | null>(null);
  const [typing, setTyping] = useState(false);
  const [checking, setChecking] = useState(false);
  const panel = useRef<HTMLElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const grid = useRef<HTMLDivElement>(null);
  const reduceMotion = useReducedMotion();
  const regionNames = new Intl.DisplayNames([locale()], { type: "region" });
  const sort = new Intl.Collator(locale());
  const custom = [...new Map(migrateNewsFeeds([...prefs?.newsCustomFeeds ?? [], ...feeds])
    .filter(({ url }) => !catalog.has(url)).map((feed) => [feed.url, feed])).values()];
  const local = [...new Map([...(sources.get(country) ?? []), ...feeds.filter(({ url }) => catalog.has(url))]
    .map((feed) => [feed.url, feed])).values()];
  const choice: Record<Section, Choice[]> = {
    country: NEWS_COUNTRIES.map((id) => ({ id, label: regionNames.of(id) ?? id, selected: id === country, run: () => {
      if (country === id) return;
      void persist({ newsCountry: id, newsFeeds: [...defaultNewsFeedsForCountry(id), ...feeds.filter(({ url }) => !catalog.has(url))] });
    } })).sort((a, b) => sort.compare(a.label, b.label)),
    topics: NEWS_CATEGORIES.map(([id, label]) => ({ id, label: t(label), selected: topics.includes(id), run: () => {
      const next = topics.includes(id) ? topics.filter((topic) => topic !== id) : [...topics, id];
      void persist({ newsTopics: next.length === NEWS_TOPICS.length ? undefined : next });
    } })),
    sources: [...local, ...custom].sort((a, b) => sort.compare(a.name, b.name)).map((feed) => {
      const enabled = feeds.some(({ url }) => url === feed.url);
      return { id: feed.url, label: newsFeedName(feed), selected: enabled, run: () => void persist({
        newsFeeds: enabled ? feeds.filter(({ url }) => url !== feed.url) : [...feeds, feed],
        newsCustomFeeds: custom,
      }) };
    }),
  };
  const choices = choice[section];
  const active = choices.find((item) => item.id === focused) ?? choices[0];
  useScrollFocus(list, section + ":" + (focused ?? active?.id ?? ""));
  useEffect(() => {
    if (typing || !focused) return;
    const target = focused === "add" ? panel.current?.querySelector<HTMLButtonElement>(".cc-news-pref-add")
      : [...(grid.current?.querySelectorAll<HTMLButtonElement>("[data-news-card]") ?? [])]
        .find((button) => button.dataset.newsCard === focused);
    if (target && document.activeElement !== target) target.focus({ preventScroll: true });
  }, [focused, typing, section]);

  const changeSection = (target: Section) => {
    list.current?.scrollTo({ top: 0, behavior: "instant" });
    setSection(target);
    setFocused(null);
  };
  const openAdd = () => { setFocused("add"); setTyping(true); };
  const add = async (value: string | null) => {
    setTyping(false);
    if (!value?.trim()) return;
    const url = feedUrl(value);
    if (!url) { toast(t("Enter a valid HTTPS feed address"), "warn"); return; }
    setChecking(true);
    try {
      const { source: name } = readFeed(await publicText(feedFetchAddress(url)), url, new URL(url).hostname);
      const saved = useStore.getState().settings?.aster;
      const enabled = migrateNewsFeeds(saved?.newsFeeds ?? defaultNewsFeedsForCountry(saved?.newsCountry ?? country));
      const next = { url, name };
      const known = [...new Map(migrateNewsFeeds([...saved?.newsCustomFeeds ?? [], ...enabled])
        .filter((feed) => !catalog.has(feed.url)).map((feed) => [feed.url, feed])).values()];
      await persist({
        newsFeeds: [...enabled, ...(!enabled.some((feed) => feed.url === url) ? [next] : [])],
        newsCustomFeeds: !catalog.has(url) && !known.some((feed) => feed.url === url) ? [...known, next] : known,
      });
      setFocused(url);
    } catch { toast(t("Could not load the RSS or Atom feed"), "warn"); }
    finally { setChecking(false); }
  };

  useInput((action) => {
    if (action === "b") return onClose();
    if (action === "home") return fixedSection ? "silent" : false;
    if (action === "lt" || action === "rt") {
      if (fixedSection) return "silent";
      const index = TABS.findIndex(([id]) => id === section);
      const next = TABS[index + (action === "lt" ? -1 : 1)];
      return next ? changeSection(next[0]) : "edge";
    }
    if (focused === "add") {
      if (action === "a") return checking ? "silent" : openAdd();
      if (action === "down") return active ? setFocused(active.id) : "edge";
      if (action === "up") return "edge";
      return "edge";
    }
    if (action === "a") return active?.run();
    if ((action === "up" || action === "down" || action === "left" || action === "right") && active && grid.current) {
      const next = nextNewsCard(grid.current, active.id, action);
      if (next) return setFocused(next);
      if (action === "up" && section === "sources") return setFocused("add");
      return "edge";
    }
    return "silent";
  }, priority, !typing);
  useHints(fixedSection ? [["a", "Select"], ["b", "Back"]]
    : [["a", "Select"], [["lt", "rt"], "Categories"], ["b", "Back"], ["home", "Close"]], priority, !typing);

  const label = t(TABS.find(([id]) => id === section)![1]);
  const title = fixedSection ? label : t("News");
  return <PanelSection ref={panel} className="aster-modal cc-news-preferences aster-news-preferences" role="dialog" aria-modal="true" aria-label={title}>
    <header className="aster-panel-heading"><h1>{title}</h1></header>
    {(!fixedSection || section === "sources") && <header className="cc-news-preferences-head">
      {!fixedSection && <FilterRibbon items={TABS.map(([id, text]) => ({ id, label: t(text) }))} value={section} showAll
        label={t("Settings")} onSelect={changeSection} />}
      {section === "sources" && <SetupAction className="cc-news-pref-add" compact focused={focused === "add"} disabled={checking}
        onFocus={() => setFocused("add")} onClick={openAdd}>
        {t("Add RSS or Atom feed")}{checking && <AsterLoader className="is-trailing" label={t("Checking the feed…")} />}
      </SetupAction>}
    </header>}
    <div className="aster-settings-nested">
    <SetupScroll label={label} className="cc-news-pref-scroll" frameClassName="is-panel-list cc-news-pref-frame" viewportRef={list}>
      <motion.div key={section} ref={grid} className="cc-news-pref-grid" role="group" aria-label={label}
        initial={reduceMotion ? false : { opacity: 0, y: 5 }} animate={{ opacity: 1, y: 0 }} transition={{ duration: .16 }}>
        {choices.map((item) => <SetupAction compact key={item.id} className="cc-news-pref-choice"
          data-news-card={item.id} focused={focused !== "add" && active?.id === item.id} aria-pressed={item.selected}
          onFocus={() => setFocused(item.id)} onClick={() => { setFocused(item.id); item.run(); }}>
          <span className="cc-news-pref-mark" aria-hidden="true">{item.selected ? "✓" : ""}</span>
          <span className="cc-news-pref-name">{item.label}</span>
        </SetupAction>)}
      </motion.div>
    </SetupScroll>
      <SettingsContext item={{ id: "news-pref-" + (focused === "add" ? "add" : section), label: focused === "add" ? t("Add RSS or Atom feed") : active?.label ?? label }} />
    </div>
    {typing && <TextPrompt passHome inputPriority={priority + 1}
      title={t("Add RSS or Atom feed")} hint="https://" initial="" onDone={(value) => void add(value)} />}
  </PanelSection>;
}
import { SettingsContext } from "./SettingsContext";
