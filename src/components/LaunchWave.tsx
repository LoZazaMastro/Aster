import { useLayoutEffect, useRef } from "react";

// Read the mark once while it travels. Its transform and the backdrop never
// enter this buffer. Only the alpha and the original aspect ratio are kept.
function readMark(logo: HTMLImageElement, inset: string) {
  try {
    // Img can trim transparent padding via the percentage inset from logoViewBox.
    const crop = inset.match(/[\d.]+%/g)?.map(parseFloat) ?? [];
    const [top = 0, right = top, bottom = top, left = right] = crop;
    const sw = logo.naturalWidth * (100 - left - right) / 100;
    const sh = logo.naturalHeight * (100 - top - bottom) / 100;
    if (sw <= 0 || sh <= 0) return;
    const mask = document.createElement("canvas");
    const ratio = Math.min(256 / sw, 144 / sh);
    const width = mask.width = Math.max(1, Math.round(sw * ratio));
    const height = mask.height = Math.max(1, Math.round(sh * ratio));
    const ctx = mask.getContext("2d", { willReadFrequently: true });
    if (!ctx) return;
    ctx.drawImage(logo, logo.naturalWidth * left / 100, logo.naturalHeight * top / 100, sw, sh, 0, 0, width, height);
    const pixels = ctx.getImageData(0, 0, width, height).data;
    const alpha = new Uint8Array(width * height);
    for (let i = 0; i < alpha.length; i++) alpha[i] = pixels[4 * i + 3];
    return { alpha, width, height, aspect: sw / sh };
  } catch {
    // A cross-origin image can still be displayed. Never fetch it again for an effect.
  }
}

const prepared = new WeakMap<HTMLImageElement, { src: string; inset: string; mark: ReturnType<typeof readMark> }>();

export function prepareLaunchWave(logo: HTMLImageElement) {
  const idle = window.requestIdleCallback(() => {
    if (!logo.isConnected || !logo.complete || !logo.naturalWidth || matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    const inset = logo.style.getPropertyValue("object-view-box");
    prepared.set(logo, { src: logo.currentSrc, inset, mark: readMark(logo, inset) });
  }, { timeout: 320 });
  return () => window.cancelIdleCallback(idle);
}

// Use the final position, even if the image moved or was resized in flight.
function silhouette(logo: HTMLImageElement, scene: DOMRect, width: number, height: number) {
  const box = logo.getBoundingClientRect();
  if (!box.width || !box.height) return;
  const x = (box.left - scene.left) * width / scene.width;
  const y = (box.top - scene.top) * height / scene.height;
  const w = box.width * width / scene.width, h = box.height * height / scene.height;
  const cached = prepared.get(logo);
  prepared.delete(logo);
  const inset = logo.style.getPropertyValue("object-view-box");
  const mark = cached && cached.src === logo.currentSrc && cached.inset === inset ? cached.mark : readMark(logo, inset);
  const distance = new Float32Array(width * height);
  let readable = false;
  if (mark) {
    const mh = Math.min(h, w / mark.aspect), mw = mh * mark.aspect;
    distance.fill(1e6);
    for (let j = 0; j < mark.height; j++) {
      const iy = Math.floor(y + (h - mh) / 2 + (j + .5) * mh / mark.height);
      if (iy < 0 || iy >= height) continue;
      for (let i = 0; i < mark.width; i++) {
        if (mark.alpha[j * mark.width + i] <= 100) continue;
        const ix = Math.floor(x + (w - mw) / 2 + (i + .5) * mw / mark.width);
        if (ix < 0 || ix >= width) continue;
        distance[iy * width + ix] = 0;
        readable = true;
      }
    }
  }
  if (readable) {
    // Exact Euclidean distance to the nearest opaque pixel. Two 1D passes
    // through the lower envelope of parabolas keep preparation linear.
    const length = Math.max(width, height);
    const sites = new Int32Array(length), edges = new Float64Array(length + 1), row = new Float32Array(length);
    function transform(start: number, stride: number, n: number) {
      let k = 0;
      sites[0] = 0;
      edges[0] = -Infinity;
      edges[1] = Infinity;
      row[0] = distance[start];
      for (let q = 1; q < n; q++) {
        row[q] = distance[start + q * stride];
        let edge;
        for (;;) {
          const r = sites[k];
          edge = (row[q] - row[r] + q * q - r * r) / (2 * (q - r));
          if (edge > edges[k]) break;
          k--;
        }
        sites[++k] = q;
        edges[k] = edge;
        edges[k + 1] = Infinity;
      }
      k = 0;
      for (let q = 0; q < n; q++) {
        while (edges[k + 1] < q) k++;
        const r = sites[k];
        distance[start + stride * q] = (q - r) * (q - r) + row[r];
      }
    }
    for (let j = 0; j < height; j++) transform(j * width, 1, width);
    for (let i = 0; i < width; i++) transform(i, width, height);
    for (let i = 0; i < distance.length; i++) distance[i] = Math.sqrt(distance[i]);
  } else {
    // Unreadable or empty mark. Follow the long axis of its box at reduced strength.
    const dx = Math.max(0, w - h) * .4, dy = Math.max(0, h - w) * .4;
    for (let j = 0; j < height; j++) {
      for (let i = 0; i < width; i++) {
        distance[j * width + i] = Math.hypot(Math.max(0, Math.abs(i - x - w / 2) - dx),
          Math.max(0, Math.abs(j - y - h / 2) - dy));
      }
    }
  }
  // Smooth distances, not alpha, so detached lettering travels as a single wave.
  const radius = Math.max(2, Math.ceil(Math.min(w * .067, h * .46)));
  const temp = new Float32Array(distance.length);
  function soften(input: Float32Array, output: Float32Array, across: number, down: number) {
    for (let j = 0; j < down; j++) {
      const start = j * across;
      let sum = 0;
      for (let i = -radius; i <= radius; i++) sum += input[start + Math.min(across - 1, Math.max(0, i))];
      for (let i = 0; i < across; i++) {
        output[i * down + j] = sum / (2 * radius + 1);
        sum += input[start + Math.min(across - 1, i + radius + 1)] - input[start + Math.max(0, i - radius)];
      }
    }
  }
  for (let pass = 0; pass < 3; pass++) {
    soften(distance, temp, width, height);
    soften(temp, distance, height, width);
  }
  const index = new Uint16Array(distance.length);
  for (let i = 0; i < distance.length; i++) {
    index[i] = Math.min(1535, Math.max(0, distance[i] - .33 * radius) * 1024 / height);
  }
  return { index, strength: readable ? 1 : .48 };
}

function smooth(t: number) {
  const f = Math.max(0, Math.min(1, t));
  return f * f * (3 - 2 * f);
}

export function LaunchWave({ logo, durationMs = 1010 }: { logo: HTMLImageElement; durationMs?: number }) {
  const surface = useRef<HTMLCanvasElement>(null);
  useLayoutEffect(() => {
    const canvas = surface.current;
    if (!canvas || durationMs <= 0 || matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    const scene = canvas.getBoundingClientRect();
    if (!scene.width || !scene.height) return;
    const start = performance.now();
    const scale = Math.min(320 / scene.width, 144 / scene.height);
    const width = Math.max(1, Math.round(scene.width * scale)), height = Math.max(1, Math.round(scene.height * scale));
    const field = silhouette(logo, scene, width, height);
    const ctx = canvas.getContext("2d");
    if (!field || !ctx) return;
    canvas.width = width;
    canvas.height = height;
    const frame = ctx.createImageData(width, height);
    const rgba = new Uint32Array(frame.data.buffer);
    const colors = new Uint8ClampedArray(1536 * 4), palette = new Uint32Array(colors.buffer);
    let raf = 0;
    const draw = (now: number) => {
      const t = Math.max(0, (now - start) / durationMs);
      if (t >= .87) {
        canvas.width = canvas.height = 0;
        return;
      }
      // One soft crest and its shaded trailing edge. Only the palette moves.
      const radius = .9 * (1 - (1 - t) ** 1.45);
      const span = .048 + .082 * t;
      const opacity = smooth(t / .105) * (1 - smooth((t - .12) / .75)) * field.strength;
      for (let i = 0; i < palette.length; i++) {
        const d = i / 1024 - radius;
        const light = 35 * Math.exp(-((d / span) ** 2)) - 21 * Math.exp(-(((d + .084) / (span * 1.39)) ** 2));
        colors[4 * i] = light > 0 ? 255 : 0;
        colors[4 * i + 1] = light > 0 ? 246 : 0;
        colors[4 * i + 2] = light > 0 ? 243 : 0;
        colors[4 * i + 3] = Math.abs(light) * opacity;
      }
      for (let i = 0; i < rgba.length; i++) rgba[i] = palette[field.index[i]];
      ctx.putImageData(frame, 0, 0);
      raf = requestAnimationFrame(draw);
    };
    raf = requestAnimationFrame(draw);
    return () => {
      cancelAnimationFrame(raf);
      canvas.width = canvas.height = 0;
    };
  }, [logo, durationMs]);
  return <canvas aria-hidden="true" ref={surface} className="launch-wave"
    style={{ position: "absolute", inset: 0, width: "100%", height: "100%", pointerEvents: "none", zIndex: 1 }} />;
}
