import { motion, usePresence, useReducedMotion } from "motion/react";
import { useLayoutEffect, useRef, type CSSProperties, type ReactNode } from "react";
import { M3_TILE, noticeMotion, XBOX_COMPACT_EXIT, type Cue } from "../notificationMotion";
import type { NoticeTheme, NotificationTone } from "../notifications";
import xboxBrand from "../assets/notifications/xbox-white.png";
import psBrand from "../assets/notifications/playstation-black.png";

const curves: Record<string, string> = {
  "quad-out": "cubic-bezier(.333,.667,.667,1)", "cubic-in": "cubic-bezier(.333,0,.667,0)",
  "cubic-out": "cubic-bezier(.333,1,.667,1)", "quint-in": "cubic-bezier(.64,0,.78,0)",
  "quint-out": "cubic-bezier(.22,1,.36,1)", "back-out": "cubic-bezier(.34,1.32,.64,1)", "cubic-in-out": "cubic-bezier(.65,0,.35,1)",
};
function animateParts(root: HTMLElement, cues: Cue[], instant: boolean, xboxAchievement: boolean, compact: boolean) {
  const effects: Animation[] = [];
  const targets = new Map<string, string>();
  for (const [part, property, frames, whole] of cues) {
    const element = root.querySelector<HTMLElement>(`[data-part="${part}"]`);
    if (!element || (xboxAchievement && part === "brand" && property === "opacity" && frames[0][0] >= 180)) continue;
    const key = part + property;
    const start = frames[0][0];
    const duration = frames[frames.length - 1][0] - start;
    const unit = property === "width" || ["--ph-x", "--ph-y"].includes(property) ? "px" : "";
    // A compact banner (request 105) opens its surface only as wide as its content: the open width is swapped, the closed one kept.
    // Keyframes name an ordinary property the script way (clipPath); a custom one keeps its own name.
    const name = property.startsWith("--") ? property : property.replace(/-([a-z])/g, (_, letter: string) => letter.toUpperCase());
    const keyframes = frames.map(([time, value], index) => { return {
      [name]: value === null ? targets.get(key) ?? getComputedStyle(element).getPropertyValue(property)
        : typeof value === "string" ? value
        : compact && property === "width" && value > 100 ? `var(--compact-surface-width, ${value}px)` : String(value) + unit,
      offset: (time - start) / duration, easing: whole ? "linear" : curves[frames[index + 1]?.[2] ?? "linear"] ?? "linear",
    }; });
    const previous = targets.has(key);
    const finalValue = keyframes[keyframes.length - 1][name] as string;
    targets.set(key, finalValue);
    if (instant) { element.style.setProperty(property, finalValue); continue; }
    // The Control Center popup can lose its document before React unmounts the portal.
    // In that case WebView2 can return null instead of an Animation.
    const effect = element.animate(keyframes, { delay: start, duration, fill: previous ? "forwards" : "both",
      ...(whole ? { easing: curves[whole] ?? whole } : {}) });
    if (effect) effects.push(effect);
  }
  return effects;
}

type BannerProps = {
  theme: NoticeTheme;
  tone: NotificationTone;
  icon: ReactNode;
  iconKind: string;
  /** Text, or for the controller notice (request 105) its battery. */
  title: ReactNode;
  detail?: ReactNode;
  achievement?: boolean;
  actions?: ReactNode;
  /** Only as wide as its content: the controller notice (request 105), a few glyphs and no text. */
  compact?: boolean;
  measuring?: boolean;
};

/** For a compact banner: the room the banner keeps beside the
 *  surface (its full-size --w minus its full surface width), so the banner can follow its content. */
const COMPACT_ROOM: Record<NoticeTheme, number> = { xbox: 60, glass: 100, playstation: 50, gog: 40, epic: 180, android16: 80 };
/** Themes whose surface has a fixed width in CSS rather than one the motion animates or the insets give. */
const COMPACT_SET_SURFACE = new Set<NoticeTheme>(["epic", "android16", "glass"]);
/** Space after the content, as before it (--cn-pad in notifications.css). */
const COMPACT_END = 34;

/** The open surface width that fits what the copy holds, with the banner sized to match. */
function compactWidth(root: HTMLElement, theme: NoticeTheme) {
  const room = COMPACT_ROOM[theme];
  const copy = root.querySelector<HTMLElement>('[data-part="copy"]');
  const title = copy?.querySelector<HTMLElement>('[data-part="title"]');
  if (!copy || !title) return undefined;
  const width = Math.ceil(parseFloat(getComputedStyle(copy).left) + (title.firstElementChild ?? title).scrollWidth + COMPACT_END);
  root.style.setProperty("--w", `${width + room}px`);
  root.style.setProperty("--compact-surface-width", `${width}px`);
  const surface = root.querySelector<HTMLElement>('[data-part="surface"]');
  if (surface && COMPACT_SET_SURFACE.has(theme)) surface.style.width = `${width}px`;
}

/** Andrea, 15 Dec: Aster's, GOG's and Android's banners widen so the title stays on one line, up to the
 *  width of the Xbox banner; a longer title then goes on two lines. */
const FITTED = new Set<NoticeTheme>(["glass", "gog", "android16"]);
const WIDEST_SURFACE = 600;
function fitTitle(root: HTMLElement) {
  root.style.setProperty("--grow", "0px");
  const copy = root.querySelector<HTMLElement>('[data-part="copy"]');
  const title = copy?.querySelector<HTMLElement>('[data-part="title"]');
  const surface = root.querySelector<HTMLElement>('[data-part="surface"]');
  if (!copy || !title || !surface) return;
  const room = copy.clientWidth;
  const before = title.style.cssText;
  title.style.cssText += ";display:inline-block;white-space:nowrap;width:max-content;max-width:none";
  // The layout width: the parts are scaled while they come in, and that must not shorten the measure.
  const wanted = title.offsetWidth + 1;
  title.style.cssText = before;
  const grow = Math.max(0, Math.min(wanted - room, WIDEST_SURFACE - surface.offsetWidth));
  root.style.setProperty("--grow", `${grow}px`);
}

export function NotificationBanner({ theme, tone, icon, iconKind, title, detail, achievement, actions, compact, measuring, onOpen }: BannerProps & { onOpen?: () => void }) {
  const [present, remove] = usePresence(!measuring);
  const root = useRef<HTMLDivElement>(null);
  const reduced = useReducedMotion() === true;
  const xboxAchievement = theme === "xbox" && achievement === true;
  const volume = compact === true && iconKind === "systemVolume";
  // The track and its tabular digits occupy a fixed width, even at 100%.
  const measureTitle = volume ? null : title;
  useLayoutEffect(() => {
    if (compact && root.current) compactWidth(root.current, theme);
    else if (root.current && !actions && FITTED.has(theme)) fitTitle(root.current);
  }, [compact, theme, measureTitle, actions]);
  useLayoutEffect(() => {
    if (!root.current || measuring) return;
    let live = true;
    const motion = noticeMotion[theme][present ? "enter" : "exit"];
    const cues = !present && compact && theme === "xbox" ? [...motion, ...XBOX_COMPACT_EXIT] : motion;
    // The first volume sample must already be readable. Settle the theme before
    // paint and move the whole meter just once, independently of level changes.
    const effects = volume && reduced && !present ? []
      : animateParts(root.current, cues, reduced || (volume && present), xboxAchievement, compact === true);
    if (volume && present && !reduced) {
      const effect = root.current.animate([{ opacity: .84, translate: "0 10px" }, { opacity: 1, translate: "0 0" }],
        { duration: 80, easing: curves["cubic-out"] });
      if (effect) effects.push(effect);
    }
    if (!present) void Promise.allSettled(effects.map(animation => animation.finished)).then(() => { if (live) remove?.(); });
    return () => {
      live = false;
      for (const effect of effects) {
        // A new volume sample can interrupt the exit, even at the last dot.
        // Keep the full-size inline state instead of persisting that tiny frame.
        if (!volume) try { effect.commitStyles(); } catch { /* Detached or not yet active. */ }
        effect.cancel();
      }
    };
  }, [root, theme, present, reduced, remove, xboxAchievement, compact, volume, measuring]);
  // Android's tile is an outline of points, so the cookie it is born in can turn into it.
  const art = <span data-part="art" className="aster-toast-icon" data-icon={iconKind}
    style={theme === "android16" ? { clipPath: M3_TILE } : undefined}>{icon}</span>;
  // GOG and Android bring the title in letter by letter. Whole words stay together, so lines still break between words.
  const lettered = (theme === "gog" || theme === "android16") && typeof title === "string" && !compact && !actions;
  let place = 0;
  const letters = lettered ? (title as string).split(" ").map((word, index) => {
    const from = place;
    place += word.length + 1;
    return <span key={index}>{index > 0 && " "}<span className="aster-toast-word">{[...word].map((letter, at) =>
      <span key={at} className="aster-toast-letter" style={{ "--i": from + at } as CSSProperties}>{letter}</span>)}</span></span>;
  }) : title;
  const content = <><div data-part="copy" className="aster-toast-content" data-lettered={lettered || undefined}
    style={lettered ? { "--n": (title as string).length } as CSSProperties : undefined}>
    <strong data-part="title" aria-label={lettered ? title as string : undefined}>{letters}</strong>{detail && <small data-part="detail">{detail}</small>}
  </div>{actions}</>;
  const visual = theme === "xbox" ? <div data-part="surface">
      <img data-part="brand" src={xboxBrand} alt="" />{!xboxAchievement && art}{content}
    </div> : theme === "playstation" ? <div data-part="surface">
      {art}{content}{!actions && <><span data-part="ring"/><span data-part="badge"><img src={psBrand} alt="" /></span></>}
    </div> : theme === "gog" ? <><div data-part="surface">
      {art}{content}<span data-part="ring"/><span data-part="rail"/><span data-part="sweep"/>
    </div>{[1, 2, 3, 4].map((star) => <span key={star} data-part={`star${star}`}/>)}</>
    : <><div data-part="surface">{content}</div>{art}
      {theme === "glass" && <span data-part="ring"><svg viewBox="0 0 92 92" aria-hidden="true">
        <rect data-part="ringpath" x="2" y="2" width="88" height="88" rx="30" pathLength={1} transform="rotate(-90 46 46)"/></svg></span>}
      </>;
  // When a notice leaves, the others glide into its place instead of jumping there.
  return <motion.div ref={root} className={`toast aster-toast ${tone}${actions ? " aster-notification-call" : ""}`}
    data-theme={theme} data-compact={compact || undefined} role={actions ? "dialog" : undefined} aria-label={actions && typeof title === "string" ? title : undefined}
    aria-live={actions ? "assertive" : undefined} inert={!!actions && !present}
    layout={reduced || measuring ? false : "position"} transition={{ layout: { duration: .42, ease: [.22, 1, .36, 1] } }}
    onClick={onOpen} style={onOpen ? { pointerEvents: "auto", cursor: "pointer" } : undefined}>
    {actions ? <div key={theme} className="aster-toast-visual">{visual}</div> : visual}
  </motion.div>;
}
