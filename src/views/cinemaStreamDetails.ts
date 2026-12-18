import type { Stream } from "../stremio";

const languageAliases: Record<string, string> = {
  ara: "ar", ben: "bn", ces: "cs", cze: "cs", chi: "zh", dan: "da", deu: "de", dut: "nl", ell: "el", eng: "en",
  fin: "fi", fra: "fr", fre: "fr", ger: "de", gre: "el", heb: "he", hin: "hi", hun: "hu", ind: "id", ita: "it",
  jpn: "ja", kor: "ko", nld: "nl", nor: "no", pol: "pl", por: "pt", rum: "ro", ron: "ro", rus: "ru", spa: "es",
  swe: "sv", tha: "th", tur: "tr", ukr: "uk", vie: "vi", zho: "zh",
};
const languageTags = new Set(Object.values(languageAliases));
const standardCodes = new Map(Object.entries(languageAliases).map(([code, tag]) => [tag, code.toUpperCase()]));
const languageNames = new Map<string, Map<string, string>>();
const flags = /\p{Regional_Indicator}{2}/gu;
const firstRegionalIndicator = 0x1f1e6;
const regionalLanguages: Record<string, string> = { AU: "en", BR: "pt", CA: "en", GB: "en", MX: "es", NZ: "en", TW: "zh", US: "en" };

function flagRegion(flag: string) {
  return Array.from(flag, (character) => String.fromCharCode(character.codePointAt(0)! - firstRegionalIndicator + 65)).join("");
}

function defaultRegion(tag: string) {
  return tag === "en" ? "GB" : new Intl.Locale(tag).maximize().region ?? "";
}
const languagesByRegion = new Map([...languageTags].map((tag) => [defaultRegion(tag), tag]));
const displayNames = new Map<string, Intl.DisplayNames>();
function namesFor(locale: string, type: "language" | "region") {
  const key = locale + "/" + type;
  const names = displayNames.get(key) ?? new Intl.DisplayNames(locale, { type });
  displayNames.set(key, names);
  return names;
}

/** A language of a source, shown by name with the flag of `region` (drawn with the bundled flag font). */
type SourceLanguage = { key: string; label: string; code: string; region?: string };

function normalize(name: string) {
  return name.normalize("NFD").replace(/\p{Mark}/gu, "").toLowerCase().trim();
}

function localizedLanguageMap(locale: string) {
  const cached = languageNames.get(locale);
  if (cached) return cached;
  const names = new Map<string, string>();
  const english = namesFor("en", "language");
  const localized = namesFor(locale, "language");
  for (const tag of languageTags) {
    const own = namesFor(tag, "language");
    for (const label of [english.of(tag), localized.of(tag), own.of(tag)]) {
      if (label) names.set(normalize(label), tag);
    }
  }
  languageNames.set(locale, names);
  return names;
}

function identifyLanguage(value: string, locale: string): SourceLanguage | null {
  const explicitFlag = value.match(flags)?.[0];
  const clean = value.replace(flags, "").replace(/[\[\]]/g, "").trim();
  const [part, suffix] = clean.replaceAll("_", "-").split(/[-(]/, 2);
  const tag = languageAliases[normalize(part)] ?? (languageTags.has(normalize(part)) ? normalize(part) : localizedLanguageMap(locale).get(normalize(part)));
  if (!tag) return null;
  const trailing = suffix?.replace(/[)\s]/g, "");
  const region = trailing && /^(?:[A-Z]{2}|\d{3})$/i.test(trailing) ? trailing.toUpperCase() : undefined;
  const regionKey = explicitFlag ? flagRegion(explicitFlag) : region ?? defaultRegion(tag);
  const localeTag = region ? tag + "-" + region : tag;
  const label = namesFor(locale, "language").of(localeTag) ?? clean;
  const code = standardCodes.get(tag) ?? tag.toUpperCase();
  return { key: localeTag, label, code, region: regionKey || undefined };
}

export function mediaLanguageTag(value: string, locale: string) {
  const clean = value.trim().replaceAll("_", "-");
  if (!clean) return "";
  const base = clean.split(/[-(]/, 1)[0].trim().toLowerCase();
  const named = languageAliases[base] ?? localizedLanguageMap(locale).get(normalize(base));
  if (named) return named;
  try { return new Intl.Locale(clean).language; } catch { return base; }
}

function languageParts(list?: string) {
  return list?.split(/\s+&\s+|\s+(?:and|e|et|und|y)\s+|[,/;+·]/i)
    .flatMap((value) => /^(?:[A-Z]{2,3}\s+)+[A-Z]{2,3}$/.test(value.trim()) ? value.trim().split(/\s+/) : [value])
    .map((value) => value.trim()).filter(Boolean) ?? [];
}

function sourceLanguages(text: string, explicit: string | undefined, locale: string) {
  const raw = languageParts(explicit);
  const filenameCodes = [...text.matchAll(/(?:^|[\s.[(/+|])([A-Z]{3})(?=[.\])/+|\s]|$)/g)]
    .map((match) => match[1]).filter((code) => code.toLowerCase() in languageAliases);
  const parsed = [...raw, ...filenameCodes].map((value) => identifyLanguage(value, locale)).filter((value) => value !== null);
  const known = new Map(parsed.map((value) => [value.key, value]));
  const usedRegions = new Set(parsed.map((value) => value.region));
  for (const flag of text.match(flags) ?? []) {
    const region = flagRegion(flag);
    if (usedRegions.has(region)) continue;
    usedRegions.add(region);
    const tag = regionalLanguages[region] ?? languagesByRegion.get(region);
    const value = tag ? identifyLanguage(tag + "-" + region, locale) : null;
    if (value) known.set(value.key, value);
    else known.set(region, { key: region, label: namesFor(locale, "region").of(region) ?? region, code: region, region });
  }
  return [...known.values()];
}

const detailCache = new WeakMap<Stream, { locale: string; details: ReturnType<typeof inspectStream> }>();

export function cinemaStreamDetails(stream: Stream, locale: string) {
  const cached = detailCache.get(stream);
  if (cached?.locale === locale) return cached.details;
  const details = inspectStream(stream, locale);
  detailCache.set(stream, { locale, details });
  return details;
}

function inspectStream(stream: Stream, locale: string) {
  const values = [stream.title, stream.description, stream.name].filter((value): value is string => typeof value === "string" && !!value.trim());
  const text = values.join("\n");
  const quality = text.match(/\b(2160p|1080p|720p|576p|480p|8k|4k)\b/i)?.[1].toUpperCase().replace("P", "p");
  const size = text.match(/(?:^|[^\d])([\d]+(?:[.,]\d+)?\s*(?:[KMGT]i?B))\b/i)?.[1];
  const seedValue = [stream.seeders, stream.seeds, stream.behaviorHints?.seeders, stream.behaviorHints?.seeds,
    text.match(/(?:\b(?:seeders?|seeds)\s*[:=]?|[👤👥🌱]\uFE0F?)\s*(\d[\d.,]*(?:[KM]\b)?)/iu)?.[1],
    text.match(/\b(\d[\d.,]*(?:[KM]\b)?)\s+(?:seeders?|seeds)\b/i)?.[1]
  ].find((value) => (typeof value === "number" && Number.isSafeInteger(value) && value >= 0) || (typeof value === "string" && /^\d[\d.,]*(?:[KM])?$/i.test(value)));
  const seeders = typeof seedValue === "number" ? new Intl.NumberFormat(locale).format(seedValue) : seedValue;
  const explicit = text.match(/(?:^|[\n|])\s*(?:audio|languages?)\s*[:=]\s*([^\n|]+)/i)?.[1].trim();
  const languages = sourceLanguages(text, explicit, locale);
  // Flag emojis are read above (languages) and shown on the language chips, not in the text.
  const name = values[0]?.split(/\r?\n/)[0].replace(flags, "").replace(/\s{2,}/g, " ").trim();
  const note = values.find((value) => value !== values[0]?.split(/\r?\n/)[0].trim() && value.replace(flags, "").trim() !== name)?.split(/\r?\n/)
    .map((line) => line.replace(flags, "").replace(/\s{2,}/g, " ").trim())
    .filter((line) => {
      // A line that was only flags (Torrentio's "🇬🇧 / 🇮🇹 / …") leaves its separators: the flags are on the chips.
      if (!line || line === name || /^[\s/|,·•\-–—]*$/.test(line)) return false;
      const audio = line.match(/^(?:audio|languages?)\s*[:=]\s*(.+)$/i)?.[1];
      if (audio && languageParts(audio).every((part) => identifyLanguage(part, locale))) return false;
      if (seeders != null && /^(?:seeders?|seeds)\s*[:=]?\s*\d[\d.,]*[KM]?(?:\s*[·|]\s*\d+(?:[.,]\d+)?\s*[KMGT]i?B)?$/i.test(line)) return false;
      return true;
    }).join("\n");
  return { name, note, quality, size, seeders, languages, language: explicit || languages.map(({ code }) => code).join(" · ") };
}
