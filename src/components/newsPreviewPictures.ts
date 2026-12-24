import { artEdge, rememberDecoded } from "../artLoader";
import { pictureSources } from "./ControlCenterCarousel";
import { articleImage, type Headline } from "./controlCenterNews";

type Story = Pick<Headline, "url" | "image">;
type Picture = { promise: Promise<string | undefined>; src?: string };
const previewPictures = new Map<string, Picture>();

export function headlineKey({ url, image }: Story) {
  return JSON.stringify([url, image, artEdge.large()]);
}

export function readyHeadline(article: Story) {
  return previewPictures.get(headlineKey(article))?.src;
}

async function decode(src: string) {
  const img = new Image();
  img.decoding = "async";
  img.referrerPolicy = "no-referrer";
  img.src = src;
  // Removing the request also interrupts decode() if a server stops responding.
  const timeout = window.setTimeout(() => img.removeAttribute("src"), 5000);
  try {
    await img.decode();
    if (img.naturalWidth < 8 || img.naturalHeight < 8) return false;
    rememberDecoded(src, img);
    return true;
  } catch {
    return false;
  } finally {
    window.clearTimeout(timeout);
  }
}

async function findPicture({ url, image }: Story, failed: readonly string[]) {
  const tried = new Set(failed);
  async function tryImage(address?: string) {
    if (!address) return;
    for (const src of pictureSources([address])) {
      if (tried.has(src)) continue;
      tried.add(src);
      if (await decode(src)) return src;
    }
  }

  const feed = await tryImage(image);
  if (feed) return feed;
  const hero = await articleImage(url);
  if (!hero) return;
  const page = await tryImage(hero);
  if (page) return page;
  // A saved article may carry an expired CDN link. Refresh it once if it came from storage.
  return tryImage(await articleImage(url, hero));
}

// The clock, neighbours and visible frame share one request. A replaced feed image or
// screen size gets its own entry, so a late reply cannot overwrite its successor.
function load(article: Story, failed: readonly string[]) {
  const key = headlineKey(article);
  const known = previewPictures.get(key);
  if (known && (!known.src || !failed.includes(known.src))) return known.promise;
  if (previewPictures.size >= 64) previewPictures.delete(previewPictures.keys().next().value!);
  const picture: Picture = { promise: findPicture(article, failed).catch(() => undefined).then(src => {
    if (src) picture.src = src;
    else if (previewPictures.get(key) === picture) previewPictures.delete(key);
    return src;
  }) };
  previewPictures.set(key, picture);
  return picture.promise;
}

// A pending page lookup may be waiting behind the article reader. Let the title turn
// on time and let the visible frame pick up the result when it arrives.
export function prepareHeadline(article: Story) {
  return new Promise<void>(resolve => {
    const timeout = window.setTimeout(resolve, 2500);
    void load(article, []).then(() => { window.clearTimeout(timeout); resolve(); });
  });
}

export function watchHeadline(article: Story, failed: readonly string[], show: (src: string) => void) {
  let active = true;
  let timer: number | undefined;
  let pending = false;
  const attempt = async (retry: boolean) => {
    if (!active || pending) return;
    pending = true;
    const src = await load(article, failed);
    pending = false;
    if (!active) return;
    if (src) {
      window.removeEventListener("online", connected);
      show(src);
    } else if (retry) {
      timer = window.setTimeout(connected, 1500);
    }
  };
  function connected() {
    window.clearTimeout(timer);
    void attempt(false);
  }
  window.addEventListener("online", connected);
  void attempt(true);
  return () => {
    active = false;
    window.clearTimeout(timer);
    window.removeEventListener("online", connected);
  };
}
