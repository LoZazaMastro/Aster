import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useEffect, useState, type Ref } from "react";
import { FitTitle } from "./FitTitle";
import "./music-home-hero.css";

export type MusicHeroItem = {
  key: string;
  /** Section the item belongs to, shown above the title (e.g. "Recently played"). */
  kicker?: string;
  title: string;
  subtitle?: string;
  description?: string;
  image?: string | null;
  portrait?: boolean;
};

const ease = [.2, .7, .2, 1] as const;

/** Loads an image at full size before showing it. While the next picture loads, the previous
 *  one fades away rather than standing in for it, so the backdrop never shows the wrong
 *  record or a half-loaded picture. */
export function useMusicHomeImage(source?: string | null) {
  const [result, setResult] = useState<{ source: string; image?: string }>();
  useEffect(() => {
    if (!source) return;
    let current = true;
    const image = new Image();
    image.decoding = "async";
    const finish = (ready?: string) => { if (current) setResult({ source, image: ready }); };
    image.onload = () => {
      if (!current) return;
      if (image.naturalWidth <= 8) { finish(); return; }
      // Decoded off the main thread before it is shown, so the fade-in doesn't stutter.
      void image.decode().then(() => finish(source), () => finish());
    };
    image.onerror = () => finish();
    image.src = source;
    return () => { current = false; };
  }, [source]);
  return source && result?.source === source ? result : undefined;
}

/**
 * The picture layers behind a Music Home without a player, shared by the local and the
 * Spotify Home so both frame their pictures the same way: the picture in the top-right
 * area (cropped to fill, a little above centre, higher for portraits), fading into the page
 * on the left and at the bottom, over a blurred wash of itself, with the shade that keeps
 * the title readable. `image` is a picture that is already decoded at full size; while
 * `waiting`, the loading waves run where it will appear.
 */
export function MusicHomeBackdropFrame({ image, portrait, soft, waiting, visible, itemKey, className = "", detail, frameRef }: {
  image?: string; portrait?: boolean;
  /** The card the picture belongs to (data-item on its layer, for tests and diagnostics). */
  itemKey?: string;
  /** A picture too small to be drawn sharp at this size: only its blurred wash is shown. */
  soft?: boolean;
  waiting: boolean; visible: boolean; className?: string;
  detail?: "artist" | "background" | "cover";
  frameRef?: Ref<HTMLDivElement>;
}) {
  const reduce = useReducedMotion();
  return <motion.div ref={frameRef} className={"music-home-hero-backdrop " + className} aria-hidden="true"
    data-shown={visible || undefined} data-backdrop={detail} data-collection={detail === "artist" ? "artist" : detail ? "remote" : undefined}
    initial={false} animate={{ opacity: visible ? 1 : 0 }} transition={{ duration: reduce ? 0 : .5, ease }}>
    <AnimatePresence initial={false}>
      {image && <motion.div key={image} className={"music-home-hero-art" + (detail ? " music-bp-artist-background" : "")}
        data-item={itemKey} data-portrait={portrait || undefined} data-soft={soft || undefined} data-backdrop={detail}
        initial={{ opacity: 0, y: reduce ? 0 : 8 }} animate={{ opacity: 1, y: 0 }} exit={{ opacity: 0 }}
        transition={{ duration: reduce ? 0 : .28, ease: [.333, 0, .667, 1] }}>
        <img className="music-home-hero-wash" src={image} alt="" draggable={false} />
        <img className="music-home-hero-image" src={image} alt="" draggable={false} />
      </motion.div>}
    </AnimatePresence>
    <span className="music-home-hero-wait" data-waiting={waiting || undefined} />
    <span className="music-home-hero-shade" />
  </motion.div>;
}

/** Title block of the selected card, at the top of the Music Home without a player. */
export function MusicHomeHero({ item, visible }: { item?: MusicHeroItem; visible: boolean }) {
  const reduce = useReducedMotion();
  return <motion.section className="music-home-hero" aria-live="polite" aria-hidden={!visible}
    initial={false} animate={visible ? { opacity: 1, height: "auto" } : { opacity: 0, height: 0 }}
    transition={{ duration: reduce ? 0 : .5, ease }}>
    <AnimatePresence mode="wait" initial={false}>
      {item && <motion.div key={item.key} className="music-home-hero-text"
        initial={{ opacity: 0, y: reduce ? 0 : 14 }} animate={{ opacity: 1, y: 0 }} exit={{ opacity: 0, y: reduce ? 0 : -8 }}
        transition={{ duration: reduce ? 0 : .26, ease: "easeOut" }}>
        {item.kicker && <p className="music-home-hero-kicker">{item.kicker}</p>}
        <FitTitle text={item.title} />
        {item.subtitle && <p className="music-home-hero-subtitle">{item.subtitle}</p>}
        {item.description && <p className="music-home-hero-description">{item.description}</p>}
      </motion.div>}
    </AnimatePresence>
  </motion.section>;
}

/** Shows or hides the player with the same motion as the hero, never abruptly. */
export function MusicHomePlayerSlot({ visible, children }: { visible: boolean; children: React.ReactNode }) {
  const reduce = useReducedMotion();
  return <AnimatePresence initial={false}>
    {visible && <motion.div key="player" className="music-home-player-slot"
      initial={{ opacity: 0, height: 0, y: reduce ? 0 : -12 }} animate={{ opacity: 1, height: "auto", y: 0 }}
      exit={{ opacity: 0, height: 0, y: reduce ? 0 : -12 }} transition={{ duration: reduce ? 0 : .45, ease }}>
      {children}
    </motion.div>}
  </AnimatePresence>;
}
