import { isTauri } from "./api";
import { getAccentedAsterLogo } from "./asterLogo";

let latest = 0;
let pendingWindow = Promise.resolve();
let iconUrl = "";

async function setNativeIcon(url: string, revision: number) {
  const { invoke } = await import("@tauri-apps/api/core");
  const source = new Image();
  source.src = url;
  await source.decode();
  if (revision !== latest) return;

  const canvas = document.createElement("canvas");
  canvas.width = 64;
  canvas.height = 64;
  const context = canvas.getContext("2d");
  if (!context) return;
  const scale = Math.min(canvas.width / source.naturalWidth, canvas.height / source.naturalHeight);
  const width = source.naturalWidth * scale;
  const height = source.naturalHeight * scale;
  context.drawImage(source, (canvas.width - width) / 2, (canvas.height - height) / 2, width, height);
  const { data } = context.getImageData(0, 0, canvas.width, canvas.height);
  await invoke("set_aster_window_icon", new Uint8Array(data));
}

let settle = 0;
/** The taskbar's icon follows the accent once it stays put: drawing it for every game passed over cost frames. */
export function updateRuntimeIcon(accent: string) {
  window.clearTimeout(settle);
  settle = window.setTimeout(() => drawRuntimeIcon(accent), latest ? 1200 : 0);
}

function drawRuntimeIcon(accent: string) {
  const revision = ++latest;
  void getAccentedAsterLogo(accent).then((url) => {
    if (revision !== latest) return;
    let favicon = document.querySelector<HTMLLinkElement>('link[rel~="icon"]');
    if (!favicon) {
      favicon = document.createElement("link");
      favicon.rel = "icon";
      favicon.type = "image/png";
      document.head.append(favicon);
    }
    favicon.href = url;
    if (isTauri && url !== iconUrl) {
      pendingWindow = pendingWindow.then(async () => {
        if (revision !== latest) return;
        await setNativeIcon(url, revision);
        if (revision === latest) iconUrl = url;
      }).catch(() => {});
    }
  }).catch(() => {});
}
