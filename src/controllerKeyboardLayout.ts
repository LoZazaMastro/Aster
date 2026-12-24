const layouts: Record<string, [string, string, string, string]> = {
  en: ["1234567890", "qwertyuiop", "asdfghjkl:", "zxcvbnm-'."],
  it: ["1234567890", "qwertyuiop", "asdfghjkl@", "zxcvbnm,.-"],
  de: ["1234567890", "qwertzuiop", "asdfghjkl@", "yxcvbnm,.-"],
  fr: ["1234567890", "azertyuiop", "qsdfghjklm", "wxcvbn,;:."],
  es: ["1234567890", "qwertyuiop", "asdfghjkl@", "zxcvbnm,.-"],
  ru: ["1234567890", "йцукенгшщз", "фывапролдж", "ячсмитьбюё"],
};

const common: Record<string, string> = {
  a: "àáâäãåāæą",
  c: "çćč",
  d: "ďđð",
  e: "èéêëēęě",
  g: "ğ",
  i: "ìíîïīıį",
  l: "łľ",
  n: "ñńň",
  o: "òóôöõøōœ",
  r: "ř",
  s: "ßśšş",
  t: "ťþ",
  u: "ùúûüūů",
  y: "ýÿ",
  z: "źżž",
  0: "⁰°₀",
  1: "¹½⅓¼₁",
  2: "²⅔₂",
  3: "³¾₃",
  4: "⁴₄",
  5: "⁵₅",
  6: "⁶₆",
  7: "⁷₇",
  8: "⁸⅛₈",
  9: "⁹₉",
  ".": "…",
  "-": "–—−",
  "'": "’‘",
  "!": "¡",
  "?": "¿",
  "е": "ё",
  "и": "й",
  "з": "хъ",
  "ж": "э",
  "ь": "ъ",
  "ё": "е",
};

const first: Record<string, Record<string, string>> = {
  it: { a: "à", e: "èé", i: "ì", o: "òó", u: "ù" },
  de: { a: "ä", o: "ö", u: "ü", s: "ß" },
  fr: { a: "àâæ", c: "ç", e: "éèêë", i: "îï", o: "ôœ", u: "ùûü", y: "ÿ" },
  es: { a: "á", e: "é", i: "í", n: "ñ", o: "ó", u: "úü" },
};

/** The key arrangements a player can choose whatever the interface language, each under the layout's own name. */
export const KEYBOARD_LAYOUTS = [["qwerty", "QWERTY"], ["azerty", "AZERTY"], ["qwertz", "QWERTZ"], ["jcuken", "ЙЦУКЕН"]] as const;
export type KeyboardLayout = typeof KEYBOARD_LAYOUTS[number][0];
const arrangements: Record<KeyboardLayout, string> = { qwerty: "en", azerty: "fr", qwertz: "de", jcuken: "ru" };

/** The rows of the layout chosen in Settings; without a choice, the layout of the interface language.
 *  Only the arrangement changes: the accented letters under each key still follow the language. */
export function keyboardRows(language: string, layout?: string): string[][] {
  const own = layouts[language] ?? layouts.en;
  const chosen = layout && Object.prototype.hasOwnProperty.call(arrangements, layout) ? layouts[arrangements[layout as KeyboardLayout]] : own;
  // A language that already types on QWERTY keeps its own punctuation keys.
  const rows = layout === "qwerty" && own[1] === layouts.en[1] ? own : chosen;
  return rows.map((row) => Array.from(row));
}

export function keyboardVariants(base: string, language: string): string[] {
  const lower = base.toLowerCase();
  const symbols = Array.from((first[language]?.[lower] ?? "") + (common[lower] ?? ""));
  const upper = base !== lower;
  return [...new Set([base, ...symbols.map((symbol) => upper ? symbol === "ß" ? "ẞ" : symbol.toUpperCase() : symbol)])];
}
