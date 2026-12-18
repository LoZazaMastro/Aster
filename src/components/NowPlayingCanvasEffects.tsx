// Adapted from Now Playing 2.5.2 by LoZazaMastro (MIT). See src-tauri/resources/Now-Playing-LICENSE.txt.
// Flower and Circle formula attribution: src-tauri/resources/Audible-Visuals-LICENSE.txt.
import { useEffect, useRef } from "react";
import { readVisualLevels, visualResponse, type VisualLevels } from "./nowPlayingVisualInput";

const clamp = (value: number, min: number, max: number) => Math.max(min, Math.min(max, value));

export function OceanLayer({ playing, readLevels }: { playing: boolean; readLevels?: () => VisualLevels }) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const input = useRef({ playing, readLevels });
  input.current = { playing, readLevels };

  useEffect(() => {
    if (typeof window === "undefined") return;

    const canvasElement = canvasRef.current;
    const canvasContext = canvasElement?.getContext("2d", { alpha: false });
    if (!canvasElement || !canvasContext) return;

    const canvas = canvasElement;
    const context = canvasContext;

    let animationFrame = 0;
    let lastTime = performance.now();
    let elapsed = 0;
    let wave = 0;
    let width = 0;
    let height = 0;
    let pixelRatio = 0;
    let resizePending = true;
    const lineCount = 40;
    const offset = Math.PI * 3.5;
    let bass = 0;
    const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)");

    const requestResize = () => { resizePending = true; };
    function resizeCanvas() {
      resizePending = false;
      const rect = canvas.getBoundingClientRect();
      const dpr = Math.min(2, window.devicePixelRatio || 1);
      const nextWidth = Math.max(1, Math.floor(rect.width));
      const nextHeight = Math.max(1, Math.floor(rect.height));
      if (width === nextWidth && height === nextHeight && pixelRatio === dpr) return;
      width = nextWidth;
      height = nextHeight;
      pixelRatio = dpr;
      canvas.width = Math.max(1, Math.floor(width * dpr));
      canvas.height = Math.max(1, Math.floor(height * dpr));
      context.setTransform(dpr, 0, 0, dpr, 0, 0);
      context.imageSmoothingEnabled = false;
    }

    function drawLine(position: number) {
      const halfWidth = width / 2;
      const halfHeight = height / 2;
      const minWidth = halfWidth * 0.25;
      const lineWidth = minWidth + halfWidth * 0.75 * position;
      const lineHeight = Math.cos(wave + position * offset) * 4;
      const range = halfHeight * 0.9;
      const x = (width - minWidth) * (1 - position);
      const y =
        Math.sin(wave + position * offset) *
          (range / 2 + (range / 2) * position) +
        halfHeight;

      context.globalAlpha = 0.3 + 0.65 * (1 - position);
      context.fillRect(x, y, lineWidth, lineHeight);
    }

    function render(time: number) {
      if (document.hidden) { animationFrame = window.requestAnimationFrame(render); return; }
      if (resizePending) resizeCanvas();
      const frameSeconds = Math.min(.048, Math.max(0, (time - lastTime) / 1000));
      const delta = reducedMotion.matches ? 0 : frameSeconds;
      lastTime = time;
      elapsed += delta;
      const levels = readVisualLevels(input.current, reducedMotion.matches);
      bass += (levels.bass - bass) * visualResponse(.18, frameSeconds);
      wave += delta * (1.02 + bass * 2.15);

      const hue = (11 + elapsed * 5) % 360;
      const color = `hsl(${hue}, 100%, 63%)`;

      context.globalAlpha = 1;
      context.globalCompositeOperation = "source-over";
      context.clearRect(0, 0, width, height);
      context.save();
      context.shadowBlur = 10;
      context.shadowColor = color;
      context.fillStyle = color;

      for (let index = 0; index < lineCount; index += 1) {
        drawLine(index / lineCount);
      }

      context.restore();
      animationFrame = window.requestAnimationFrame(render);
    }

    animationFrame = window.requestAnimationFrame(render);
    window.addEventListener("resize", requestResize);
    const observer = new ResizeObserver(requestResize);
    observer.observe(canvas);

    return () => {
      window.cancelAnimationFrame(animationFrame);
      window.removeEventListener("resize", requestResize);
      observer.disconnect();
    };
  }, []);

  return (
    <canvas ref={canvasRef} className="np-original-ocean" />
  );
}

type CoverPaletteColor = { red: number; green: number; blue: number };

function coverPaletteCss(color: CoverPaletteColor, alpha = 1) {
  return `rgba(${color.red},${color.green},${color.blue},${alpha})`;
}

function fallbackCoverPalette(accent: string): CoverPaletteColor[] {
  const value = accent.replace("#", "");
  const parsed = value.length === 6 ? Number.parseInt(value, 16) : 0xffcf12;
  const base = { red: (parsed >> 16) & 255, green: (parsed >> 8) & 255, blue: parsed & 255 };
  const lift = (channel: number, amount: number) => Math.round(channel + (255 - channel) * amount);
  return [
    base,
    { red: lift(base.red, .34), green: lift(base.green, .34), blue: lift(base.blue, .34) },
    { red: lift(base.red, .62), green: lift(base.green, .62), blue: lift(base.blue, .62) },
  ];
}

function extractCoverPalette(url: string, fallback: CoverPaletteColor[]): Promise<CoverPaletteColor[]> {
  if (!url.trim()) return Promise.resolve(fallback);
  return new Promise((resolve) => {
    const image = new Image();
    image.crossOrigin = "anonymous";
    image.onload = () => {
      try {
        const sample = document.createElement("canvas");
        sample.width = 40;
        sample.height = 40;
        const context = sample.getContext("2d", { willReadFrequently: true });
        if (!context) return resolve(fallback);
        context.drawImage(image, 0, 0, sample.width, sample.height);
        const pixels = context.getImageData(0, 0, sample.width, sample.height).data;
        const candidates: { color: CoverPaletteColor; score: number }[] = [];
        for (let index = 0; index < pixels.length; index += 16) {
          if (pixels[index + 3] < 180) continue;
          const red = pixels[index];
          const green = pixels[index + 1];
          const blue = pixels[index + 2];
          const maximum = Math.max(red, green, blue);
          const minimum = Math.min(red, green, blue);
          const chroma = maximum - minimum;
          const luminance = (red * .2126 + green * .7152 + blue * .0722) / 255;
          if (maximum < 34 || minimum > 238 || chroma < 24) continue;
          candidates.push({ color: { red, green, blue }, score: chroma * (1 - Math.abs(luminance - .58) * .72) });
        }
        candidates.sort((left, right) => right.score - left.score);
        const palette: CoverPaletteColor[] = [];
        for (const candidate of candidates) {
          const distinct = palette.every((color) => Math.hypot(
            color.red - candidate.color.red,
            color.green - candidate.color.green,
            color.blue - candidate.color.blue,
          ) > 76);
          if (distinct) palette.push(candidate.color);
          if (palette.length === 3) break;
        }
        resolve(palette.length >= 2 ? palette : fallback);
      } catch {
        resolve(fallback);
      }
    };
    image.onerror = () => resolve(fallback);
    image.src = url;
  });
}

export function ParticleVisualizerLayer(props: {
  mode: "flower" | "circle";
  coverUrl?: string;
  tint: string;
  playing: boolean;
  readLevels?: () => VisualLevels;
}) {
  const { mode, coverUrl, playing, tint, readLevels } = props;
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const paletteRef = useRef<CoverPaletteColor[]>(fallbackCoverPalette(tint));
  const input = useRef({ playing, readLevels });
  input.current = { playing, readLevels };

  useEffect(() => {
    let cancelled = false;
    const fallback = fallbackCoverPalette(tint);
    void extractCoverPalette(String(coverUrl || ""), fallback).then((palette) => {
      if (!cancelled) paletteRef.current = palette;
    });
    return () => { cancelled = true; };
  }, [coverUrl, tint]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const context = canvas.getContext("2d", { alpha: false });
    if (!context) return;
    let width = 1;
    let height = 1;
    let frame = 0;
    let start = performance.now();
    let last = start;
    const count = 560;
    let smoothedEnergy = 0;
    let smoothedBass = 0;
    let smoothedMid = 0;
    let smoothedTreble = 0;

    const resize = () => {
      const ratio = Math.min(1.35, window.devicePixelRatio || 1);
      const host = canvas.parentElement;
      const fullscreenRoot = canvas.closest<HTMLElement>(".np-stage");
      const hostRect = host?.getBoundingClientRect();
      const rootRect = fullscreenRoot?.getBoundingClientRect();
      width = Math.max(1, Math.round(Math.max(
        Number(hostRect?.width || 0),
        Number(rootRect?.width || 0),
        Number(document.documentElement.clientWidth || 0),
        Number(window.innerWidth || 0),
      ) || 1920));
      height = Math.max(1, Math.round(Math.max(
        Number(hostRect?.height || 0),
        Number(rootRect?.height || 0),
        Number(document.documentElement.clientHeight || 0),
        Number(window.innerHeight || 0),
      ) || 1080));
      canvas.width = Math.round(width * ratio);
      canvas.height = Math.round(height * ratio);
      canvas.style.width = "100%";
      canvas.style.height = "100%";
      context.setTransform(ratio, 0, 0, ratio, 0, 0);
    };

    const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)");
    const render = (now: number) => {
      if (document.hidden) { frame = window.requestAnimationFrame(render); return; }
      const time = reducedMotion.matches ? 0 : Math.max(0, (now - start) / 1000);
      const delta = Math.min(.05, Math.max(0, (now - last) / 1000));
      last = now;
      context.fillStyle = "#000";
      context.fillRect(0, 0, width, height);
      const scale = Math.min(width, height) / 116;
      const centerX = width * .5;
      const centerY = height * .5;
      const measured = readVisualLevels(input.current, reducedMotion.matches);
      const targetEnergy = clamp(measured.energy, 0, 1);
      const response = visualResponse(targetEnergy > smoothedEnergy ? .28 : .075, delta);
      smoothedEnergy += (targetEnergy - smoothedEnergy) * response;
      smoothedBass += (clamp(measured.bass, 0, 1) - smoothedBass) * response;
      smoothedMid += (clamp(measured.mid, 0, 1) - smoothedMid) * response;
      smoothedTreble += (clamp(measured.treble, 0, 1) - smoothedTreble) * response;
      const palette = paletteRef.current;
      const background = context.createRadialGradient(centerX, centerY, 0, centerX, centerY, Math.max(width, height) * .62);
      background.addColorStop(0, coverPaletteCss(palette[0], .1 + smoothedEnergy * .14));
      background.addColorStop(.5, coverPaletteCss(palette[1] || palette[0], .035 + smoothedEnergy * .06));
      background.addColorStop(1, "rgba(0,0,0,0)");
      context.fillStyle = background;
      context.fillRect(0, 0, width, height);
      context.globalCompositeOperation = "lighter";

      for (let index = 1; index <= count; index += 1) {
        const phase = index / count;
        let x = 0;
        let y = 0;
        if (mode === "flower") {
          const step = .0286 + Math.sin(time * .16) * .0016;
          const angle = step * index;
          const centerRadius = 23 + smoothedBass * 10;
          const petalRadius = 14 + smoothedMid * 14;
          x = centerRadius * Math.cos(angle) + Math.sin(index / step) * petalRadius;
          y = centerRadius * Math.sin(angle) + Math.cos(index / step) * petalRadius;
        } else {
          const angle = index * .115 + time * (.12 + smoothedTreble * .18);
          const radius = 39 + smoothedBass * 12 + Math.sin(index * .13 + time * 1.35) * (6 + smoothedMid * 13);
          x = Math.sin(angle) * radius;
          y = Math.cos(angle) * radius;
        }

        const rotation = time * (.045 + smoothedTreble * .08);
        const rotatedX = x * Math.cos(rotation) - y * Math.sin(rotation);
        const rotatedY = x * Math.sin(rotation) + y * Math.cos(rotation);
        const depth = Math.sin(index * .19 + time * (1.7 + smoothedTreble * 2.2));
        const pointSize = Math.max(.55, .9 + depth * .38 + phase * .32 + smoothedEnergy * 1.35);
        context.globalAlpha = Math.max(.12, .3 + depth * .18 + smoothedEnergy * .34);
        context.fillStyle = coverPaletteCss(palette[index % palette.length]);
        context.beginPath();
        context.arc(centerX + rotatedX * scale, centerY + rotatedY * scale, pointSize, 0, Math.PI * 2);
        context.fill();
      }
      context.globalAlpha = 1;
      context.globalCompositeOperation = "source-over";
      frame = window.requestAnimationFrame(render);
    };

    resize();
    window.addEventListener("resize", resize);
    const observer = typeof ResizeObserver !== "undefined" ? new ResizeObserver(resize) : null;
    if (observer && canvas.parentElement) observer.observe(canvas.parentElement);
    frame = window.requestAnimationFrame(render);
    return () => {
      window.cancelAnimationFrame(frame);
      window.removeEventListener("resize", resize);
      observer?.disconnect();
      start = 0;
    };
  }, [mode]);

  return <canvas ref={canvasRef} className="np-effect-canvas" />;
}

