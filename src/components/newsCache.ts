import type { Headline } from "./controlCenterNews";
import type { NewsArticle } from "./newsArticleBlocks";

type NewsCache = { articles: NewsArticle; feeds: Headline[] };
type Collection = keyof NewsCache;
type Snapshot<T> = { url: string; savedAt: number; value: T };

const limit: Record<Collection, number> = { articles: 60, feeds: 30 };
const maxAge = 7 * 24 * 60 * 60_000;
const maxSnapshotSize = 512 * 1024;
let opening: Promise<IDBDatabase | null> | undefined;

function openCache() {
  return opening ??= new Promise<IDBDatabase | null>((resolve) => {
    try {
      const request = indexedDB.open("aster-news-cache", 1);
      request.onupgradeneeded = () => {
        for (const name of ["articles", "feeds"] as const) {
          request.result.createObjectStore(name, { keyPath: "url" }).createIndex("savedAt", "savedAt");
        }
      };
      request.onsuccess = () => {
        request.result.onversionchange = () => { request.result.close(); opening = undefined; };
        resolve(request.result);
      };
      request.onerror = request.onblocked = () => resolve(null);
    } catch { resolve(null); }
  });
}

export async function cachedNews<T extends Collection>(name: T, url: string) {
  const database = await openCache();
  if (!database) return null;
  return new Promise<Snapshot<NewsCache[T]> | null>((resolve) => {
    try {
      const request = database.transaction(name).objectStore(name).get(url);
      request.onsuccess = () => {
        const snapshot = request.result as Snapshot<NewsCache[T]> | undefined;
        resolve(snapshot && Date.now() - snapshot.savedAt < maxAge ? snapshot : null);
      };
      request.onerror = () => resolve(null);
    } catch { resolve(null); }
  });
}

export async function saveNewsSnapshot<T extends Collection>(name: T, url: string, value: NewsCache[T]) {
  const database = await openCache();
  if (!database || JSON.stringify(value).length > maxSnapshotSize) return;
  try {
    const store = database.transaction(name, "readwrite").objectStore(name);
    store.put({ url, savedAt: Date.now(), value });
    const count = store.count();
    count.onsuccess = () => {
      const expired = Date.now() - maxAge;
      let excess = count.result - limit[name];
      const oldest = store.index("savedAt").openCursor();
      oldest.onsuccess = () => {
        const cursor = oldest.result;
        if (!cursor || (excess <= 0 && Number(cursor.key) >= expired)) return;
        cursor.delete();
        excess--;
        cursor.continue();
      };
    };
  } catch { /* The feed and reader continue to work if the cache is unavailable. */ }
}
