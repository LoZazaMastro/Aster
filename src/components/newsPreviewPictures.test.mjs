import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { setImmediate } from "node:timers/promises";
import test from "node:test";
import { runInNewContext } from "node:vm";

// Run the actual cache and preview logic with an offline image decoder and clock.
const read = file => readFileSync(new URL(file, import.meta.url), "utf8");
const cache = read("./controlCenterNews.ts");
const code = stripTypeScriptTypes((
  cache.slice(cache.indexOf("type Preview ="), cache.indexOf("async function headPicture")) +
  cache.slice(cache.indexOf("export function articleImage("), cache.indexOf("export function useArticleImage(")) +
  read("./newsPreviewPictures.ts").replace(/^import .*$/gm, "")
).replace(/^export /gm, "") + "\n({ prepareHeadline, watchHeadline, readyHeadline, articleImage })");

const story = { url: "https://example.org/news", image: "rss" };
function fixture({ metadata = () => "hero", decode = () => true, snapshot, saved } = {}) {
  const sources = [], pages = [], visible = [], timers = new Map(), listeners = new Set();
  const context = {
    cachedNews: async () => snapshot && { value: { hero: snapshot } },
    pagePicture: async url => { pages.push(url); return metadata(); },
    requestIdleCallback: queueMicrotask,
    localStorage: { getItem: () => JSON.stringify(saved ?? {}), setItem() {} },
    pictureSources: ([src]) => ["scaled/" + src, src],
    rememberDecoded() {},
    artEdge: { large: () => 768 },
    window: {
      setTimeout(fn, ms) { timers.set(fn, ms); return fn; },
      clearTimeout(fn) { timers.delete(fn); },
      addEventListener(type, fn) { assert.equal(type, "online"); listeners.add(fn); },
      removeEventListener(type, fn) { assert.equal(type, "online"); listeners.delete(fn); },
    },
    Image: class {
      naturalWidth = 640;
      naturalHeight = 360;
      async decode() {
        sources.push(this.src);
        if (!await decode(this.src, this)) throw Error("load");
      }
      removeAttribute() { this.abort?.(); }
    },
  };
  const api = runInNewContext(code, context);
  return {
    ...api, sources, pages, visible, timers, listeners,
    watch: (item = story, failed = []) => api.watchHeadline(item, failed, src => visible.push(src)),
    async tick(ms) {
      for (const [fn, delay] of [...timers]) {
        if (ms === delay) { timers.delete(fn); fn(); }
      }
      await setImmediate();
    },
  };
}

test("carousel and visible frame share a request, using the original if resizing fails", async () => {
  const f = fixture({ decode: src => src === "rss" });
  const warming = f.prepareHeadline(story);
  const close = f.watch();
  await warming;
  await setImmediate();
  close();
  await f.prepareHeadline(story);
  assert.deepEqual(f.sources, ["scaled/rss", "rss"]);
  assert.deepEqual(f.pages, []);
  assert.deepEqual(f.visible, ["rss"]);
  assert.equal(f.readyHeadline(story), "rss");
  assert.equal(f.timers.size + f.listeners.size, 0);
});

test("broken or tracking-pixel RSS art falls back to the reader image", async () => {
  const f = fixture({ decode: (src, img) => {
    if (src.endsWith("rss")) img.naturalHeight = 1;
    return true;
  } });
  await f.prepareHeadline(story);
  assert.deepEqual(f.sources, ["scaled/rss", "rss", "scaled/hero"]);
  assert.equal(f.readyHeadline(story), "scaled/hero");
  assert.deepEqual(f.pages, [story.url]);
});

test("a failed DOM image tries remaining sources, even when the preload succeeded", async () => {
  const f = fixture();
  await f.prepareHeadline(story);
  const close = f.watch(story, ["scaled/rss"]);
  await setImmediate();
  close();
  assert.deepEqual(f.visible, ["rss"]);
  assert.deepEqual(f.sources, ["scaled/rss", "rss"]);
});

test("a stored, expired hero is revalidated once, without re-requesting a duplicate source", async () => {
  const f = fixture({ snapshot: "rss", decode: src => src.endsWith("hero") });
  await f.prepareHeadline(story);
  assert.deepEqual(f.sources, ["scaled/rss", "rss", "scaled/hero"]);
  assert.deepEqual(f.pages, [story.url]);
  assert.equal(f.readyHeadline(story), "scaled/hero");
});

test("an interrupted article request can be retried while the widget remains mounted", async () => {
  let offline = true;
  const f = fixture({ metadata: () => { if (offline) throw Error("timeout"); return "back"; } });
  const close = f.watch({ url: story.url });
  await setImmediate();
  assert.equal(f.pages.length, 1);
  offline = false;
  await f.tick(1500);
  assert.equal(f.pages.length, 2);
  assert.deepEqual(f.visible, ["scaled/back"]);
  assert.equal(f.timers.size + f.listeners.size, 0);
  close();
});

test("real misses stay cached and old ambiguous negative entries are checked once", async () => {
  const f = fixture({ metadata: () => undefined, saved: { [story.url]: { at: Date.now() } } });
  const close = f.watch({ url: story.url });
  await setImmediate();
  await f.tick(1500);
  await f.tick(1500);
  assert.deepEqual(f.pages, [story.url]);
  assert.equal(f.visible.length, 0);
  assert.equal(f.timers.size, 0);
  close();
  assert.equal(f.listeners.size, 0);
});

test("online resumes after failures and a closed preview never retries", async () => {
  let offline = true;
  const f = fixture({ decode: () => !offline });
  const close = f.watch();
  await setImmediate();
  await f.tick(1500);
  offline = false;
  for (const listener of f.listeners) listener();
  await setImmediate();
  assert.deepEqual(f.visible, ["scaled/rss"]);
  assert.equal(f.listeners.size, 0);
  close();
  const g = fixture({ decode: () => false });
  const stop = g.watch();
  await setImmediate();
  stop();
  const count = g.sources.length;
  await g.tick(1500);
  assert.equal(g.sources.length, count);
  assert.equal(g.listeners.size + g.timers.size, 0);
});

test("a late old image cannot replace a new feed image or update an unmounted frame", async () => {
  const slow = Promise.withResolvers();
  const f = fixture({ decode: src => src === "scaled/rss" ? slow.promise : true });
  const close = f.watch();
  const updated = { ...story, image: "revised" };
  close();
  const stop = f.watch(updated);
  await setImmediate();
  slow.resolve(true);
  await setImmediate();
  assert.deepEqual(f.visible, ["scaled/revised"]);
  assert.equal(f.readyHeadline(updated), "scaled/revised");
  stop();
});

test("a stalled image cannot hold the carousel and eventually falls back to its original", async () => {
  const f = fixture({ decode: (src, img) => src === "rss" || new Promise(resolve => { img.abort = () => resolve(false); }) });
  const warming = f.prepareHeadline(story);
  const close = f.watch();
  await f.tick(2500);
  await warming;
  assert.equal(f.visible.length, 0);
  await f.tick(5000);
  assert.deepEqual(f.visible, ["rss"]);
  close();
  assert.equal(f.timers.size, 0);
});

test("reopening during lookup joins the original request, then reuses the saved hit", async () => {
  const page = Promise.withResolvers();
  const f = fixture({ metadata: () => page.promise });
  const item = { url: story.url };
  const first = f.watch(item);
  await setImmediate();
  first();
  const second = f.watch(item);
  page.resolve("hero");
  await setImmediate();
  second();
  await f.prepareHeadline(item);
  assert.deepEqual(f.pages, [story.url]);
  assert.deepEqual(f.visible, ["scaled/hero"]);
  assert.deepEqual(f.sources, ["scaled/hero"]);
  const saved = fixture({ saved: { [story.url]: { at: Date.now(), image: "hero" } } });
  await saved.prepareHeadline(item);
  assert.deepEqual(saved.pages, []);
  assert.equal(saved.readyHeadline(item), "scaled/hero");
});

test("interrupted lookups release the two reader slots for queued headlines", async () => {
  const gates = Array.from({ length: 3 }, () => Promise.withResolvers());
  let next = 0;
  const f = fixture({ metadata: () => gates[next++].promise });
  const all = Promise.all(gates.map((_, i) => f.articleImage(story.url + i)));
  await setImmediate();
  assert.equal(next, 2);
  gates[1].reject(Error("reader priority"));
  await setImmediate();
  assert.equal(next, 3);
  gates[0].resolve("first");
  gates[2].resolve("last");
  assert.deepEqual(await all, ["first", undefined, "last"]);
});

test("the preview cache is bounded across many stories", async () => {
  const f = fixture();
  await f.prepareHeadline(story);
  for (let i = 0; i < 64; i++) await f.prepareHeadline({ ...story, url: story.url + i });
  assert.equal(f.readyHeadline(story), undefined);
  assert.equal(f.readyHeadline({ ...story, url: story.url + 63 }), "scaled/rss");
});
