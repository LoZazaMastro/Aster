import assert from "node:assert/strict";
import test from "node:test";
import { removedNewsSource } from "./newsSourceName.ts";

test("removed publishers are excluded from direct and saved Google News feeds", () => {
  for (const address of [
    "https://video.eurosport.com/rss.xml",
    "https://www.eurosport.co.uk/rss.xml",
    "https://www.gazzetta.it/rss/home.xml",
    "https://news.google.com/rss/search?q=site%3Agazzetta.it&hl=it-IT&gl=IT",
    "https://news.google.com/rss/search?q=site%3Awww.eurosport.it",
    "https://news.google.com/rss/search?q=site:gazzetta.it",
    "https://news.google.com/rss/search?q=site%3Areuters.com&hl=en-US&gl=US&ceid=US%3Aen",
    "https://www.reuters.com/world/some-article/",
    "https://news.google.com/rss/search?q=site%3Acorriere.it&hl=it-IT&gl=IT&ceid=IT%3Ait",
    "https://www.corriere.it/rss/homepage.xml",
  ]) assert.equal(removedNewsSource(address), true, address);

  for (const address of [
    "https://www.eurogamer.net/feed/",
    "https://news.google.com/rss/search?q=site%3Arainews.it",
    "https://example.org/gazzetta.it/support?publisher=eurosport.com",
    "https://notgazzetta.it/rss.xml",
    "https://gazzetta.it.example.org/rss.xml",
  ]) assert.equal(removedNewsSource(address), false, address);
});

test("aggregated headlines are checked by publisher without filtering other newspapers", () => {
  const article = "https://news.google.com/rss/articles/example";
  assert.equal(removedNewsSource(article, "La Gazzetta dello Sport"), true);
  assert.equal(removedNewsSource(article, "Eurosport Italia"), true);
  assert.equal(removedNewsSource(article, "Gazzetta di Parma"), false);
  assert.equal(removedNewsSource(article, "Eurogamer"), false);
});
