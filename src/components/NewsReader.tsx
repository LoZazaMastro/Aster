import { AsterLoader } from "./AsterLoader";
import { formatCalendarDate } from "../clock";
import { AnimatePresence, motion, useIsPresent, useReducedMotion } from "motion/react";
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { createPortal } from "react-dom";
import { api } from "../api";
import { locale, t } from "../i18n";
import { navigationScrollBehavior, onLayersChange, useInput } from "../input";
import { toast } from "../store";
import { setNewsMediaPlaying } from "../newsMediaAudio";
import { registerOpenNewsReader } from "../newsReaderPresence";
import { FailedArticlePicture, useArticlePicture, type Headline } from "./controlCenterNews";
import { ScopedHintBar, useHints, type Hint } from "./Hints";
import { Img } from "./Img";
import { artEdge } from "../artLoader";
import { SetupAction } from "./SetupAction";
import { SetupScroll } from "./SetupScroll";
import { MusicTransportIcon } from "./MusicTransportIcon";
import { AsterEye } from "./AsterEye";
import { EyeDirector, NewsScene, type EyePose } from "./asterScenes";
import "./setup-guide.css";
import { chooseNewsArticle, enrichNewsEmbed, loadNewsArticle, resolveNewsVideoFile, tidyExcerpt, type NewsArticle, type NewsArticleBlock, type NewsEmbed } from "./newsArticleBlocks";
import "./news-reader.css";

const providerLabel: Record<NewsEmbed["provider"], string> = {
  youtube: "YouTube", x: "X", instagram: "Instagram", tiktok: "TikTok",
  threads: "Threads", vimeo: "Vimeo", facebook: "Facebook", bluesky: "Bluesky", video: "Video",
};
const instagramOrigin = "https://www.instagram.com";
const xOrigin = "https://platform.twitter.com";
const maxActiveSocialFrames = 2;

function openUrl(url: string) {
  void api.openUrl(url).catch(() => toast(t("Could not open article"), "warn"));
}

function ArticleYouTube({ post, expanded, onBack, onToggle }: {
  post: NewsEmbed; expanded: boolean; onBack: () => void; onToggle: () => void;
}) {
  const player = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const element = player.current;
    if (!expanded || !element || typeof element.showPopover !== "function") return;
    element.showPopover();
    return () => { if (element.matches(":popover-open")) element.hidePopover(); };
  }, [expanded]);
  return <div className="news-youtube-space">
    <div ref={player} className={`news-youtube-player${expanded ? " is-expanded" : ""}`} popover={expanded ? "manual" : undefined}>
      <iframe src={post.embedUrl} title={post.title ?? "YouTube"} loading="lazy" tabIndex={-1}
        allow="autoplay; encrypted-media; picture-in-picture" referrerPolicy="strict-origin-when-cross-origin"
        sandbox="allow-scripts allow-same-origin allow-presentation" />
      {expanded && <ScopedHintBar items={[["x", "Play / pause"], ["b", "Back"]]}
        onAction={(action) => { if (action === "b") onBack(); else if (action === "x") onToggle(); }} />}
    </div>
  </div>;
}

function InstagramPost({ post, active, failed, onFailure }: {
  post: NewsEmbed; active: boolean; failed: boolean; onFailure: (url: string) => void;
}) {
  const frame = useRef<HTMLIFrameElement>(null);
  const [mounted, setMounted] = useState(false);
  const [height, setHeight] = useState<number>();
  const src = post.embedUrl?.replace(/\/embed\/$/, "/embed/captioned/");

  useLayoutEffect(() => {
    if (!active || failed || !src) return;
    const window = frame.current?.ownerDocument.defaultView;
    if (!window) return;
    setMounted(false);
    const wait = window.setTimeout(() => onFailure(post.url), 9_000);
    const receive = (event: MessageEvent) => {
      if (event.origin !== instagramOrigin || event.source !== frame.current?.contentWindow ||
        typeof event.data !== "string" || event.data.length > 8_192) return;
      let message: { type?: string; details?: { height?: number } } | null;
      try { message = JSON.parse(event.data); } catch { return; }
      if (message?.type === "MEASURE") {
        const size = message.details?.height;
        if (typeof size === "number" && Number.isFinite(size) && size > 0) {
          setHeight(Math.max(140, Math.min(2_400, Math.ceil(size))));
        }
      } else if (message?.type === "MOUNTED") {
        window.clearTimeout(wait);
        setMounted(true);
      }
    };
    window.addEventListener("message", receive);
    return () => {
      window.removeEventListener("message", receive);
      window.clearTimeout(wait);
    };
  }, [active, failed, onFailure, post.url, src]);

  if (failed || !src) return <>
    <p className="news-instagram-status" role="status">{t("Instagram post unavailable in the reader")}</p>
    {post.excerpt && <blockquote>{post.excerpt}</blockquote>}
  </>;

  return <div className="news-instagram-slot" style={height ? { height } : undefined}>
    {active && !mounted && <AsterLoader variant="block" />}
    {active && <iframe ref={frame} src={src} title="Instagram"
      className={mounted ? "is-ready" : undefined} tabIndex={-1}
      aria-hidden={!mounted} allow="autoplay; fullscreen" allowFullScreen referrerPolicy="strict-origin-when-cross-origin"
      sandbox="allow-scripts allow-same-origin allow-presentation"
      onError={() => onFailure(post.url)} />}
  </div>;
}

function XPost({ post, active, failed, onFailure }: {
  post: NewsEmbed; active: boolean; failed: boolean; onFailure: (url: string) => void;
}) {
  const frame = useRef<HTMLIFrameElement>(null);
  const [mounted, setMounted] = useState(false);
  const [height, setHeight] = useState<number>();
  const embed = post.embedUrl ? new URL(post.embedUrl) : null;
  const embedId = "aster-x-" + (embed?.searchParams.get("id") ?? "");
  embed?.searchParams.set("embedId", embedId);
  embed?.searchParams.set("origin", window.location.origin);
  embed?.searchParams.set("lang", locale().split("-")[0]);
  const src = embed?.href;

  useLayoutEffect(() => {
    if (!active || failed || !src) return;
    const window = frame.current?.ownerDocument.defaultView;
    if (!window) return;
    setMounted(false);
    const wait = window.setTimeout(() => onFailure(post.url), 9_000);
    const receive = (event: MessageEvent) => {
      if (event.origin !== xOrigin || event.source !== frame.current?.contentWindow) return;
      const message = event.data?.["twttr.embed"];
      if (message?.id !== embedId) return;
      if (message.method === "twttr.private.resize") {
        const size = message.params?.[0]?.height;
        if (typeof size === "number" && Number.isFinite(size) && size > 0) {
          setHeight(Math.max(140, Math.min(2_400, Math.ceil(size))));
        }
      } else if (message.method === "twttr.private.rendered") {
        window.clearTimeout(wait);
        setMounted(true);
      }
    };
    window.addEventListener("message", receive);
    return () => {
      window.removeEventListener("message", receive);
      window.clearTimeout(wait);
    };
  }, [active, embedId, failed, onFailure, post.url, src]);

  if (failed || !src) return <>
    <p className="news-social-status" role="status">{t("X post unavailable in the reader")}</p>
    {post.excerpt && <blockquote>{post.excerpt}</blockquote>}
  </>;

  return <div className="news-x-slot" style={height ? { height } : undefined}>
    {active && !mounted && <AsterLoader variant="block" />}
    {active && <iframe ref={frame} src={src} title="X"
      className={mounted ? "is-ready" : undefined} tabIndex={-1} aria-hidden={!mounted}
      allow="autoplay; fullscreen" allowFullScreen referrerPolicy="strict-origin-when-cross-origin"
      sandbox="allow-scripts allow-same-origin allow-presentation"
      onError={() => onFailure(post.url)} />}
  </div>;
}

/**
 * A publisher's own video player (IGN, Sky, Rai, Corriere, JW Player, Brightcove, Dailymotion…) or a plain video file.
 * Until the user starts it the box shows the poster and a play button; then the player page loads and, since most of
 * them wait for a click, news_player_frame.js (injected by Aster in every frame) clicks the middle of the player.
 */
function NewsPlayer({ post, active, onStart, onState }: {
  post: NewsEmbed; active: boolean; onStart: () => void; onState: (playing: boolean) => void;
}) {
  const frame = useRef<HTMLIFrameElement>(null);
  const video = useRef<HTMLVideoElement>(null);
  const [loaded, setLoaded] = useState(false);
  // A player whose page lists its video file (IGN) plays as a plain <video>: undefined while asking, null if not.
  const [file, setFile] = useState<string | null | undefined>(post.videoUrl ?? undefined);
  const source = post.videoUrl ?? file ?? undefined;
  const report = useRef(onState);
  report.current = onState;
  // A file player that goes away (B, another article) no longer holds Aster's music down.
  useEffect(() => () => report.current(false), []);
  useEffect(() => {
    if (!active || post.videoUrl || file !== undefined) return;
    let current = true;
    void resolveNewsVideoFile(post).then((found) => { if (current) setFile(found ?? null); });
    return () => { current = false; };
  }, [active, file, post]);
  useEffect(() => {
    setLoaded(false);
    if (!active) return;
    if (source) {
      const element = video.current;
      if (!element) return;
      element.volume = 1;
      element.muted = false;
      void element.play().catch(() => {});
    }
  }, [active, source]);
  useEffect(() => {
    if (!active || !loaded || source) return;
    const target = frame.current;
    if (!target?.contentWindow || !post.embedUrl) return;
    const window = target.ownerDocument.defaultView;
    if (!window) return;
    const origin = new URL(post.embedUrl).origin;
    // The player script may still be setting up: ask again until it reports playback.
    let tries = 0;
    let playing = false;
    const receive = (event: MessageEvent) => {
      if (event.source === target.contentWindow && event.data?.type === "aster-news-media-state" && event.data.playing) playing = true;
    };
    window.addEventListener("message", receive);
    const start = () => {
      if (playing || tries++ > 6) return window.clearInterval(timer);
      target.contentWindow?.postMessage({ type: "aster-news-player", action: "start", volume: 1 }, origin);
    };
    const timer = window.setInterval(start, 900);
    start();
    return () => { window.clearInterval(timer); window.removeEventListener("message", receive); };
  }, [active, loaded, post.embedUrl, source]);
  if (active && file === undefined && !post.videoUrl) return <div className="news-player-slot"><AsterLoader variant="block" /></div>;
  if (active && source) return <div className="news-player-slot">
    {/* No browser controls: X plays and pauses, B closes; a click toggles too. */}
    <video ref={video} src={source} poster={post.poster} playsInline preload="metadata"
      onClick={(event) => { const element = event.currentTarget; if (element.paused) void element.play().catch(() => {}); else element.pause(); }}
      onPlay={() => onState(true)} onPause={() => onState(false)} onEnded={() => onState(false)} />
  </div>;
  if (active && post.embedUrl) return <div className="news-player-slot">
    {!loaded && <AsterLoader variant="block" />}
    <iframe ref={frame} src={post.embedUrl} title={post.title ?? "Video"} tabIndex={-1} className={loaded ? "is-ready" : undefined}
      allow="autoplay; encrypted-media; picture-in-picture; fullscreen" allowFullScreen referrerPolicy="strict-origin-when-cross-origin"
      sandbox="allow-scripts allow-same-origin allow-presentation" onLoad={() => setLoaded(true)} />
  </div>;
  return <button type="button" className="news-player-poster" tabIndex={-1} onClick={onStart} aria-label={t("Play video")}>
    {post.poster ? <Img className="news-player-still" srcs={[post.poster]} /> : null}
    <span className="news-player-play" aria-hidden="true"><MusicTransportIcon name="play" /></span>
    {post.title && <span className="news-player-title">{post.title}</span>}
  </button>;
}

/**
 * While an article loads, Aster reads the paper: the onboarding's news scene (full newspaper, eye
 * reading line by line), below the feed summary, without words. It only shows once the
 * load has taken about 300 ms, so cached or quick articles never flash it.
 */
function ReadingAster({ reduced }: { reduced: boolean }) {
  const [pose, setPose] = useState<EyePose>({ mood: "look", look: { x: .6, y: .3 } });
  return <div className="news-reader-reading-aster setup-guide-eyebox">
    <EyeDirector.Provider value={setPose}>
      <div className="setup-guide-scene"><NewsScene reduced={reduced} quiet /></div>
    </EyeDirector.Provider>
    <div className="setup-guide-eye" data-scene-body>
      <AsterEye mood={pose.mood} look={pose.look} dot={pose.dot} sounds={false} />
    </div>
  </div>;
}

// WordPress-style resized copies: /uploads/2026/11/29/680x453/photo.jpg and photo-680x453.jpg are photo.jpg.
const imagePath = (url: URL) => decodeURIComponent(url.pathname)
  .replace(/\/\d{2,5}x\d{2,5}(?=\/)/g, "").replace(/-\d{2,5}x\d{2,5}(?=\.\w{2,5}$)/, "");

// Andrea, 11 Dec: the old largest size (1.36) is now the smallest; five steps of 20 % reach twice that.
const FONT_STEP_KEY = "aster.news.readerTextSize.v2";
const FONT_BASE = 1.36;
const FONT_STEPS = 5;
const fontScale = (step: number) => FONT_BASE * (1 + step * .2);
function readFontStep() {
  try {
    const value = Number(localStorage.getItem(FONT_STEP_KEY));
    return Number.isInteger(value) ? Math.max(0, Math.min(FONT_STEPS, value)) : 0;
  } catch { return 0; }
}

export function sameImage(a: string, b: string) {
  if (a === b) return true;
  try {
    const first = imagePath(new URL(a));
    const second = imagePath(new URL(b));
    if (new URL(a).origin === new URL(b).origin) return first === second;
    // A publisher's CDN and main host serve the same upload; only a distinctive file name counts as a match.
    const name = first.split("/").pop() ?? "";
    return name.length >= 16 && name === second.split("/").pop();
  } catch { return false; }
}

function readerPicture(feed: string | undefined, page: string | undefined, broken: readonly string[]) {
  const feedPicture = feed && !broken.includes(feed) ? feed : undefined;
  const pagePicture = page && !broken.includes(page) ? page : undefined;
  // Prefer the larger version of the same photo, but keep the thumbnail if that URL expired.
  return feedPicture && pagePicture && sameImage(feedPicture, pagePicture) ? pagePicture : feedPicture ?? pagePicture;
}

export function NewsReader({ article, priority, onBack }: { article: Headline; priority: number; onBack: () => void }) {
  const reduced = useReducedMotion();
  const body = useRef<HTMLDivElement>(null);
  const [shell, setShell] = useState<HTMLElement | null>(null);
  const placeReader = useCallback((anchor: HTMLSpanElement | null) => {
    const host = anchor?.closest<HTMLElement>(".cc.cc-news-expanded, .app");
    if (host) setShell(host);
  }, []);
  const scrolling = useRef<{ view: Window; direction: number; frame: number; until: number; last: number; position: number } | null>(null);
  const stickPosition = useRef<number | null>(null);
  const [content, setContent] = useState<NewsArticle | null>();
  // The text size picked in one article stays for the next ones.
  const [fontStep, setFontStep] = useState(readFontStep);
  useEffect(() => { try { localStorage.setItem(FONT_STEP_KEY, String(fontStep)); } catch { /* storage unavailable */ } }, [fontStep]);
  const [focused, setFocused] = useState(-1);

  const [nearbySocial, setNearbySocial] = useState<string[]>([]);
  const [failedSocial, setFailedSocial] = useState<ReadonlySet<string>>(() => new Set());
  const [fullscreen, setFullscreen] = useState<NewsEmbed | null>(null);
  /** The «video» player the user started (its embed address): B stops it before leaving the article. */
  const [activePlayer, setActivePlayer] = useState<string | null>(null);
  const [broken, setBroken] = useState<readonly string[]>([]);
  const [coverReady, setCoverReady] = useState(false);
  const [slowCover, setSlowCover] = useState(false);
  const preferred = readerPicture(article.image, content?.hero, broken);
  const recover = content !== undefined && !preferred && broken.length > 0;
  const recovered = useArticlePicture(recover ? article : null, broken);
  const hero = preferred ?? recovered.image;
  // Establish one layout for the whole visit. A dead feed image may be
  // replaced by the article image, or leave us with a text-only article.
  const pendingCover = !coverReady && (!!hero || (recover && !recovered.settled));
  const waitForCover = content !== undefined && pendingCover && !slowCover;
  useEffect(() => {
    if (!waitForCover) return;
    // Slow publishers must not hold up reading once the text is available.
    const timer = window.setTimeout(() => setSlowCover(true), 800);
    return () => clearTimeout(timer);
  }, [waitForCover]);
  const reserveCover = coverReady || slowCover;
  const loading = content === undefined || waitForCover;
  const blocks = loading ? [] : content?.blocks ?? [];
  const media = blocks.filter((block): block is Extract<NewsArticleBlock, { kind: "embed" }> => block.kind === "embed");
  const fullscreenIndex = focused >= 0 ? (media[focused]?.youtubeId ? focused : -1) : media.findIndex((item) => item.youtubeId && item.embedUrl);
  useEffect(() => {
    const window = shell?.ownerDocument.defaultView;
    if (!window) return;
    const tracked = new Map<HTMLIFrameElement, string>();
    const receive = (event: MessageEvent) => {
      if (event.data?.type !== "aster-news-media-state" || typeof event.data.playing !== "boolean") return;
      const frame = Array.from(body.current?.querySelectorAll<HTMLIFrameElement>("[data-news-embed] iframe") ?? [])
        .find(frame => frame.contentWindow === event.source);
      if (!frame || event.origin !== new URL(frame.src).origin) return;
      const key = article.url + ":" + frame.closest<HTMLElement>("[data-news-embed]")?.dataset.newsEmbed;
      tracked.set(frame, key);
      setNewsMediaPlaying(key, event.data.playing);
    };
    const observer = new MutationObserver(() => {
      for (const [frame, key] of tracked) if (!body.current?.contains(frame)) {
        setNewsMediaPlaying(key, false);
        tracked.delete(frame);
      }
    });
    if (body.current) observer.observe(body.current, { childList: true, subtree: true });
    window.addEventListener("message", receive);
    return () => {
      window.removeEventListener("message", receive);
      observer.disconnect();
      for (const key of tracked.values()) setNewsMediaPlaying(key, false);
    };
  }, [article.url, shell]);
  useEffect(() => {
    let current = true;
    setContent(undefined);
    setFocused(-1);
    setNearbySocial([]);
    setFailedSocial(new Set());
    setActivePlayer(null);
    // The page wins when it has the article; a feed excerpt («…», «[…]», a few lines) never replaces it.
    void loadNewsArticle(article.url).then((value) => {
      if (current) setContent(chooseNewsArticle(article.feedContent, article.url, value));
    }, () => { if (current) setContent(chooseNewsArticle(article.feedContent, article.url, null)); });
    return () => { current = false;  };
  }, [article.url, article.feedContent]);

  useEffect(() => {
    const viewport = body.current;
    if (!viewport || !content) return;
    const posts = Array.from(viewport.querySelectorAll<HTMLElement>("[data-news-social]"));
    if (!posts.length) return;
    if (typeof IntersectionObserver === "undefined") {
      setNearbySocial(posts.slice(0, maxActiveSocialFrames).map((post) => post.dataset.newsSocial!));
      return;
    }
    const near = new Set<Element>();
    const observer = new IntersectionObserver((entries) => {
      for (const entry of entries) {
        if (entry.isIntersecting) near.add(entry.target);
        else near.delete(entry.target);
      }
      const urls = posts.filter((post) => near.has(post)).map((post) => post.dataset.newsSocial!);
      setNearbySocial((previous) => previous.length === urls.length && previous.every((url, index) => url === urls[index]) ? previous : urls);
    }, { root: viewport, rootMargin: "160px 0px" });
    posts.forEach((post) => observer.observe(post));
    return () => observer.disconnect();
  }, [content, shell]);
  const failSocial = useCallback((url: string) => {
    setFailedSocial((previous) => previous.has(url) ? previous : new Set([...previous, url]));
  }, []);
  const activeSocial = new Set(nearbySocial.filter((url) => !failedSocial.has(url)).slice(0, maxActiveSocialFrames));

  const stopScrolling = useCallback(() => {
    if (scrolling.current) scrolling.current.view.cancelAnimationFrame(scrolling.current.frame);
    scrolling.current = null;
  }, []);

  useEffect(() => {
    const window = shell?.ownerDocument.defaultView;
    if (!window) return;
    const cancelKey = (event: KeyboardEvent) => {
      if (event.key === "ArrowDown" || event.key === "ArrowUp") stopScrolling();
    };
    const leaveLayer = onLayersChange(stopScrolling);
    window.addEventListener("keyup", cancelKey);
    window.addEventListener("blur", stopScrolling);
    return () => {
      leaveLayer();
      window.removeEventListener("keyup", cancelKey);
      window.removeEventListener("blur", stopScrolling);
      stopScrolling();
    };
  }, [shell, stopScrolling]);

  function scrollReader(direction: -1 | 1, repeat: boolean) {
    const viewport = body.current;
    const view = viewport?.ownerDocument.defaultView;
    if (!viewport || !view) return "silent";
    if (!repeat || reduced) {
      stopScrolling();
      const step = repeat ? Math.max(25, viewport.clientHeight * .07) : Math.max(100, viewport.clientHeight * .40);
      viewport.scrollBy({ top: direction * step, behavior: reduced ? "instant" : "smooth" });
      return repeat ? "silent" : undefined;
    }
    const now = view.performance.now();
    const active = scrolling.current;
    if (active?.direction === direction) {
      active.until = now + 130;
      return "silent";
    }
    stopScrolling();
    viewport.scrollTo({ top: viewport.scrollTop, behavior: "instant" });
    const hold = { view, direction, until: now + 130, last: now, position: viewport.scrollTop, frame: 0 };
    scrolling.current = hold;
    const advance = (time: number) => {
      if (scrolling.current !== hold) return;
      if (time >= hold.until) return stopScrolling();
      const seconds = Math.min(.04, (time - hold.last) / 1000);
      const maximum = viewport.scrollHeight - viewport.clientHeight;
      hold.position = Math.max(0, Math.min(maximum, hold.position + direction * seconds * Math.max(520, viewport.clientHeight * .68)));
      viewport.scrollTop = hold.position;
      hold.last = time;
      hold.frame = view.requestAnimationFrame(advance);
    };
    hold.frame = view.requestAnimationFrame(advance);
    return "silent";
  }

  function moveStick(value: number, seconds: number) {
    const viewport = body.current;
    if (!viewport || !value) {
      stickPosition.current = null;
      return;
    }
    if (stickPosition.current === null) {
      stopScrolling();
      setFocused(-1);
      viewport.scrollTo({ top: viewport.scrollTop, behavior: "instant" });
    }
    const maximum = Math.max(0, viewport.scrollHeight - viewport.clientHeight);
    const position = (stickPosition.current ?? viewport.scrollTop) + value * seconds * Math.max(580, viewport.clientHeight * .86);
    stickPosition.current = Math.max(0, Math.min(maximum, position));
    viewport.scrollTop = stickPosition.current;
  }

  useEffect(() => {
    let active = true;
    const posts = content?.blocks.filter((block): block is Extract<NewsArticleBlock, { kind: "embed" }> =>
      block.kind === "embed" && !block.embedUrl && !!block.oEmbedUrl);
    if (posts?.length) void Promise.all(posts.map(enrichNewsEmbed)).then(resolved => {
      if (!active) return;
      setContent(current => current && { ...current, blocks: current.blocks.map(block => {
        if (block.kind !== "embed") return block;
        const enriched = resolved.find(item => item.url === block.url);
        return enriched ? { ...block, ...enriched, oEmbedUrl: undefined } : block;
      }) });
    });
    return () => { active = false; };
  }, [content]);

  function controlVideo(index: number, action: "toggle" | "pause") {
    const slot = body.current?.querySelector<HTMLElement>('[data-news-embed="' + index + '"]');
    const native = slot?.querySelector("video");
    if (native) {
      if (action === "pause" || !native.paused) native.pause(); else void native.play().catch(() => {});
      return;
    }
    const frame = slot?.querySelector("iframe");
    // Publishers' own players answer news_player_frame.js; YouTube and the other embeds news_video_frame.js.
    const type = media[index]?.provider === "video" ? "aster-news-player" : "aster-news-video";
    if (frame?.contentWindow) frame.contentWindow.postMessage({ type, action }, new URL(frame.src).origin);
  }

  function startPlayer(index: number) {
    const asset = media[index];
    if (asset?.provider !== "video") return;
    stopScrolling();
    if (focused >= 0 && focused !== index) controlVideo(focused, "pause");
    setFocused(index);
    setActivePlayer(asset.embedUrl ?? asset.url);
  }

  function showFullscreen(index: number) {
    const asset = media[index];
    if (!asset?.youtubeId || !asset.embedUrl) return;
    stopScrolling();
    setFocused(index);
    setFullscreen(asset);
  }

  function closeFullscreen() {
    setFullscreen(null);
    requestAnimationFrame(() => body.current?.querySelector<HTMLElement>(`[data-news-embed="${focused}"]`)?.focus({ preventScroll: true }));
  }

  function bringMediaIntoView(index: number) {
    const viewport = body.current;
    const target = viewport?.querySelector<HTMLElement>(`[data-news-embed="${index}"]`);
    if (!viewport || !target) return;
    stopScrolling();
    const viewBounds = viewport.getBoundingClientRect();
    const box = target.getBoundingClientRect();
    const top = viewport.scrollTop + box.top - viewBounds.top;
    const inset = Math.max(viewport.clientHeight * .08, (viewport.clientHeight - box.height) / 2);
    viewport.scrollTo({ top: Math.max(0, top - inset), behavior: navigationScrollBehavior(!!reduced) });
  }

  function focusMedia(direction: -1 | 1) {
    const viewport = body.current;
    if (!media.length || !viewport) return "edge";
    let next = focused + direction;
    if (focused < 0) {
      const bounds = viewport.getBoundingClientRect();
      const position = bounds.top + bounds.height / 2;
      const embeds = Array.from(viewport.querySelectorAll<HTMLElement>("[data-news-embed]"));
      next = direction > 0 ? embeds.findIndex((element) => element.getBoundingClientRect().bottom >= position)
        : embeds.findLastIndex((element) => element.getBoundingClientRect().top <= position);
      if (next < 0) next = direction > 0 ? media.length - 1 : 0;
    }
    if (next < 0 || next >= media.length) return "edge";
    if (focused >= 0 && focused !== next) controlVideo(focused, "pause");
    setFocused(next);
    viewport.querySelector<HTMLElement>(`[data-news-embed="${next}"]`)?.focus({ preventScroll: true });
    bringMediaIntoView(next);
  }

  const present = useIsPresent();
  useLayoutEffect(() => {
    if (present && shell?.classList.contains("app")) return registerOpenNewsReader();
  }, [present, shell]);
  useInput((action, repeat, phase) => {
    if (fullscreen) {
      if (action === "b") return closeFullscreen();
      if (action === "a" || action === "x") return controlVideo(focused, "toggle");
      return action === "home" ? false : "silent";
    }
    if (action === "b" && activePlayer) {
      // B leaves the video first (the box goes back to its poster and Aster's music comes back up).
      setActivePlayer(null);
      return;
    }
    if (action === "b") { stopScrolling(); return onBack(); }
    if (action === "a" && media[focused]?.provider === "video") {
      return (media[focused].embedUrl ?? media[focused].url) === activePlayer ? controlVideo(focused, "toggle") : startPlayer(focused);
    }
    if (action === "a" && media[focused]?.youtubeId) return controlVideo(focused, "toggle");
    if (action === "a") return focused >= 0 ? "silent" : openUrl(article.url);
    if (action === "x" && focused >= 0) return controlVideo(focused, "toggle");
    if (action === "menu" && fullscreenIndex >= 0) return showFullscreen(fullscreenIndex);
    if (action === "lb" || action === "rb") return focusMedia(action === "lb" ? -1 : 1);
    if (action === "right" && focused >= 0) {
      const current = body.current?.ownerDocument.activeElement;
      if (current && body.current?.contains(current) && "blur" in current) (current as HTMLElement).blur();
      return setFocused(-1);
    }
    if (action === "lt" || action === "rt") {
      setFontStep((value) => Math.max(0, Math.min(FONT_STEPS, value + (action === "lt" ? -1 : 1))));
      return;
    }
    if (action === "up" || action === "down") {
      if (phase === "release") {
        stopScrolling();
        return "silent";
      }
      setFocused(-1);
      return scrollReader(action === "up" ? -1 : 1, repeat);
    }
    return ["home", "view", "search", "y"].includes(action) ? false : "silent";
  }, priority + (fullscreen ? 3 : 0), present, (action) => !fullscreen && (action === "up" || action === "down"),
  fullscreen ? undefined : moveStick);
  const selected = media[focused];
  const selectedPlayer = selected?.provider === "video" ? selected : undefined;
  const playerRunning = !!selectedPlayer && (selectedPlayer.embedUrl ?? selectedPlayer.url) === activePlayer;
  const hints: Hint[] = fullscreen ? [["b", "Back"]] : [
    ...(selectedPlayer && !playerRunning ? [["a", "Play video"] as Hint] : selected?.youtubeId ? [["a", "Play / pause"] as Hint]
      : selected ? [["x", "Play / pause"] as Hint] : [["a", "Open original article"] as Hint]),
    ...(fullscreenIndex >= 0 ? [["menu", "Full screen"] as Hint] : []),
    ...(media.length ? [[["lb", "rb"], "Article media"] as Hint] : []),
    [["lt", "rt"], "Text size"], activePlayer ? ["b", "Stop video"] : ["b", "Back"],
  ];
  useHints(hints, priority + (fullscreen ? 3 : 0), present);

  // The feed's date, or the page's own when the feed has none.
  const published = article.date > 0 ? article.date : content?.published ?? 0;
  const date = published > 0 ? formatCalendarDate(new Intl.DateTimeFormat(locale(), { dateStyle: "medium", timeStyle: "short" }), published) : null;
  // Publishers such as Il Post open the body with the feed summary as a subheading: show it once.
  // A summary cut mid-word by the feed («… appena u…») ends on the last whole word. Feeds without a summary
  // (Google News gives only the headline) show the page's own standfirst.
  const lead = article.summary || content?.lead || "";
  const excerpt = lead && !blocks.some((block) => (block.kind === "paragraph" || block.kind === "heading")
    && block.text.startsWith(lead.slice(0, 65))) ? (article.summary ? tidyExcerpt(lead) : lead) : null;
  const unavailable = !blocks.length && !excerpt;
  const summaryOnly = !blocks.some((block) => block.kind === "paragraph" || block.kind === "list") && !!excerpt;
  const publisherOnly = content?.publisherOnly === true;
  const offerOriginal = !loading && (publisherOnly || !blocks.length || content?.partial);
  const author = content?.author ?? article.author;
  const repeatedImage = hero ? blocks.findIndex((block) => block.kind === "image" && sameImage(hero, block.url)) : -1;
  let mediaIndex = -1;
  // Fades out on B as it came in: never a cut back to the board.
  const reader = <motion.section className="news-reader aster-screen-enter" inert={!present} exit={{ opacity: 0 }} transition={{ duration: .22 }} aria-labelledby="news-reader-title">
    <SetupScroll label={t("News")} viewportRef={body} className="news-reader-scroll" frameClassName="is-panel-list news-reader-frame">
      <article style={{ "--reader-scale": fontScale(fontStep) } as CSSProperties}>
        <header className="news-reader-hero" data-cover={reserveCover || undefined} hidden={loading && !coverReady}>
          {/* Scaled to the screen's width: some publishers' originals are far larger (Andrea, 17 Dec). */}
          {hero && <Img key={hero} className="news-reader-banner" onLoad={() => setCoverReady(true)} srcs={[hero]} cacheLocalCover edge={artEdge.hero()}
            fallback={<FailedArticlePicture src={hero} record={setBroken} />} />}
          <div className="news-reader-heading">
            <p>{article.source}{date && <> · <time dateTime={new Date(published).toISOString()}>{date}</time></>}{author && <> · {author}</>}</p>
            <h1 id="news-reader-title">{article.title}</h1>
          </div>
        </header>
        <div className="news-reader-text">
        {!loading && excerpt && <p className="news-reader-lead">{excerpt}</p>}
        <AnimatePresence mode="popLayout">
          {loading && <motion.div key="reading" className="news-reader-loading" role="status" aria-label={t("Loading article…")}
            initial={{ opacity: 0 }} animate={{ opacity: 1, transition: { delay: .3, duration: reduced ? 0 : .24 } }}
            exit={{ opacity: 0, transition: { duration: reduced ? 0 : .14 } }}>
            <ReadingAster reduced={!!reduced} />
          </motion.div>}
        </AnimatePresence>
        {!loading && (publisherOnly || content?.saved || unavailable || summaryOnly) && <p className="news-reader-status" role="status">
          {t(publisherOnly ? "The full article is available on the publisher’s site" : content?.saved ? "Showing a saved copy of this article" : summaryOnly
            ? "Only part of the article is available in the reader" : "Article unavailable in the reader")}
        </p>}
        {blocks.map((block, index) => {
          if (block.kind === "paragraph") return <p key={index}>{block.text}</p>;
          if (block.kind === "heading") return <h2 key={index}>{block.text}</h2>;
          if (block.kind === "quote") return <blockquote key={index}>{block.text}</blockquote>;
          if (block.kind === "list") {
            const List = block.ordered ? "ol" : "ul";
            return <List key={index} className="news-reader-list">{block.items.map((item, position) => <li key={position}>{item}</li>)}</List>;
          }
          if (block.kind === "image") return index === repeatedImage ? null : <figure className="news-reader-image" key={index}>
            <img src={block.url} alt={block.alt ?? ""} loading="lazy" decoding="async" />
            {block.caption && <figcaption>{block.caption}</figcaption>}
          </figure>;
          const place = ++mediaIndex;
          const provider = providerLabel[block.provider];
          const social = block.provider === "instagram" || block.provider === "x";
          const Preview = block.provider === "instagram" ? InstagramPost : XPost;
          if (block.provider === "video") {
            const key = block.embedUrl ?? block.url;
            return <figure key={key} className={`news-embed is-video${focused === place ? " is-focused" : ""}${activePlayer === key ? " is-playing" : ""}`}
              data-news-embed={place} tabIndex={0} onFocus={() => setFocused(place)} onClick={() => setFocused(place)}>
              <figcaption>{block.title ?? provider}</figcaption>
              <NewsPlayer post={block} active={!fullscreen && activePlayer === key} onStart={() => startPlayer(place)}
                onState={(playing) => setNewsMediaPlaying(article.url + ":file:" + place, playing)} />
            </figure>;
          }
          return <figure key={block.url} className={`news-embed is-${block.provider}${focused === place ? " is-focused" : ""}`}
            data-news-embed={place} data-news-social={social ? block.url : undefined} tabIndex={0}
            aria-label={block.youtubeId ? provider : undefined}
            onFocus={() => setFocused(place)} onClick={() => setFocused(place)}
            onPointerEnter={block.youtubeId ? (event) => { if (event.pointerType === "mouse") setFocused(place); } : undefined}>
            {!block.youtubeId && <figcaption>{provider}</figcaption>}
            {social ? <Preview post={block} active={!fullscreen && (activeSocial.has(block.url) || focused === place)}
              failed={failedSocial.has(block.url)} onFailure={failSocial} />
              : block.youtubeId && block.embedUrl ? <ArticleYouTube post={block} expanded={fullscreen?.url === block.url}
                onBack={closeFullscreen} onToggle={() => controlVideo(place, "toggle")} />
              : block.embedUrl ? <iframe src={block.embedUrl} title={provider} loading="lazy" tabIndex={-1}
                allow="autoplay; encrypted-media; picture-in-picture; fullscreen" allowFullScreen
                referrerPolicy="strict-origin-when-cross-origin" sandbox="allow-scripts allow-same-origin allow-presentation" />
              : block.excerpt && <blockquote>{block.excerpt}</blockquote>}
          </figure>;
        })}
        {offerOriginal && <SetupAction compact className="news-reader-original" onFocus={() => setFocused(-1)}
          onClick={() => openUrl(article.url)}>{t("Open original article")}</SetupAction>}
        </div>
      </article>
    </SetupScroll>
  </motion.section>;
  return <><span hidden ref={placeReader} />{shell && createPortal(reader, shell)}</>;
}
