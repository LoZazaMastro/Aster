// Run the board and reader picture selection with offline cache and page responses.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import test from "node:test";
import { runInNewContext } from "node:vm";

const source = readFileSync(new URL("./controlCenterNews.ts", import.meta.url), "utf8");
const code = stripTypeScriptTypes((
  source.slice(source.indexOf("type Preview ="), source.indexOf("async function headPicture")) +
  source.slice(source.indexOf("export function articleImage("), source.indexOf("export function useArticleImage("))
).replace(/^export /gm, "") + "\n({ articleImage, cardPicture })");

const url = "https://example.org/news";
function fixture({ page = () => "hero", snapshot, savedAt = 0, remembered } = {}) {
  const reads = [];
  const context = {
    cachedNews: async () => snapshot ? { value: { hero: snapshot }, savedAt } : null,
    pagePicture: async (address) => { reads.push(address); return page(reads.length); },
    requestIdleCallback: queueMicrotask,
    setTimeout,
    localStorage: { getItem: () => JSON.stringify({ [url]: remembered }), setItem() {} },
    Date,
  };
  return { ...runInNewContext(code, context), reads };
}

test("a working feed picture is used without reading the page", async () => {
  const f = fixture();
  assert.equal(await f.cardPicture({ url, image: "rss" }, []), "rss");
  assert.equal(f.reads.length, 0);
});

test("an expired feed picture gives way to the article page's picture", async () => {
  const f = fixture();
  assert.equal(await f.cardPicture({ url, image: "rss" }, ["rss"]), "hero");
  assert.equal(f.reads.length, 1);
});

test("an expired saved page picture is read again once", async () => {
  const f = fixture({ snapshot: "old", page: () => "new" });
  assert.equal(await f.cardPicture({ url, image: "rss" }, ["rss"]), "old");
  assert.equal(f.reads.length, 0, "a valid saved picture is used without a page read");
  assert.equal(await f.cardPicture({ url, image: "rss" }, ["rss", "old"]), "new");
  assert.equal(f.reads.length, 1);
});

test("when every picture failed the card ends on the headline alone, without looping", async () => {
  const f = fixture({ snapshot: "old", page: () => "new" });
  await f.cardPicture({ url, image: "rss" }, ["rss", "old"]);
  assert.equal(await f.cardPicture({ url, image: "rss" }, ["rss", "old", "new"]), undefined);
  assert.equal(f.reads.length, 1);
});

test("a fresh page picture that fails is not read again in the same session", async () => {
  const f = fixture();
  assert.equal(await f.cardPicture({ url }, []), "hero");
  assert.equal(await f.cardPicture({ url }, ["hero"]), undefined);
  assert.equal(f.reads.length, 1);
});

test("slow network: an interrupted page read is not remembered as «no picture»", async () => {
  let fail = true;
  const f = fixture({ page: () => { if (fail) throw Error("timeout"); return "hero"; } });
  assert.equal(await f.cardPicture({ url }, []), undefined);
  fail = false;
  assert.equal(await f.cardPicture({ url }, []), "hero");
  assert.equal(f.reads.length, 2);
});

test("cold cache: two cards for the same article share one page read", async () => {
  let release;
  const gate = new Promise((resolve) => { release = resolve; });
  const f = fixture({ page: () => gate.then(() => "hero") });
  const both = Promise.all([f.cardPicture({ url }, []), f.cardPicture({ url }, [])]);
  release();
  assert.deepEqual(await both, ["hero", "hero"]);
  assert.equal(f.reads.length, 1);
});

test("an article with no picture anywhere is asked once, then the card stays plain", async () => {
  const f = fixture({ page: () => undefined });
  assert.equal(await f.cardPicture({ url }, []), undefined);
  assert.equal(await f.cardPicture({ url }, []), undefined);
  assert.equal(f.reads.length, 1);
});

test("a renewed link wins over an older article snapshot after restart", async () => {
  const now = Date.now();
  const inputs = { snapshot: "old", savedAt: now - 60_000, remembered: { image: "new", at: now - 500 } };
  const f = fixture(inputs);
  assert.equal(await f.cardPicture({ url }, []), "new");
  assert.equal(f.reads.length, 0);
  const recent = fixture({ ...inputs, savedAt: now });
  assert.equal(await recent.cardPicture({ url }, []), "old");
  assert.equal(recent.reads.length, 0);
});

test("a saved image older than seven days is fetched again", async () => {
  const f = fixture({ remembered: { image: "expired", at: Date.now() - 8 * 86_400_000 } });
  assert.equal(await f.cardPicture({ url }, []), "hero");
  assert.equal(f.reads.length, 1);
});

test("concurrent failures of the same cached image share the refresh", async () => {
  const f = fixture({ snapshot: "old" });
  const calls = Array.from({ length: 5 }, () => f.cardPicture({ url }, ["old"]));
  assert.deepEqual(await Promise.all(calls), Array(5).fill("hero"));
  assert.equal(f.reads.length, 1);
});

test("reader keeps the feed thumbnail when the full-size copy expires and vice versa", () => {
  const reader = readFileSync(new URL("./NewsReader.tsx", import.meta.url), "utf8");
  const block = reader.slice(reader.indexOf("const imagePath ="), reader.indexOf("export function NewsReader("));
  const choose = runInNewContext(stripTypeScriptTypes(block.replace(/^export /gm, "") + "\nreaderPicture"), { URL });
  const feed = "https://example.org/photo-360x240.jpg";
  const page = "https://example.org/photo.jpg?exp=1";
  assert.equal(choose(feed, page, []), page);
  assert.equal(choose(feed, page, [page]), feed);
  assert.equal(choose(feed, page, [feed]), page);
  assert.equal(choose(feed, page, [page, feed]), undefined);
  assert.equal(choose(feed, "https://example.org/other.jpg", []), feed);
});
