import { createReadStream, promises as fs } from "node:fs";
import { basename, dirname, extname, isAbsolute, join, relative, resolve, sep } from "node:path";
import type { IncomingMessage, ServerResponse } from "node:http";
import type { Plugin } from "vite";

const audioTypes: Record<string, string> = {
  ".mp3": "audio/mpeg", ".m4a": "audio/mp4", ".aac": "audio/aac",
  ".wav": "audio/wav", ".ogg": "audio/ogg", ".opus": "audio/ogg", ".flac": "audio/flac",
};
const imageExtensions = new Set([".png", ".jpg", ".jpeg", ".webp"]);
const skipped = new Set(["node_modules", ".git", "__commonredist", "_commonredist", "redist", "directx", "crashreportclient"]);

function inside(root: string, value: string) {
  const local = relative(root, value);
  return !isAbsolute(local) && local !== ".." && !local.startsWith(".." + sep);
}

async function exactPath(root: string, raw: unknown) {
  if (typeof raw !== "string" || !isAbsolute(raw) || !inside(root, resolve(raw))) throw new Error("Location unavailable");
  const actual = await fs.realpath(raw);
  if (!inside(root, actual)) throw new Error("Location unavailable");
  return actual;
}

async function executable(path: string) {
  if (!/\.exe$/i.test(path) || /^(setup|uninst|updater|crash|vcredist|easyanticheat)/i.test(basename(path))) return false;
  const file = await fs.open(path, "r");
  try {
    const dos = Buffer.alloc(64);
    if ((await file.read(dos, 0, 64, 0)).bytesRead !== 64 || dos.readUInt16LE() !== 0x5a4d) return false;
    const offset = dos.readUInt32LE(60);
    if (offset < 64 || offset > 1024 * 1024) return false;
    const pe = Buffer.alloc(94);
    if ((await file.read(pe, 0, 94, offset)).bytesRead !== 94 || pe.readUInt32LE() !== 0x4550) return false;
    const flags = pe.readUInt16LE(22);
    return (flags & 0x2) !== 0 && (flags & 0x3000) === 0 && [2, 3].includes(pe.readUInt16LE(92));
  } finally { await file.close(); }
}

async function walk(folder: string, mode: "games" | "music") {
  const pending: [string, number][] = [[folder, 0]];
  const found = [];
  const limit = mode === "games" ? 80 : 1000;
  let visited = 0;
  let truncated = false;
  const end = Date.now() + 5000;
  while (pending.length && found.length < limit) {
    const [parent, depth] = pending.shift()!;
    const entries = await fs.readdir(parent, { withFileTypes: true }).catch(() => []);
    for (const entry of entries) {
      if (++visited > 12000 || Date.now() >= end || found.length >= limit) return { found, truncated: true };
      if (entry.isSymbolicLink() || skipped.has(entry.name.toLowerCase()) || entry.name.startsWith(".")) continue;
      const item = join(parent, entry.name);
      if (entry.isDirectory()) {
        if (depth < 8) pending.push([item, depth + 1]);
        else truncated = true;
      } else if (entry.isFile() && (mode === "music" ? !!audioTypes[extname(item).toLowerCase()] : await executable(item).catch(() => false))) {
        found.push(item);
      }
    }
  }
  return { found, truncated: truncated || pending.length > 0 };
}

async function objectBody(request: IncomingMessage) {
  let raw = "";
  for await (const part of request) {
    raw += part.toString();
    if (raw.length > 8192) throw new Error("Invalid preview request");
  }
  return JSON.parse(raw) as { folder?: string | null; images?: boolean };
}

function audioRange(header: string, size: number) {
  const match = /^bytes=(\d*)-(\d*)$/.exec(header);
  if (!match || (!match[1] && !match[2]) || !size) return null;
  const start = match[1] ? Number(match[1]) : Math.max(0, size - Number(match[2]));
  const end = match[1] && match[2] ? Math.min(size - 1, Number(match[2])) : size - 1;
  if (!Number.isSafeInteger(start) || !Number.isSafeInteger(end) || start > end) return null;
  return { start, end };
}

export function asterFolderPreview(): Plugin {
  return {
    name: "aster-folder-preview",
    apply: "serve",
    configureServer(server) {
      const workspace = fs.realpath(resolve(server.config.root, ".."));
      const scannedAudio = new Map<string, string>();
      server.middlewares.use("/__aster_preview", (request, response, next) => {
        const path = new URL(request.url || "/", "http://127.0.0.1");
        if (!["/folders", "/games", "/music", "/audio"].includes(path.pathname)) return next();
        const loopback = /^(127\.0\.0\.1|localhost):5178$/.test(request.headers.host || "");
        const origin = "http://" + request.headers.host;
        const localMedia = path.pathname === "/audio" && request.method === "GET"
          && request.headers["sec-fetch-site"] === "same-origin";
        const localApi = request.method === "POST" && request.headers.origin === origin
          && request.headers["x-aster-preview"] === "folders-v1";
        if (!loopback || (!localMedia && !localApi)) { response.statusCode = 403; response.end(); return; }
        response.setHeader("Cache-Control", "no-store");
        response.setHeader("Cross-Origin-Resource-Policy", "same-origin");
        void handle().catch(() => { response.statusCode = 400; response.end(); });

        async function handle() {
          const root = await workspace;
          if (localMedia) {
            const file = scannedAudio.get(path.searchParams.get("key") || "");
            if (!file) { response.statusCode = 404; response.end(); return; }
            const audio = await exactPath(root, file);
            const size = (await fs.stat(audio)).size;
            const range = request.headers.range ? audioRange(request.headers.range, size) : null;
            response.setHeader("Accept-Ranges", "bytes");
            if (request.headers.range && !range) {
              response.statusCode = 416;
              response.setHeader("Content-Range", `bytes */${size}`);
              response.end();
              return;
            }
            response.setHeader("Content-Type", audioTypes[extname(audio).toLowerCase()]);
            response.setHeader("Content-Length", range ? range.end - range.start + 1 : size);
            if (range) {
              response.statusCode = 206;
              response.setHeader("Content-Range", `bytes ${range.start}-${range.end}/${size}`);
            }
            const stream = createReadStream(audio, range ?? undefined);
            response.once("close", () => stream.destroy());
            stream.once("error", () => response.destroy());
            stream.pipe(response);
            return;
          }
          const body = await objectBody(request);
          const folder = body.folder == null && path.pathname === "/folders" ? root : await exactPath(root, body.folder);
          if (!(await fs.stat(folder)).isDirectory()) throw new Error("Location unavailable");
          if (path.pathname === "/folders") {
            const entries = (await fs.readdir(folder, { withFileTypes: true }))
              .filter((entry) => !entry.isSymbolicLink() && !entry.name.startsWith(".") && (
                entry.isDirectory() || (body.images === true && entry.isFile() && imageExtensions.has(extname(entry.name).toLowerCase()))
              ))
              .sort((a, b) => Number(b.isDirectory()) - Number(a.isDirectory()) || a.name.localeCompare(b.name)).slice(0, 500)
              .map((entry) => ({ name: entry.name, path: join(folder, entry.name), kind: entry.isDirectory() ? "dir" : "image" }));
            reply(response, { path: folder, parent: folder === root ? null : dirname(folder), entries });
          } else if (path.pathname === "/games") {
            const result = await walk(folder, "games");
            reply(response, { truncated: result.truncated, candidates: result.found.map((file) => ({
              path: file, name: basename(file, extname(file)).replace(/-Win64-Shipping$/i, "").replaceAll("_", " "),
              recommended: true,
            })) });
          } else {
            const result = await walk(folder, "music");
            reply(response, result.found.map((file) => {
              const key = Buffer.from(file).toString("base64url");
              scannedAudio.set(key, file);
              if (scannedAudio.size > 2000) {
                const oldest = scannedAudio.keys().next().value;
                if (oldest) scannedAudio.delete(oldest);
              }
              const label = basename(file, extname(file));
              const line = label.indexOf(" - ");
              return { path: "/__aster_preview/audio?key=" + key,
                title: line > 0 ? label.slice(line + 3) : label, artist: line > 0 ? label.slice(0, line) : "" };
            }));
          }
        }
      });
    },
  };
}

function reply(response: ServerResponse, payload: unknown) {
  response.setHeader("Content-Type", "application/json; charset=utf-8");
  response.end(JSON.stringify(payload));
}
