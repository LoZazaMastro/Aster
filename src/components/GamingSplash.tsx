import { PanelSection } from "./PanelSection";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { requestShellPowerAction, useModeTransition } from "../shellPower";
import { isTauri, toSrc } from "../api";
import { useGridColumns, useScrollFocus } from "../hooks";
import asterLogo from "../aster-logo.png";
import { AccentedAsterLogo } from "./AccentedAsterLogo";
import { AsterEye } from "./AsterEye";
import { EyeDirector, type EyePose } from "./asterScenes";
import { StartScene } from "./asterScenes/StartScene";
import { DEFAULT_ACCENT } from "../aster";
import { errorText, language, t } from "../i18n";
import { Layer, useInput } from "../input";
import { toast, useStore } from "../store";
import { FolderPicker } from "./FolderPicker";
import { SetupScroll } from "./SetupScroll";
import { useHints } from "./Hints";
import "./gaming-splash.css";

const presets = [
  ["aster", "Aster", 1.2], ["asus", "ASUS", 1], ["lenovo", "Lenovo", 1], ["msi", "MSI", 1.2],
  ["playhub", "Playhub", 1.2], ["playstation", "PlayStation", 1.5], ["rog", "ROG", 1.5], ["steam-deck", "Steam Deck", 1.5],
  ["steamos", "SteamOS", 1.2], ["xbox", "XBOX", 2], ["custom", "Custom", 1],
] as const;
export type GamingSplashLogo = typeof presets[number][0];
export type GamingSplashSettings = {
  enabled?: boolean;
  logo?: GamingSplashLogo;
  customLogo?: string;
  animationEnabled?: boolean;
  dotsColor?: string;
  opacity?: number;
};

declare module "../types" {
  interface AsterSettings { gamingSplash?: GamingSplashSettings }
}

const files = import.meta.glob("../assets/gaming-splash/*.png", { eager: true, query: "?url", import: "default" }) as Record<string, string>;
const splashText: Record<string, string[]> = {
  "Switching to Gaming Mode": ["Passaggio a Gaming Mode", "Passage en Gaming Mode", "Wechsel in Gaming Mode", "Cambiando a Gaming Mode", "Переход в Gaming Mode"],
  "Switching to Desktop Mode": ["Passaggio a Desktop Mode", "Passage en Desktop Mode", "Wechsel in den Desktop Mode", "Cambiando a Desktop Mode", "Переход в Desktop Mode"],
  "Gaming Mode startup": ["Avvio Gaming Mode", "Démarrage de Gaming Mode", "Gaming Mode starten", "Inicio de Gaming Mode", "Запуск Gaming Mode"],
  "Startup screen": ["Schermata all’avvio", "Écran au démarrage", "Startbildschirm", "Pantalla al iniciar", "Экран при запуске"],
  "Startup logo": ["Logo di avvio", "Logo de démarrage", "Startlogo", "Logotipo de inicio", "Логотип запуска"],
  "Show the startup screen": ["Mostra schermata di avvio", "Afficher l’écran de démarrage", "Startbildschirm anzeigen", "Mostrar pantalla de inicio", "Показывать экран запуска"],
  "Show background animation": ["Mostra animazione di sfondo", "Afficher l’animation d’arrière-plan", "Hintergrundanimation anzeigen", "Mostrar animación de fondo", "Показывать фоновую анимацию"],
  "Animation color": ["Colore dell’animazione", "Couleur de l’animation", "Animationsfarbe", "Color de la animación", "Цвет анимации"],
  "Animate dots": ["Animazione dei punti", "Animer les points", "Punkte animieren", "Animación de puntos", "Анимация точек"],
  "Dot preview": ["Anteprima dei punti", "Aperçu des points", "Punktvorschau", "Vista previa de puntos", "Предпросмотр точек"],
  "Dot color": ["Colore dei punti", "Couleur des points", "Punktfarbe", "Color de los puntos", "Цвет точек"],
  "Dot opacity": ["Intensità dei punti", "Intensité des points", "Punktintensität", "Intensidad de los puntos", "Яркость точек"],
  "Custom": ["Personalizzato", "Personnalisé", "Benutzerdefiniert", "Personalizado", "Пользовательский"],
  "Change logo": ["Cambia logo", "Changer de logo", "Logo ändern", "Cambiar logotipo", "Изменить логотип"],
  "Play startup animation": ["Riproduci animazione", "Lire l’animation", "Animation abspielen", "Reproducir animación", "Воспроизвести анимацию"],
  "Preview startup animation": ["Anteprima animazione di avvio", "Aperçu de l’animation de démarrage", "Vorschau der Startanimation", "Vista previa de la animación de inicio", "Предпросмотр анимации запуска"],
  "Preview startup": ["Anteprima di avvio", "Aperçu du démarrage", "Startvorschau", "Vista previa de inicio", "Предпросмотр запуска"],
  "Custom logo": ["Logo personalizzato", "Logo personnalisé", "Eigenes Logo", "Logotipo personalizado", "Свой логотип"],
  "Warm gold": ["Oro Aster", "Or Aster", "Aster-Gold", "Oro Aster", "Золото Aster"],
  "Blue": ["Blu", "Bleu", "Blau", "Azul", "Синий"],
  "Green": ["Verde", "Vert", "Grün", "Verde", "Зелёный"],
  "Red": ["Rosso", "Rouge", "Rot", "Rojo", "Красный"],
  "Purple": ["Viola", "Violet", "Violett", "Morado", "Фиолетовый"],
  "White": ["Bianco", "Blanc", "Weiß", "Blanco", "Белый"],
};
const indexes: Record<string, number | undefined> = { it: 0, fr: 1, de: 2, es: 3, ru: 4 };
const text = (name: string) => splashText[name]?.[indexes[language()] ?? -1] ?? t(name);
export const gamingSplashText = text;
const defaultDots = "#FFCF12";
const colors = [["Warm gold", defaultDots], ["Blue", "#449AFF"], ["Green", "#38C477"],
  ["Red", "#F04C52"], ["Purple", "#A684F5"], ["White", "#FFFFFF"]] as const;

function normalizeColor(color: string | undefined) {
  const value = color?.trim().toUpperCase();
  if (!value || !/^#?[0-9A-F]{6}$/.test(value)) return null;
  return value.startsWith("#") ? value : "#" + value;
}

function logoPath(logo: GamingSplashLogo, customLogo?: string) {
  if (logo === "custom") return customLogo ? toSrc(customLogo) : asterLogo;
  return files[`../assets/gaming-splash/${logo}.png`] ?? asterLogo;
}

function SplashDots({ color, opacity, animateDots = true }: { color: string; opacity: number; animateDots?: boolean }) {
  const ref = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    const canvas = ref.current;
    const context = canvas?.getContext("2d", { alpha: true });
    if (!canvas || !context) return;

    const reduced = matchMedia("(prefers-reduced-motion: reduce)");
    let width = 0;
    let height = 0;
    let frame = 0;
    let lastPaint = 0;
    const started = performance.now();
    const pitch = 24;
    const orbit = Math.PI * 2;
    const draw = (now: number) => {
      if (!width || !height) return;
      const seconds = (now - started) / 500;
      const angle = seconds * orbit / 20;
      const breath = .5 - .5 * Math.cos(seconds * orbit / 7);
      const centerX = width * (.5 + .27 * Math.cos(angle));
      const centerY = height * (.5 + .28 * Math.sin(angle));
      const spread = .9 + .22 * breath;
      context.clearRect(0, 0, width, height);
      context.lineWidth = 1.1;
      context.strokeStyle = color;
      for (let y = pitch / 2; y < height; y += pitch) {
        const dy = (y - centerY) / (height * .55 * spread);
        for (let x = pitch / 2; x < width; x += pitch) {
          const dx = (x - centerX) / (width * .36 * spread);
          const strength = Math.exp(-3 * (dx * dx + dy * dy)) * (.72 + .28 * breath);
          const radius = .65 + strength * (pitch * .43 - .65);
          context.globalAlpha = (8 + Math.floor(strength * 127) * 1.75) / 255;
          context.beginPath();
          context.arc(x, y, radius, 0, orbit);
          context.stroke();
        }
      }
      context.globalAlpha = 1;
    };
    const resize = () => {
      const rect = canvas.getBoundingClientRect();
      const ratio = Math.min(1.5, window.devicePixelRatio || 1);
      width = rect.width;
      height = rect.height;
      canvas.width = Math.max(1, Math.round(width * ratio));
      canvas.height = Math.max(1, Math.round(height * ratio));
      context.setTransform(ratio, 0, 0, ratio, 0, 0);
      draw(animateDots && !reduced.matches ? performance.now() : started);
    };
    const animate = (now: number) => {
      if (now - lastPaint >= 28 && !document.hidden) {
        draw(now);
        lastPaint = now;
      }
      frame = requestAnimationFrame(animate);
    };
    const syncMotion = () => {
      cancelAnimationFrame(frame);
      if (reduced.matches || !animateDots) draw(started);
      else frame = requestAnimationFrame(animate);
    };
    const observer = new ResizeObserver(resize);
    observer.observe(canvas);
    resize();
    syncMotion();
    reduced.addEventListener("change", syncMotion);
    return () => {
      cancelAnimationFrame(frame);
      observer.disconnect();
      reduced.removeEventListener("change", syncMotion);
    };
  }, [color, animateDots]);
  return <canvas ref={ref} className="gaming-splash-dots" style={{ opacity }} aria-hidden="true" />;
}

const displayOpacity = (setting: number | undefined) =>
  typeof setting === "number" && Number.isFinite(setting) ? Math.max(0, Math.min(100, setting)) : 50;

export function startupSplashValues(settings?: GamingSplashSettings) {
  const [logo, name] = presets.find(([key]) => key === settings?.logo) ?? presets[0];
  const currentColor = normalizeColor(settings?.dotsColor) ?? defaultDots;
  const options = colors.map(([key, value]) => [value, <SplashSwatch key={value} color={value}>{text(key)}</SplashSwatch>] as const);
  const palette = options.some(([value]) => value === currentColor) ? options :
    [...options, [currentColor, <SplashSwatch key={currentColor} color={currentColor}>{currentColor}</SplashSwatch>] as const];
  return {
    logoName: text(logo === "custom" ? "Custom logo" : name),
    opacity: Math.round(displayOpacity(settings?.opacity)),
    selectedColor: currentColor,
    options: palette,
  };
}

function SplashSwatch({ color, children }: { color: string; children: ReactNode }) {
  return <span className="gaming-splash-swatch"><i style={{ backgroundColor: color }} aria-hidden="true" />{children}</span>;
}

export function GamingSplashDotsSample({ settings }: { settings?: GamingSplashSettings }) {
  return <div className="gaming-splash-dot-sample" role="img" aria-label={text("Dot preview")}>
    <SplashDots color={normalizeColor(settings?.dotsColor) ?? defaultDots}
      opacity={displayOpacity(settings?.opacity) / 100} animateDots={settings?.animationEnabled !== false} />
  </div>;
}

export function ModeTransition() {
  const target = useModeTransition((state) => state.target);
  const reduced = !!useReducedMotion();
  const [pose, setPose] = useState<EyePose>({ mood: "look" });
  useInput(() => "silent", Layer.update + 6, !!target);
  useEffect(() => {
    if (!isTauri) return;
    let disposed = false;
    const subscription = listen<boolean>("aster:request-gaming-mode", (event) => {
      if (!disposed) requestShellPowerAction(event.payload ? "fullscreen" : "desktop");
    });
    void subscription.then(() => { if (!disposed) return invoke("gaming_mode_ui_ready"); }).catch(console.error);
    return () => { disposed = true; void subscription.then((unlisten) => unlisten()).catch(console.error); };
  }, []);
  const gaming = target === "fullscreen";
  return <AnimatePresence>{target && <motion.div key={target} className="gaming-splash mode-transition" data-hide-launch-pointer={gaming || undefined}
    role="status" aria-live="polite" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
    transition={{ duration: reduced ? 0 : .22 }}>
    <div className="mode-transition-mascot" aria-hidden="true">
      <AsterEye mood={pose.mood} look={pose.look} dot={pose.dot} sounds={false} />
      <EyeDirector.Provider value={setPose}>
        <StartScene reduced={reduced} mode={gaming ? "gaming" : "desktop"} />
      </EyeDirector.Provider>
    </div>
    <p>{text(gaming ? "Switching to Gaming Mode" : "Switching to Desktop Mode")}</p>
  </motion.div>}</AnimatePresence>;
}

export function GamingSplash({ settings, onClose }: { settings?: GamingSplashSettings; onClose?: () => void }) {
  const accent = useStore((s) => s.settings?.aster?.accent) ?? DEFAULT_ACCENT;
  const visible = !!onClose || settings?.enabled !== false;
  const preset = presets.find(([key]) => key === settings?.logo) ?? presets[0];
  const [failedSource, setFailedSource] = useState("");
  const source = logoPath(preset[0], settings?.customLogo);
  const art = failedSource === source ? asterLogo : source;
  useInput((action) => {
    if (action === "b") return onClose?.();
    return "silent";
  }, Layer.update + 4, visible && !!onClose);
  useHints([["b", "Close"]], Layer.update + 4, visible && !!onClose);
  if (!visible) return null;
  const logoStyle = { "--splash-logo-scale": preset[2] } as CSSProperties;
  const opacity = displayOpacity(settings?.opacity);
  // The preview fades in and out: never a hard cut.
  return <motion.div className="gaming-splash" data-hide-launch-pointer={!onClose || undefined} role={onClose ? "dialog" : "status"} aria-modal={onClose ? true : undefined}
    aria-label={text(onClose ? "Preview startup" : "Gaming Mode startup")} data-splash-logo={preset[0]}
    initial={onClose ? { opacity: 0 } : false} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: .4, ease: [.4, 0, .2, 1] }}>
    {settings?.animationEnabled !== false && opacity > 0 &&
      <SplashDots color={normalizeColor(settings?.dotsColor) ?? defaultDots} opacity={opacity / 100} />}
    {art === asterLogo ? <div className="gaming-splash-logo gaming-splash-aster" style={logoStyle}>
      <AccentedAsterLogo accent={accent} alt="Aster" alive />
    </div> : <img className="gaming-splash-logo" src={art} alt={text(preset[1])}
      style={logoStyle} onError={() => setFailedSource(source)} />}
  </motion.div>;
}

function LogoArtwork({ logo, customLogo }: { logo: GamingSplashLogo; customLogo?: string }) {
  const accent = useStore((state) => state.settings?.aster?.accent) ?? DEFAULT_ACCENT;
  const [broken, setBroken] = useState("");
  const source = logoPath(logo, customLogo);
  if (logo === "custom" && !customLogo) {
    return <svg viewBox="0 0 36 36" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <rect x="4" y="4" width="28" height="28" rx="6" /><path d="M18 11v14m-7-7h14" />
    </svg>;
  }
  if (logo === "aster" || source === asterLogo || broken === source) return <AccentedAsterLogo accent={accent} alt="" />;
  return <img src={source} alt="" onError={() => setBroken(source)} />;
}

export function GamingSplashPreviewCard({ settings, actions }: { settings: GamingSplashSettings; actions: ReactNode }) {
  const [id, name] = presets.find(([key]) => key === settings.logo) ?? presets[0];
  const opacity = displayOpacity(settings.opacity);
  return <div className="gaming-startup-preview">
    <div className="gaming-startup-preview-art" aria-hidden="true">
      {settings.animationEnabled !== false && opacity > 0 &&
        <SplashDots color={normalizeColor(settings.dotsColor) ?? defaultDots} opacity={opacity / 100} />}
      <span className="gaming-startup-preview-logo"><LogoArtwork logo={id} customLogo={settings.customLogo} /></span>
    </div>
    <div className="gaming-startup-preview-meta">
      <span>{text("Startup screen")}</span>
      <strong>{text(id === "custom" ? "Custom logo" : name)}</strong>
      <div className="gaming-startup-preview-actions">{actions}</div>
    </div>
  </div>;
}

export const changeStartupLogoLabel = () => text("Change logo");
export const playStartupAnimationLabel = () => text("Play startup animation");

function LogoGallery({ selected, customLogo, allowCustom, picking, onPick, onClose }: {
  selected: GamingSplashLogo;
  customLogo?: string;
  allowCustom: boolean;
  picking: boolean;
  onPick: (logo: GamingSplashLogo) => void;
  onClose: () => void;
}) {
  const logos = presets.filter(([id]) => id !== "custom" || allowCustom);
  const [focused, setFocused] = useState(selected);
  const viewport = useRef<HTMLDivElement>(null);
  const grid = useRef<HTMLDivElement>(null);
  const columns = useGridColumns(grid, logos.length);
  const index = Math.max(0, logos.findIndex(([id]) => id === focused));
  useScrollFocus(viewport, logos[index][0]);
  const pick = (id: GamingSplashLogo) => {
    if (picking) return;
    setFocused(id);
    onPick(id);
  };
  useInput((action) => {
    if (action === "b") return onClose();
    if (action === "home") return false;
    if (action === "a") return pick(logos[index][0]);
    const col = index % columns;
    const next = action === "left" ? col ? index - 1 : -1
      : action === "right" ? col + 1 < columns ? index + 1 : -1
      : action === "up" ? index - columns
      : action === "down" && index - col + columns < logos.length ? Math.min(index + columns, logos.length - 1) : -1;
    if (next < 0 || next >= logos.length) return "edge";
    setFocused(logos[next][0]);
  }, Layer.modal + 2);
  useHints([["a", "Select"], ["b", "Back"]], Layer.modal + 2);
  return <PanelSection className="aster-modal gaming-logo-gallery" role="dialog" aria-modal="true" aria-label={text("Startup logo")}>
    <h1>{text("Startup logo")}</h1>
    <SetupScroll label={text("Startup logo")} className="gaming-logo-scroll" frameClassName="gaming-logo-frame" viewportRef={viewport}>
      <div className="gaming-logo-grid" ref={grid}>
        {logos.map(([id, name], position) => {
          const checked = id === selected;
          return <button type="button" key={id} data-gaming-logo={id} aria-pressed={checked} disabled={picking}
            className={`gaming-logo-tile${index === position ? " is-focused" : ""}`}
            onFocus={() => setFocused(id)} onClick={() => pick(id)}>
            <span className="gaming-logo-art"><LogoArtwork logo={id} customLogo={customLogo} /></span>
            <strong>{text(id === "custom" ? "Custom logo" : name)}</strong>
            {checked && <svg className="gaming-logo-selected" viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="m4 10 4 4 8-8" /></svg>}
          </button>;
        })}
      </div>
    </SetupScroll>
  </PanelSection>;
}

export function GamingSplashLogoPicker({ settings = {}, onChange, onClose, saveCustomLogo }: {
  settings?: GamingSplashSettings;
  onChange: (settings: GamingSplashSettings) => void;
  onClose: () => void;
  saveCustomLogo?: (path: string) => Promise<string>;
}) {
  const [choosingFile, setChoosingFile] = useState(false);
  const [picking, setPicking] = useState(false);
  const chooseCustom = async (path: string) => {
    if (!saveCustomLogo || picking) return;
    setPicking(true);
    try {
      const customLogo = await saveCustomLogo(path);
      onChange({ ...settings, logo: "custom", customLogo });
    } catch (error) { toast(errorText(error), "warn"); }
    finally { setPicking(false); }
  };
  if (choosingFile) return <FolderPicker mode="image" title={text("Custom logo")} priority={Layer.modal + 3} onDone={(path) => {
    setChoosingFile(false);
    if (path) void chooseCustom(path);
  }} />;
  return <LogoGallery selected={settings.logo ?? "aster"} customLogo={settings.customLogo}
    allowCustom={!!saveCustomLogo} picking={picking} onClose={onClose} onPick={(logo) => {
      if (logo === "custom") setChoosingFile(true);
      else onChange({ ...settings, logo });
    }} />;
}
