const layouts: Record<string, [string, string, string, string]> = {
  en: ["1234567890", "qwertyuiop", "asdfghjkl:", "zxcvbnm-'."],
  it: ["1234567890", "qwertyuiop", "asdfghjkl@", "zxcvbnm,.-"],
  de: ["1234567890", "qwertzuiop", "asdfghjkl@", "yxcvbnm,.-"],
  fr: ["1234567890", "azertyuiop", "qsdfghjklm", "wxcvbn,;:!"],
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

export function keyboardRows(language: string): string[][] {
  return (layouts[language] ?? layouts.en).map((row) => Array.from(row));
}

export function keyboardVariants(base: string, language: string): string[] {
  const lower = base.toLowerCase();
  const symbols = Array.from((first[language]?.[lower] ?? "") + (common[lower] ?? ""));
  const upper = base !== lower;
  return [...new Set([base, ...symbols.map((symbol) => upper ? symbol === "ß" ? "ẞ" : symbol.toUpperCase() : symbol)])];
}
