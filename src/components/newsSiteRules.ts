/**
 * Per-publisher hints for the news reader. The generic extractor in newsArticleBlocks.ts must work on its own:
 * a rule only names the body container when the page offers several, and the boxes of that site the
 * generic rules cannot tell apart from the article (share bars, inline "read also" teasers, ad slots).
 * Each entry was checked on real pages fetched with Aster's user agent (see qa/news-reader).
 */
export type NewsSiteRule = {
  /** Container(s) of the article text, most specific first. */
  body?: string;
  /** Boxes inside the body that are not part of the article. */
  remove?: string;
  /** The page's own data (Next.js / Apollo state, read by news_article/structured.rs) carries the whole story as
   *  typed nodes: the reader takes the body from there and the markup only when the data has none. */
  structured?: boolean;
};

const rules: Record<string, NewsSiteRule> = {
  "ansa.it": { body: ".news-txt", remove: ".article-copyright" },
  "ilpost.it": { remove: '[class^="share_"], [class*=" share_"], .adv_gam, #audioPlayerArticle' },
  // The article is split in div.c-article-section blocks; the page also carries Sky's product menu
  // (c-global-nav) and «Ultime notizie / I più letti» sections (c-section-divider).
  "tg24.sky.it": { body: ".c-article-section", remove: ".c-section-divider, .c-global-nav, .c-article-section__share, .c-banner" },
  // Dataroom and long reads keep their text in div.chapter-paragraph without <p>.
  "corriere.it": { body: ".chapter, .content-article, [itemprop=\"articleBody\"]", remove: ".bannerLeft, .DATAROOM_quote" },
  "ilsole24ore.com": { remove: ".gpt24-suggest, .atranslate, .aread, [class*='readingtime']" },
  "multiplayer.it": { body: ".article__content", remove: ".article__body__leggi-anche, ._noads[class*='leggi']" },
  "rollingstone.it": { body: "#testo-contenitore .c-content, .c-content.t-copy" },
  "open.online": { body: ".container-main-content", remove: "[class*='donazione'], [href*='donazioni']" },
  "dissapore.com": { remove: ".related-post, .share-buttons" },
  // «Approfondisci» boxes (aside.floatrecirc) sit inside div.recircblock together with the next paragraph.
  "it.ign.com": { body: "#id_text", remove: ".floatrecirc" },
  "tomshw.it": { body: ".article-content, .entry-content, [itemprop=\"articleBody\"]" },
  "spaziogames.it": { body: ".article-content, .entry-content, [itemprop=\"articleBody\"]" },
  "tagesschau.de": { remove: ".teaser-absatz, .teaser-xs, .meldungsfooter" },
  // Sponsored boxes (.h-bic inside .opti-kyd), the «install the app» card and the consent text over YouTube players.
  // Eurosport renders the story among navigation, ad slots and related-story rails, and serves it only to a
  // browser (Akamai turns plain clients away), so it comes through the hidden WebView with its page data.
  "eurosport.it": { structured: true },
  "eurosport.com": { structured: true },
  "eurosport.fr": { structured: true },
  "eurosport.de": { structured: true },
  "eurosport.es": { structured: true },
  "numerama.com": { body: ".article-content", remove: ".embed-consent-overlay, .opti-kyd, .h-bic, .card-install-pwa" },
};

export function newsSiteRule(host: string | undefined): NewsSiteRule | undefined {
  if (!host) return undefined;
  const name = host.toLowerCase().replace(/^www\./, "");
  for (let domain = name; domain.includes("."); domain = domain.slice(domain.indexOf(".") + 1)) {
    const rule = rules[domain];
    if (rule) return rule;
  }
  return undefined;
}
