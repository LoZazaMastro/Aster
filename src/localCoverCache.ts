// Imported artwork is versioned on every save. Keep its bytes ready across virtual-grid remounts.
const covers = new Map<string, string>();
const pending = new Map<string, Promise<string>>();
const budget = 64 * 1024 * 1024;
let used = 0;

// Aster names imported art with a timestamp and scraped art with a content hash.
export function coverPreviewSize(path: string) {
  const immutable = /(?:^|[\\/])(?:[a-f0-9]{16}-(?:square|portrait)|[^\\/]+-(?:cover|square_cover)-\d{12,}(?:-\d+)?)\.(?:png|jpe?g|webp)$/i;
  if (!immutable.test(path)) return 0;
  return Math.min(2048, Math.max(1024, Math.ceil(screen.width * devicePixelRatio / 4 / 512) * 512));
}

const cacheKey = (src: string, size: number) => JSON.stringify([src, size]);
export function cachedCover(src: string, size: number) {
  return covers.get(cacheKey(src, size));
}

export function loadLocalCover(src: string, size: number): Promise<string> {
  const key = cacheKey(src, size);
  const cached = covers.get(key);
  if (cached) {
    covers.delete(key);
    covers.set(key, cached);
    return Promise.resolve(cached);
  }
  const loading = pending.get(key);
  if (loading) return loading;
  const request = readCover(src, key, size).catch(() => src).finally(() => pending.delete(key));
  pending.set(key, request);
  return request;
}

let writes = 0;
const decodeSlots = [Promise.resolve(), Promise.resolve()];
let nextSlot = 0;
async function preview(original: Blob, size: number) {
  if (!size || !/^image\/(?:jpeg|png|webp)$/i.test(original.type)) return original;
  // Preserve animated covers.
  if (original.type === "image/webp") {
    const header = new DataView(await original.slice(0, 21).arrayBuffer());
    if (header.byteLength < 21 || (header.getUint32(12) === 0x56503858 && (header.getUint8(20) & 2))) return original;
  }
  if (original.type === "image/png") {
    const chunks = new DataView(await original.slice(0, 65536).arrayBuffer());
    let offset = 8;
    while (offset + 8 <= chunks.byteLength) {
      const chunk = chunks.getUint32(offset + 4);
      if (chunk === 0x6163544c) return original; // acTL
      if (chunk === 0x49444154) break; // IDAT
      offset += 12 + chunks.getUint32(offset);
    }
    if (offset + 8 > chunks.byteLength) return original;
  }
  const bitmap = await createImageBitmap(original);
  try {
    const scale = Math.min(1, size / Math.max(bitmap.width, bitmap.height));
    if (scale === 1 && original.size < 1024 * 1024) return original;
    const canvas = document.createElement("canvas");
    canvas.width = Math.max(1, Math.round(bitmap.width * scale));
    canvas.height = Math.max(1, Math.round(bitmap.height * scale));
    const context = canvas.getContext("2d");
    if (!context) return original;
    context.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
    const reduced = await new Promise<Blob | null>(done => canvas.toBlob(done, "image/webp", 0.94));
    return reduced && reduced.size < original.size ? reduced : original;
  } finally { bitmap.close(); }
}

async function readCover(src: string, key: string, size: number) {
  const disk = size ? await window.caches?.open("aster.game-cover-previews.v1").catch(() => undefined) : undefined;
  const request = new URL("/game-cover-previews/" + encodeURIComponent(key), location.origin).href;
  const stored = await disk?.match(request).catch(() => undefined);
  let blob;
  if (stored) blob = await stored.blob();
  else {
    const response = await fetch(src);
    if (!response.ok) return src;
    const original = await response.blob();
    if (original.size > 16 * 1024 * 1024) return src;
    if (size && original.size > 128 * 1024) {
      const slot = nextSlot++ % decodeSlots.length;
      const resized = decodeSlots[slot].then(() => preview(original, size)).catch(() => original);
      decodeSlots[slot] = resized.then(() => {});
      blob = await resized;
    } else blob = original;
    if (disk && blob !== original) {
      await disk.put(request, new Response(blob)).catch(() => {});
      if (writes++ % 64 === 0) {
        void disk.keys().then(keys => Promise.all(keys.slice(0, Math.max(0, keys.length - 2048)).map(old => disk.delete(old)))).catch(() => {});
      }
    }
  }
  if (!blob.size || blob.size > 16 * 1024 * 1024) return src;
  const data = await new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(blob);
  });
  for (const [old, value] of covers) {
    if (used + data.length <= budget && covers.size < 2048) break;
    covers.delete(old);
    used -= value.length;
  }
  covers.set(key, data);
  used += data.length;
  return data;
}
