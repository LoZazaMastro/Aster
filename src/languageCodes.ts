/**
 * Language codes shared by Settings → Stremio and the players.
 *
 * Stremio offers its subtitle and audio languages from `languageNames.json` in stremio-web
 * (src/common/languageNames.json), and the OpenSubtitles add-on tags subtitles with the same codes:
 * ISO 639-2 three-letter codes, mostly the /T form ("ita", "deu"… except "fre" and "ger", which Stremio keeps in
 * the /B form), plus OpenSubtitles' own "pob" (Brazilian Portuguese) and "spl" (Latin American Spanish).
 * Preferences store these codes; containers, add-ons and mpv may use 2-letter codes, the other 639-2 form or BCP 47
 * tags ("pt-BR"), so every comparison goes through this file.
 */

/** Stremio code → BCP 47 tag, in Stremio's own order. */
const TABLE = `
abk:ab aar:aa afr:af aka:ak sqi:sq amh:am ara:ar arg:an hye:hy asm:as ava:av ave:ae aym:ay aze:az bam:bm bak:ba eus:eu bel:be ben:bn bih:bh
bis:bi bos:bs bre:br bul:bg mya:my cat:ca cha:ch che:ce nya:ny zho:zh chv:cv cor:kw cos:co cre:cr hrv:hr ces:cs dan:da div:dv nld:nl dzo:dz
eng:en epo:eo est:et ewe:ee fao:fo fij:fj fin:fi fre:fr ful:ff glg:gl kat:ka ger:de ell:el grn:gn guj:gu hat:ht hau:ha heb:he her:hz hin:hi
hmo:ho hun:hu ina:ia ind:id ile:ie gle:ga ibo:ig ipk:ik ido:io isl:is ita:it iku:iu jpn:ja jav:jv kal:kl kan:kn kau:kr kas:ks kaz:kk khm:km
kik:ki kin:rw kir:ky kom:kv kon:kg kor:ko kur:ku kua:kj lat:la ltz:lb lug:lg lim:li lin:ln lao:lo lit:lt lub:lu lav:lv glv:gv mkd:mk mlg:mg
msa:ms mal:ml mlt:mt mri:mi mar:mr mah:mh mon:mn nau:na nav:nv nob:nb nde:nd nep:ne ndo:ng nno:nn nor:no iii:ii nbl:nr oci:oc oji:oj chu:cu
orm:om ori:or oss:os pan:pa pli:pi fas:fa pol:pl pus:ps por:pt que:qu roh:rm run:rn ron:ro rus:ru san:sa srd:sc snd:sd sme:se smo:sm sag:sg
srp:sr gla:gd sna:sn sin:si slk:sk slv:sl som:so sot:st spa:es sun:su swa:sw ssw:ss swe:sv tam:ta tel:te tgk:tg tha:th tir:ti bod:bo tuk:tk
tgl:tl tsn:tn ton:to tur:tr tso:ts tat:tt twi:tw tah:ty uig:ug ukr:uk urd:ur uzb:uz ven:ve vie:vi vol:vo wln:wa cym:cy wol:wo fry:fy xho:xh
yid:yi yor:yo zha:za zul:zu pob:pt-BR spl:es-419
`;
/** The other ISO 639-2 form of a code (bibliographic ↔ terminological). */
const OTHER_FORM = `
alb:sqi arm:hye baq:eus bur:mya chi:zho cze:ces dut:nld fra:fre geo:kat deu:ger gre:ell ice:isl mac:mkd may:msa mao:mri per:fas rum:ron
slo:slk tib:bod wel:cym
`;
/** Legacy and regional spellings seen in container tags, add-ons and OpenSubtitles. */
const EXTRA: Record<string, string> = {
  pb: "pob", "pt-br": "pob", "pt-pt": "por",
  ea: "spl", "es-419": "spl", "es-la": "spl", "es-lat": "spl", "es-mx": "spl", "es-es": "spa",
  iw: "heb", in: "ind", ji: "yid", jw: "jav", mo: "ron", sh: "hrv", "zh-cn": "zho", "zh-tw": "zho", "zh-hans": "zho", "zh-hant": "zho",
  bho: "bih", fil: "tgl", "en-us": "eng", "en-gb": "eng", "fr-ca": "fre", "fr-fr": "fre",
};

const pairs = (text: string) => text.trim().split(/\s+/).map((pair) => pair.split(":") as [string, string]);
const tags = new Map(pairs(TABLE));
const codes = new Map<string, string>();
for (const [code, tag] of tags) {
  codes.set(code, code);
  if (!codes.has(tag.toLowerCase())) codes.set(tag.toLowerCase(), code);
}
for (const [other, code] of pairs(OTHER_FORM)) codes.set(other, code);
for (const [alias, code] of Object.entries(EXTRA)) codes.set(alias, code);
// "pt" and "es" are Portuguese and Spanish, not their regional variants.
codes.set("pt", "por");
codes.set("es", "spa");

/** Every language Stremio offers, as Stremio codes. */
export const STREMIO_LANGUAGES: readonly string[] = [...tags.keys()];

/**
 * The Stremio code for a language written in any of the usual forms: "it", "ita", "ITA", "pt-BR", "pt_BR", "pob",
 * "ger"/"deu"/"de". "" when the value isn't a language (empty, "und", "system", a free-text name).
 */
export function stremioLanguageCode(value?: string | null): string {
  if (typeof value !== "string") return "";
  const clean = value.trim().toLowerCase().replaceAll("_", "-");
  if (!clean) return "";
  const known = codes.get(clean);
  if (known) return known;
  const base = clean.split("-", 1)[0];
  return base !== clean ? codes.get(base) ?? "" : "";
}

/** BCP 47 tag of a language, for Intl and mpv: "it", "pt-BR", "es-419". "" when unknown. */
export function languageTag(value?: string | null): string {
  return tags.get(stremioLanguageCode(value)) ?? "";
}

/** The primary language without region: "pt" for both "pob" and "por". "" when unknown. */
export function baseLanguage(value?: string | null): string {
  return languageTag(value).split("-", 1)[0];
}

/**
 * How well a track's language answers a preference: 2 the same language and variant ("pob" and "pt-BR"),
 * 1 the same language in another variant ("pob" and "por"), 0 another language or an unknown one.
 */
export function languageMatch(preferred?: string | null, candidate?: string | null): 0 | 1 | 2 {
  const a = stremioLanguageCode(preferred);
  const b = stremioLanguageCode(candidate);
  if (!a || !b) return 0;
  if (a === b) return 2;
  return baseLanguage(a) === baseLanguage(b) ? 1 : 0;
}

/** True when two values name the same language, ignoring the regional variant. */
export const sameLanguage = (a?: string | null, b?: string | null) => languageMatch(a, b) > 0;

/**
 * Every spelling of a language, most specific first, for mpv's `alang`/`slang` lists, which compare the
 * container's tag literally on older builds: "ita" → it, ita; "pob" → pt-BR, pob, pt, por.
 */
export function languageCodeVariants(value?: string | null): string[] {
  const code = stremioLanguageCode(value);
  if (!code) return [];
  const tag = tags.get(code)!;
  const forms = [tag, code, ...[...codes].filter(([alias, target]) => target === code && /^[a-z]{2,3}$/.test(alias)).map(([alias]) => alias)];
  const base = tag.split("-", 1)[0];
  if (base !== tag) forms.push(...languageCodeVariants(base));
  return [...new Set(forms)];
}

const displayNames = new Map<string, Intl.DisplayNames>();
/** CLDR calls Twi "Akan", the name of the wider language Stremio also lists: keep them apart. */
const ownNames: Record<string, string> = { twi: "Twi" };
/**
 * CLDR names that Chromium (and so WebView2) leaves out of its trimmed ICU data, in the interface languages:
 * English, Italian, French, German, Spanish, Russian. Generated from full ICU with Intl.DisplayNames.
 */
const FALLBACK_COLUMNS: Record<string, number> = { en: 0, it: 1, fr: 2, de: 3, es: 4, ru: 5 };
const FALLBACK_NAMES: Record<string, string> = {
  abk: "Abkhazian|Abcaso|Abkhaze|Abchasisch|Abjasio|Абхазский",
  aar: "Afar|Afar|Afar|Afar|Afar|Афарский",
  ava: "Avaric|Avaro|Avar|Awarisch|Avar|Аварский",
  ave: "Avestan|Avestan|Avestique|Avestisch|Avéstico|Авестийский",
  bak: "Bashkir|Baschiro|Bachkir|Baschkirisch|Baskir|Башкирский",
  bis: "Bislama|Bislama|Bichelamar|Bislama|Bislama|Бислама",
  cha: "Chamorro|Chamorro|Chamorro|Chamorro|Chamorro|Чаморро",
  che: "Chechen|Ceceno|Tchétchène|Tschetschenisch|Checheno|Чеченский",
  chv: "Chuvash|Ciuvascio|Tchouvache|Tschuwaschisch|Chuvasio|Чувашский",
  cor: "Cornish|Cornico|Cornique|Kornisch|Córnico|Корнский",
  cre: "Cree|Cree|Cree|Cree|Cree|Кри",
  dzo: "Dzongkha|Dzongkha|Dzongkha|Dzongkha|Dzongkha|Дзонг-кэ",
  fij: "Fijian|Figiano|Fidjien|Fidschi|Fiyiano|Фиджи",
  ful: "Fula|Fulah|Peul|Ful|Fula|Фулах",
  her: "Herero|Herero|Héréro|Herero|Herero|Гереро",
  hmo: "Hiri Motu|Hiri motu|Hiri motu|Hiri-Motu|Hiri motu|Хиримоту",
  ile: "Interlingue|Interlingue|Interlingue|Interlingue|Interlingue|Интерлингве",
  ipk: "Inupiaq|Inupiak|Inupiaq|Inupiak|Inupiaq|Инупиак",
  ido: "Ido|Ido|Ido|Ido|Ido|Идо",
  iku: "Inuktitut|Inuktitut|Inuktitut|Inuktitut|Inuktitut|Инуктитут",
  kal: "Kalaallisut|Groenlandese|Groenlandais|Grönländisch|Groenlandés|Гренландский",
  kau: "Kanuri|Kanuri|Kanouri|Kanuri|Kanuri|Канури",
  kas: "Kashmiri|Kashmiri|Cachemiri|Kaschmiri|Cachemir|Кашмири",
  kik: "Kikuyu|Kikuyu|Kikuyu|Kikuyu|Kikuyu|Кикуйю",
  kom: "Komi|Komi|Komi|Komi|Komi|Коми",
  kon: "Kongo|Kongo|Kikongo|Kongolesisch|Kongo|Конго",
  kua: "Kuanyama|Kuanyama|Kuanyama|Kwanyama|Kuanyama|Кунама",
  lim: "Limburgish|Limburghese|Limbourgeois|Limburgisch|Limburgués|Лимбургский",
  lub: "Luba-Katanga|Luba-katanga|Luba-katanga (kiluba)|Luba-Katanga|Luba-katanga|Луба-катанга",
  glv: "Manx|Mannese|Mannois|Manx|Manés|Мэнский",
  mah: "Marshallese|Marshallese|Marshallais|Marschallesisch|Marshalés|Маршалльский",
  nau: "Nauru|Nauru|Nauruan|Nauruisch|Nauruano|Науру",
  nav: "Navajo|Navajo|Navajo|Navajo|Navajo|Навахо",
  nde: "North Ndebele|Ndebele del nord|Ndébélé du Nord|Nord-Ndebele|Ndebele septentrional|Северный ндебеле",
  ndo: "Ndonga|Ndonga|Ndonga|Ndonga|Ndonga|Ндонга",
  iii: "Sichuan Yi|Sichuan yi|Yi du Sichuan|Yi|Yi de Sichuán|Носу",
  nbl: "South Ndebele|Ndebele del sud|Ndébélé du Sud|Süd-Ndebele|Ndebele meridional|Южный ндебеле",
  oji: "Ojibwa|Ojibwa|Ojibwa|Ojibwa|Ojibwa|Оджибва",
  chu: "Church Slavic|Slavo ecclesiastico|Slavon d’église|Kirchenslawisch|Eslavo eclesiástico|Церковнославянский",
  oss: "Ossetic|Ossetico|Ossète|Ossetisch|Osético|Осетинский",
  pli: "Pali|Pali|Pali|Pali|Pali|Пали",
  run: "Rundi|Rundi|Roundi|Rundi|Kirundi|Рунди",
  srd: "Sardinian|Sardo|Sarde|Sardisch|Sardo|Сардинский",
  sme: "Northern Sami|Sami del nord|Same du Nord|Nordsamisch|Sami septentrional|Северносаамский",
  sag: "Sango|Sango|Sango|Sango|Sango|Санго",
  ssw: "Swati|Swati|Swati|Swazi|Suazi|Свази",
  bod: "Tibetan|Tibetano|Tibétain|Tibetisch|Tibetano|Тибетский",
  tah: "Tahitian|Taitiano|Tahitien|Tahitisch|Tahitiano|Таитянский",
  ven: "Venda|Venda|Venda|Venda|Venda|Венда",
  vol: "Volapük|Volapük|Volapük|Volapük|Volapük|Волапюк",
  zha: "Zhuang|Zhuang|Zhuang|Zhuang|Zhuang|Чжуань",
};

/** A language's name in the interface language, with a capital initial: "Italiano", "Portoghese brasiliano". */
export function languageName(value: string, locale: string): string {
  const tag = languageTag(value);
  let name = ownNames[stremioLanguageCode(value)] ?? "";
  if (tag && !name) {
    try {
      const names = displayNames.get(locale) ?? new Intl.DisplayNames(locale, { type: "language", fallback: "none" });
      displayNames.set(locale, names);
      name = names.of(tag) ?? "";
    } catch { name = ""; }
  }
  if (!name) name = FALLBACK_NAMES[stremioLanguageCode(value)]?.split("|")[FALLBACK_COLUMNS[locale.slice(0, 2)] ?? 0] ?? "";
  if (!name) return value;
  return name.charAt(0).toLocaleUpperCase(locale) + name.slice(1);
}

/** Stremio's languages with their names in the interface language, in that language's alphabetical order. */
export function stremioLanguageOptions(locale: string): { code: string; name: string }[] {
  const collator = new Intl.Collator(locale, { sensitivity: "base" });
  return STREMIO_LANGUAGES.map((code) => ({ code, name: languageName(code, locale) }))
    .sort((a, b) => collator.compare(a.name, b.name));
}
