import { useNoticeScale } from "../useNoticeScale";
import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { NoticeClocks } from "../noticeQueue";
import { languageReady, loadLanguage, setLanguage, t } from "../i18n";
import { noticeCategoryText, noticeText, NOTICE_THEMES, NOTIFICATION_CATEGORIES, NOTIFICATION_POSITIONS, NOTIFICATION_SIZES, TEXTURE_SERVER_UNREACHABLE, type Notice, type NoticeTheme, type NotificationPosition, type NotificationSize } from "../notifications";
import { NoticeRows } from "./NoticeToast";
import { NotificationBanner } from "./NotificationBanner";
import { GlyphMark, WindowsKeyGlyph } from "./Glyph";
import { genericPad, type PadProfile } from "../padProfiles";
import { AsterIcon } from "./AsterIcon";
import "../notifications.css";
import "./discord-incoming-call.css";
import "./notice-overlay.css";

type Shown = Notice & { theme: NoticeTheme; position: NotificationPosition; stay: number; size?: NotificationSize; sample?: number };
type Ring = { id: number; caller?: string | null; avatar?: string | null; theme: NoticeTheme; position: NotificationPosition; revision: number; options?: boolean; gaming?: boolean; device?: "keys" | "pad"; profile?: PadProfile; pending?: string | null; error?: string | null };
type Pending = { callRevision: number; call: Ring | null; notices: unknown[]; language?: string; theme?: string; accent?: string | null; readAloud?: boolean };

/** What a screen reader says for a notice: its title and the line under it, as one sentence each. */
function spoken(entry: Shown) {
  const title = noticeText(entry);
  const detail = entry.tone === "warn" && entry.message?.key === TEXTURE_SERVER_UNREACHABLE ? "" : entry.media?.detail || noticeCategoryText(entry);
  return detail ? `${/[.!?…]$/.test(title) ? title : title + "."} ${detail}` : title;
}

function shown(value: unknown): Shown | null {
  const item = value as Partial<Shown> | null;
  if (!item || typeof item.id !== "string" || typeof item.text !== "string" || !Number.isFinite(item.at)
    || !item.category || !NOTIFICATION_CATEGORIES.includes(item.category)
    || !item.theme || !Object.prototype.hasOwnProperty.call(NOTICE_THEMES, item.theme)
    || !item.position || !NOTIFICATION_POSITIONS.includes(item.position)) return null;
  const stay = typeof item.stay === "number" && Number.isFinite(item.stay) ? Math.max(1200, Math.min(12000, item.stay)) : 4000;
  const size = NOTIFICATION_SIZES.find((option) => option === item.size) ?? 100;
  return { ...item, tone: item.tone === "warn" || item.tone === "info" ? item.tone : "good", stay, size } as Shown;
}

/** The window above a running game: it draws the notices the main window hands over, and nothing else. */
export function NoticeOverlay() {
  const surface = useRef<HTMLDivElement>(null);
  const { visible, waiting } = useNoticeScale(surface);
  const [clocks] = useState(() => new NoticeClocks());
  const delayed = useRef(new Set<string>());
  const [look, setLook] = useState<{ theme: string; accent?: string }>({ theme: "dark" });
  const [readAloud, setReadAloud] = useState(true);
  const [call, setCall] = useState<Ring | null>(null);
  const [banners, setBanners] = useState<Shown[]>([]);
  useLayoutEffect(() => {
    clocks.sync(banners, visible);
    // The native window has its own hide deadline. Renew it only if layout
    // actually deferred a notice, including while a long call holds the slot.
    const extend = (stay: number) => void invoke("notice_overlay_extend", { stay }).catch(() => {});
    let stay = 0;
    for (const entry of banners) {
      if (visible.has(entry.id) && delayed.current.has(entry.id)) stay = Math.max(stay, entry.stay);
    }
    delayed.current = waiting;
    if (stay) extend(stay);
    if (!waiting.size) return;
    const timer = window.setInterval(() => extend(1000), 1000);
    return () => window.clearInterval(timer);
  }, [banners, clocks, visible, waiting]);
  useEffect(() => {
    let live = true;
    let lastCall = -1;
    const received = new Set<string>();
    const latestSample = new Map<string, number>();
    const pull = () => !live ? undefined : invoke<Pending>("notice_overlay_pending").then((pending) => {
      if (!live) return;
      // Pending reads can complete out of order. An old answer must never resurrect a ring.
      if (pending.callRevision > lastCall) {
        lastCall = pending.callRevision;
        const ring = pending.call;
        setCall(ring && Object.prototype.hasOwnProperty.call(NOTICE_THEMES, ring.theme)
          && NOTIFICATION_POSITIONS.includes(ring.position) ? { ...ring, revision: pending.callRevision } : null);
      }
      setLanguage(pending.language ?? "");
      // A language loaded on demand: draw what is shown again once its strings arrive.
      if (!languageReady(pending.language ?? "")) void loadLanguage(pending.language).then(() => {
        if (!live) return;
        setLanguage(pending.language ?? "");
        setBanners((current) => [...current]);
        setCall((current) => current && { ...current });
      });
      setLook({ theme: pending.theme === "light" ? "light" : "dark",
        accent: pending.accent && /^#[0-9a-f]{6}$/i.test(pending.accent) ? pending.accent : undefined });
      setReadAloud(pending.readAloud !== false);
      for (const entry of pending.notices.map(shown)) {
        if (!entry) continue;
        // The volume is one banner that follows the level: each change replaces it and counts its time again.
        const follows = entry.media?.volume !== undefined || entry.media?.padControl !== undefined || entry.media?.controller?.padId !== undefined;
        // Retain the last sample after expiry so a delayed answer cannot
        // revive that meter or restart its reading time.
        if (follows && entry.sample !== undefined && Number.isSafeInteger(entry.sample)) {
          if (entry.sample <= (latestSample.get(entry.id) ?? 0)) continue;
          latestSample.set(entry.id, entry.sample);
        }
        if (received.has(entry.id) && !follows) continue;
        received.add(entry.id);
        clocks.put(entry.id, entry.stay, () => {
          received.delete(entry.id);
          setBanners(current => current.filter(item => item !== entry));
        });
        setBanners(current => current.some(item => item.id === entry.id)
          ? current.map(item => item.id === entry.id ? entry : item) : [...current, entry]);
      }
    }, () => {});
    const event = listen("aster-notice-overlay", () => void pull(), { target: "notice-overlay" });
    void event.then(pull, () => {});
    return () => {
      live = false;
      clocks.clear();
      void event.then((off) => off(), () => {});
    };
  }, [clocks]);
  // Arm the two commands only after the presentation has had a chance to paint.
  useEffect(() => {
    if (!call || call.pending) return;
    let frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(() => {
        void invoke("notice_overlay_rendered", { revision: call.revision }).catch(() => {});
      });
    });
    return () => cancelAnimationFrame(frame);
  }, [call]);
  return <div className={`app aster-notice-overlay aster-${look.theme}`}
    style={look.accent ? { "--accent": look.accent } as CSSProperties : undefined}>
    {/* This window never takes the focus, so a screen reader learns of a notice only from a live region that is
        already there when the notice arrives. Each notice is one line of plain text: the banner's own title is
        drawn letter by letter and would be read in pieces. The volume is left out: it changes many times a second. */}
    <div className="aster-notice-speech" role="status" aria-live="polite" aria-atomic="false">
      {readAloud && banners.filter(entry => visible.has(entry.id) && !entry.media?.volume)
        .map(entry => <p key={entry.id}>{spoken(entry)}</p>)}
    </div>
    <div ref={surface} className="aster-notifications" data-size={(banners.at(-1)?.size ?? 100) === 100 ? undefined : banners.at(-1)?.size} aria-live="polite">
      {NOTIFICATION_POSITIONS.map((anchor) => <div key={anchor} className={`toasts toast-${anchor}`}>
        {call && call.position === anchor && <NotificationBanner key={call.id}
          theme={call.theme} tone="info" iconKind="discord"
          icon={call.avatar ? <img className="aster-discord-caller-avatar" src={call.avatar} alt="" /> : <AsterIcon name="discord" />}
          title={call.caller || t("Incoming Discord call")} detail={call.error || (call.caller ? t("Incoming Discord call") : "Discord")}
          actions={<CallControls call={call} />} />}
        {/* Said once by the live region above; the incoming call is still announced from this one. */}
        <div aria-hidden="true" style={{ display: "contents" }}>
          <NoticeRows entries={banners.filter(entry => entry.position === anchor)} visible={visible} />
        </div>
      </div>)}
    </div>
  </div>;
}

function CallControls({ call }: { call: Ring }) {
  const box = useRef<HTMLDivElement>(null);
  const last = useRef<{ width: number; options: boolean } | null>(null);
  const submitted = useRef<number | null>(null);
  const [locked, setLocked] = useState<number | null>(null);
  const options = !!call.options;
  const disabled = !!call.pending || locked === call.revision;
  const glyph = { size: 1, device: call.device ?? "pad", profile: call.profile ?? genericPad };
  useLayoutEffect(() => {
    const node = box.current;
    if (!node) return;
    // Measure the last painted layout, including font loads and interrupted transitions.
    // React may have swapped the children by the time the effect below is cleaned up.
    const observer = new ResizeObserver(([entry]) => {
      if (last.current && entry?.borderBoxSize[0]) last.current.width = entry.borderBoxSize[0].inlineSize;
    });
    observer.observe(node, { box: "border-box" });
    return () => observer.disconnect();
  }, []);
  useLayoutEffect(() => {
    const node = box.current;
    if (!node) return;
    const before = last.current;
    const width = parseFloat(getComputedStyle(node).width);
    last.current = { width, options };
    if (!before || before.options === options || matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    // Keep the outer edge fixed. The divider travels to the intrinsic width of the translated actions.
    const timing = { duration: 210, easing: "cubic-bezier(.22,1,.36,1)" };
    const effects = [node.animate([{ width: before.width + "px" }, { width: width + "px" }], timing)];
    const entries = node.querySelectorAll<HTMLElement>(options ? "button" : ".aster-call-home");
    entries.forEach((entry, i) => effects.push(entry.animate([
      { opacity: 0, translate: "0 4px" }, { opacity: 1, translate: "0 0" },
    ], { ...timing, duration: 165, delay: 18 * i, fill: "backwards" })));
    return () => effects.forEach(effect => effect?.cancel());
  }, [options, call.device, call.profile?.family, call.gaming]);

  async function choose(accept: boolean) {
    const revision = call.revision;
    if (disabled || submitted.current === revision) return;
    submitted.current = revision;
    setLocked(revision);
    const sent = await invoke<boolean>("notice_overlay_choose", { revision, accept }).catch(() => false);
    if (!sent && submitted.current === revision) {
      submitted.current = null;
      setLocked(null);
    }
  }

  return <div className="aster-discord-call-controls" ref={box}>
    {!options ? <div className="aster-call-home">
      {call.device === "keys" && call.gaming ? <WindowsKeyGlyph /> : <GlyphMark b="home" keyLabel="Tab" {...glyph} />}
      <span>{t("Call options")}</span>
    </div> : <div className="aster-discord-call-actions">
      <button type="button" tabIndex={-1} className="aster-small-button" disabled={disabled}
        onClick={() => void choose(true)} data-call-accept aria-busy={call.pending === "accept"}>
        <GlyphMark b="a" compactFace {...glyph} />{t("Answer")}
      </button>
      <button type="button" tabIndex={-1} className="aster-small-button" disabled={disabled}
        onClick={() => void choose(false)} data-call-decline aria-busy={call.pending === "decline"}>
        <GlyphMark b="b" compactFace {...glyph} />{t("Decline")}
      </button>
    </div>}
  </div>;
}
