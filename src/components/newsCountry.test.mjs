import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import test from "node:test";
import { runInNewContext } from "node:vm";
import { newsSourceCatalog } from "./newsSourceCatalog.ts";
import { removedNewsSource } from "./newsSourceName.ts";

// Exercise the setup, settings and widget selectors without mounting a WebView.
function excerpt(file, start, end) {
  const source = readFileSync(new URL(file, import.meta.url), "utf8");
  const from = source.indexOf(start);
  const to = source.indexOf(end, from);
  assert.ok(from >= 0 && to > from, file);
  return source.slice(from, to).replace(/^export /gm, "");
}

const code = stripTypeScriptTypes([
  excerpt("./controlCenterNews.ts", "export const NEWS_CATEGORIES", "export interface Headline"),
  excerpt("./SetupNews.tsx", "const continentFor:", "const feedCatalog"),
  excerpt("./NewsPreferences.tsx", "const sources =", "async function persist"),
  excerpt("./NewsPreferences.tsx", "export function newsCountryChoice", "export function NewsPreferences"),
  excerpt("./ControlCenterWidgets.tsx", "function configuredNewsFeeds", "// News is read"),
  "({ continentFor, newsCountryChoice, newsCountryFor, configuredNewsFeeds, defaultNewsFeedsForCountry, categoriesFor })",
].join("\n"));

function selectors(lang = "it", system = "it-IT", persist = () => {}) {
  return runInNewContext(code, {
    newsSourceCatalog, removedNewsSource, language: () => lang, locale: () => lang,
    navigator: { language: system }, persist,
  });
}

test("North Macedonia is in Europe and the settings picker uses the interface language", () => {
  for (const lang of ["it", "en", "de", "fr", "es", "ru", "mk", "sq"]) {
    const { continentFor, newsCountryChoice } = selectors(lang);
    assert.equal(continentFor.MK, "Europe");
    const { options } = newsCountryChoice();
    const matches = options.filter(([id]) => id === "MK");
    assert.equal(matches.length, 1);
    const label = matches[0][1];
    assert.equal(label, new Intl.DisplayNames([lang], { type: "region" }).of("MK"));
    assert.notEqual(label, "MK");
    if (lang === "it") assert.equal(label, "Macedonia del Nord");
  }
});

test("Macedonian system tags survive an English UI fallback without overriding a saved country", () => {
  for (const tag of ["mk", "mk-MK", "mk_Cyrl_MK", "sq-MK", "en-MK"]) {
    const { newsCountryFor, newsCountryChoice } = selectors("en", tag);
    assert.equal(newsCountryFor(tag), "MK");
    assert.equal(newsCountryChoice().current, "MK");
    assert.equal(newsCountryChoice({ newsCountry: "IT" }).current, "IT");
    assert.equal(newsCountryFor("it"), "IT");
  }
  const { newsCountryFor } = selectors();
  for (const [locale, country] of [["en", "US"], ["pt-BR", "BR"], ["es-419", "MX"], ["bg", "BG"], ["mk-invalid!", "US"]]) {
    assert.equal(newsCountryFor(locale), country);
  }
});

test("selecting North Macedonia supplies the widget and retains custom feeds and explicit opt-outs", () => {
  let saved;
  const { newsCountryChoice, configuredNewsFeeds, defaultNewsFeedsForCountry } = selectors("it", "it-IT", update => { saved = update; });
  const custom = { url: "https://example.org/rss", name: "Custom" };
  const italian = defaultNewsFeedsForCountry("IT");
  const defaults = defaultNewsFeedsForCountry("MK");
  assert.ok(defaults.length > 0);
  assert.ok(defaults.every(feed => feed.name && feed.url.startsWith("https://") && !removedNewsSource(feed.url)));
  newsCountryChoice({ newsCountry: "IT", newsFeeds: [...italian, custom] }).choose("MK");
  assert.equal(saved.newsCountry, "MK");
  const widget = prefs => configuredNewsFeeds({ settings: { aster: prefs } });
  assert.deepEqual([...widget(saved)], [...defaults, custom]);
  assert.equal(widget({ newsCountry: "MK" }), defaults);
  assert.equal(widget({ newsCountry: "MK", newsFeeds: [] }).length, 0);
  assert.equal(widget({ newsCountry: "IT" }), italian);
});

test("Macedonian feed categories are available to topic filters", () => {
  const { categoriesFor } = selectors();
  for (const [tag, category] of Object.entries({
    Политика: "politics", Спорт: "sports", Гејминг: "games", Музика: "music", Филм: "cinema",
    Технологија: "tech", Култура: "art", Уметност: "art",
  })) assert.deepEqual([...categoriesFor([tag])], [category]);
});
