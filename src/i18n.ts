import { batchStrings } from "./locales/background-batches";
import { desktopStrings } from "./locales/desktop-controls";
import { de } from "./locales/de";
import { es } from "./locales/es";
import { fr } from "./locales/fr";
import { ru } from "./locales/ru";
import { it } from "./locales/it";
import { controlCenterStrings } from "./locales/control-center";
import { setupExtrasStrings } from "./locales/setup-extras";
import { gameCustomizationStrings } from "./locales/game-customization";
import { musicWelcomeStrings } from "./locales/music-welcome";
import { serviceStrings } from "./locales/services";
import { emulatorStrings } from "./locales/emulator";
import { emulationSetupStrings } from "./locales/emulation-setup";
import { discordStrings } from "./locales/discord";
import { settingsHelpStrings } from "./locales/settings-help";
import { stremioSettingsStrings } from "./locales/stremio-settings";
import { libraryViewStrings } from "./locales/library-view";
import { windowsUpdateStrings } from "./locales/windows-update";
import { networkStrings } from "./locales/network";
import { asterUpdateStrings } from "./locales/aster-update";
import { creditsStrings } from "./locales/credits";
import { navigationStrings } from "./locales/navigation-menu";
import { activityPanelStrings } from "./locales/activity-panel";
import { controllerBatteryStrings } from "./locales/controller-batteries";
import { steamDialogStrings } from "./locales/steam-dialog";
import { steamDownloadsStrings } from "./locales/steam-downloads";
import { tonightStrings } from "./locales/tonight";
import { deviceStrings } from "./locales/devices";
import { consoleLogonStrings } from "./locales/console-logon";
import { nativeEmulatorStrings } from "./locales/native-emulator";
import { nativeSettingHelpTranslations } from "./locales/native-setting-help";
import { extraLanguages } from "./locales/translations/languages";

/** Forms of a counted phrase, by `Intl.PluralRules` category; `other` is the fallback. */
export type Plural = { one?: string; few?: string; many?: string; other: string };
export type Catalog = Record<string, string | Plural>;

/**
 * Interface languages. The code is written in English and English strings are the lookup
 * keys, so a missing translation shows the English text rather than a key.
 */
const CATALOGS: Record<string, Catalog> = { en: {}, de, es, fr, ru, it };
const LOCALES: Record<string, string> = { en: "en-US", fr: "fr-FR", de: "de-DE", es: "es-ES", ru: "ru-RU", it: "it-IT" };
const STEAM: Record<string, string> = { fr: "french", de: "german", es: "spanish", ru: "russian", it: "italian" };
for (const extra of extraLanguages) { LOCALES[extra.id] = extra.locale; STEAM[extra.id] = extra.steam; }

/** The later languages' strings, one file each, fetched only when the language is used. */
const LOADERS = Object.fromEntries(Object.entries(
  import.meta.glob<Catalog>("./locales/translations/*.json", { import: "default" }),
).map(([path, load]) => [path.replace(/^.*\/|\.json$/g, ""), load]));
const loading = new Map<string, Promise<void>>();

/** Labels are in their own language, as consoles do. Only complete languages are listed. */
export const LANGUAGES: { id: string; label: string }[] = [
  { id: "de", label: "Deutsch" },
  { id: "en", label: "English" },
  { id: "es", label: "Español" },
  { id: "fr", label: "Français" },
  { id: "it", label: "Italiano" },
  { id: "ru", label: "Русский" },
  ...extraLanguages.filter(({ id }) => id in LOADERS).map(({ id, label }) => ({ id, label })),
].sort((a, b) => a.label.localeCompare(b.label, "en"));
const AVAILABLE = new Set(LANGUAGES.map(({ id }) => id));

let lang = "en";
let catalog: Catalog = {};
let plurals = new Intl.PluralRules("en-US");

/** The interface language for a system language tag, regional variants included. */
export function systemLanguageId(tag: string): string {
  const [base = "", region = ""] = tag.toLowerCase().split(/[-_]/);
  const pick = (...ids: string[]) => ids.find((id) => AVAILABLE.has(id)) ?? "en";
  switch (base) {
    case "pt": return region === "br" ? pick("pt-BR", "pt-PT") : pick("pt-PT", "pt-BR");
    // Latin American Spanish for every Spanish outside Spain.
    case "es": return region && region !== "es" ? pick("es-419", "es") : pick("es", "es-419");
    // Simplified Chinese only: Traditional regions and scripts keep English.
    case "zh": return /^(cn|sg|hans)$/.test(region) || !region ? pick("zh-CN") : "en";
    case "no": case "nn": case "nb": return pick("nb");
    default: return pick(base);
  }
}

/** Resolves a missing or legacy language to the locale Aster previously used for it. */
export function resolveLanguageId(id?: string): string {
  if (id && AVAILABLE.has(id)) return id;
  return systemLanguageId(navigator.language);
}

/** Whether a language's strings are ready for `t()` and `tIn()`. */
export const languageReady = (id: string) => Object.hasOwn(CATALOGS, resolveLanguageId(id));

/** Fetches a language's strings once. Call it before showing the interface in that language. */
export function loadLanguage(id?: string): Promise<void> {
  const resolved = resolveLanguageId(id);
  if (Object.hasOwn(CATALOGS, resolved)) return Promise.resolve();
  let pending = loading.get(resolved);
  if (!pending) {
    pending = LOADERS[resolved]().then((strings) => {
      CATALOGS[resolved] = strings;
      if (lang === resolved) catalog = strings;
    }, () => { loading.delete(resolved); });
    loading.set(resolved, pending);
  }
  return pending;
}

/** Every listed language, for screens that show several at once (setup's language choice). */
export const loadAllLanguages = () => Promise.all(LANGUAGES.map(({ id }) => loadLanguage(id))).then(() => undefined);

/** Today's brand is written XBOX; the consoles keep their own name, «Microsoft Xbox» and «Microsoft Xbox 360» (request 162). */
const XBOX_BRAND = /(?<!Microsoft )\bXbox\b/g;

/** A string in a language other than the interface's, such as setup's greeting in the language
 *  the player is looking at. */
export function tIn(id: string, text: string): string {
  const entry = consoleLogonStrings[id]?.[text] ?? deviceStrings[id]?.[text] ?? tonightStrings[id]?.[text] ?? steamDialogStrings[id]?.[text] ?? steamDownloadsStrings[id]?.[text] ?? controllerBatteryStrings[id]?.[text] ?? activityPanelStrings[id]?.[text] ?? navigationStrings[id]?.[text] ?? windowsUpdateStrings[id]?.[text] ?? networkStrings[id]?.[text] ?? asterUpdateStrings[id]?.[text] ?? creditsStrings[id]?.[text] ?? libraryViewStrings[id]?.[text] ?? stremioSettingsStrings[id]?.[text] ?? settingsHelpStrings[id]?.[text] ?? batchStrings[id]?.[text] ?? desktopStrings[id]?.[text] ?? discordStrings[id]?.[text] ?? emulationSetupStrings[id]?.[text] ?? emulatorStrings[id]?.[text] ?? serviceStrings[id]?.[text] ?? setupExtrasStrings[id]?.[text] ?? controlCenterStrings[id]?.[text] ?? gameCustomizationStrings[id]?.[text] ?? musicWelcomeStrings[id]?.[text] ?? nativeEmulatorStrings[id]?.[text] ?? nativeSettingHelpTranslations[id]?.[text] ?? CATALOGS[id]?.[text] ?? text;
  return (typeof entry === "string" ? entry : entry.other).replace(XBOX_BRAND, "XBOX");
}

/** Switches the interface to a language id and returns the one in use. A language whose strings
 *  are not loaded yet keeps the current one: load it with `loadLanguage`, then switch again. */
export function setLanguage(id: string): string {
  const next = resolveLanguageId(id);
  if (!Object.hasOwn(CATALOGS, next)) { void loadLanguage(next); return lang; }
  lang = next;
  catalog = CATALOGS[lang];
  plurals = new Intl.PluralRules(locale());
  document.documentElement.lang = lang;
  return lang;
}

export const language = () => lang;

/** The current language's own text for a key that is not English text, such as a table's id. */
export function catalogText(key: string): string | undefined {
  const entry = catalog[key];
  return typeof entry === "string" ? entry : undefined;
}

/** BCP 47 tag for dates and numbers. */
export const locale = () => LOCALES[lang] ?? "en-US";

/** The language Steam's store pages answer in. */
export const steamLanguage = () => STEAM[lang] ?? "english";

/** A backend error: the ones with a fixed text have translations, the rest stay as they are. */
/** Outside the Tauri shell (the browser preview) a native call fails on the missing bridge: say what it means. */
const NO_DESKTOP_BRIDGE = /reading '(?:invoke|transformCallback|metadata)'|__TAURI(?:_INTERNALS)?__/;
export const errorText = (e: unknown) => {
  const text = String(e).replace("Settings → Accounts", "Settings → Library → Accounts");
  return NO_DESKTOP_BRIDGE.test(text) ? t("Available in the desktop app") : t(text);
};

/**
 * The interface string in the current language. `{name}` placeholders take `vars`:
 * `t("Added {name}", { name })`. Counts pick their own key: `n === 1 ? t("1 game") : t("{n} games", { n })`,
 * and a language with more forms (Russian) gives that key a `Plural`, chosen by `vars.n` or
 * else the first number among the vars.
 */
export function t(text: string, vars?: Record<string, string | number>): string {
  const entry = consoleLogonStrings[lang]?.[text] ?? deviceStrings[lang]?.[text] ?? tonightStrings[lang]?.[text] ?? steamDialogStrings[lang]?.[text] ?? steamDownloadsStrings[lang]?.[text] ?? controllerBatteryStrings[lang]?.[text] ?? activityPanelStrings[lang]?.[text] ?? navigationStrings[lang]?.[text] ?? windowsUpdateStrings[lang]?.[text] ?? networkStrings[lang]?.[text] ?? asterUpdateStrings[lang]?.[text] ?? creditsStrings[lang]?.[text] ?? libraryViewStrings[lang]?.[text] ?? stremioSettingsStrings[lang]?.[text] ?? settingsHelpStrings[lang]?.[text] ?? batchStrings[lang]?.[text] ?? desktopStrings[lang]?.[text] ?? discordStrings[lang]?.[text] ?? emulationSetupStrings[lang]?.[text] ?? emulatorStrings[lang]?.[text] ?? serviceStrings[lang]?.[text] ?? setupExtrasStrings[lang]?.[text] ?? controlCenterStrings[lang]?.[text] ?? gameCustomizationStrings[lang]?.[text] ?? musicWelcomeStrings[lang]?.[text] ?? nativeEmulatorStrings[lang]?.[text] ?? nativeSettingHelpTranslations[lang]?.[text] ?? catalog[text] ?? text;
  let s: string;
  if (typeof entry === "string") s = entry;
  else {
    const count = vars?.n ?? Object.values(vars ?? {}).find((v) => typeof v === "number");
    s = (typeof count === "number" && entry[plurals.select(count) as keyof Plural]) || entry.other;
  }
  s = s.replace(XBOX_BRAND, "XBOX");
  return vars ? s.replace(/\{(\w+)\}/g, (m, k: string) => (k in vars ? String(vars[k]) : m)) : s;
}
