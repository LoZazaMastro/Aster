import { backdropDismiss } from "./backdropDismiss";
import { useEffect, useId, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { motion, useIsPresent, useReducedMotion } from "motion/react";
import { IidbLogo } from "./IidbLogo";
import { t } from "../i18n";
import { Layer, useInput } from "../input";
import { ease } from "../motion";
import { useHints, type Hint } from "./Hints";
import { Img } from "./Img";
import "./artwork-preview.css";

export type ArtworkPreviewImage = {
  sources: string[];
  source?: string;
  author?: string;
  notes?: string;
  dimensions?: { width: number; height: number };
  hero?: boolean;
};

export function artworkAuthor(name?: string) {
  return name?.trim() || t("Author not specified");
}

function artworkNotes(value?: string) {
  return value?.replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/^(?:[ \t]{0,3})(?:#{1,6}|>)\s+/gm, "")
    .replace(/\*\*|__|~~|`/g, "").trim();
}

export type ArtworkPreviewAction = { button: "x" | "y"; label: string; run: () => void };

export function ArtworkPreview({ image, onClose, onApply, actions = [] }: {
  image: ArtworkPreviewImage;
  onClose: () => void;
  onApply?: () => void;
  /** Extra commands shown with the hints, such as using the image as another kind of cover. */
  actions?: readonly ArtworkPreviewAction[];
}) {
  const reduced = useReducedMotion();
  const present = useIsPresent();
  const title = useId();
  const apply = useRef<HTMLButtonElement>(null);
  const dialog = useRef<HTMLElement>(null);
  const facts = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState(image.dimensions);
  const notes = artworkNotes(image.notes);
  const priority = Layer.modal + 6;

  useEffect(() => { (apply.current ?? dialog.current)?.focus({ preventScroll: true }); }, []);
  useInput((action) => {
    if (action === "b" || action === "menu") return onClose();
    if (action === "a") return onApply ? onApply() : "silent";
    const extra = actions.find(({ button }) => button === action);
    if (extra) return extra.run();
    if (action === "up" || action === "down") {
      const area = facts.current;
      if (area && area.scrollHeight > area.clientHeight + 1) {
        area.scrollBy({ top: (action === "up" ? -1 : 1) * area.clientHeight * .65, behavior: reduced ? "instant" : "smooth" });
        return;
      }
      return "edge";
    }
    return "silent";
  }, priority, present);
  const hints: Hint[] = [...actions.map(({ button, label }): Hint => [button, label]),
    ...(onApply ? [["a", "Select"]] as Hint[] : []), ["b", "Back"]];
  useHints(hints, priority, present);

  return createPortal(<motion.div className="artwork-preview-overlay" inert={!present}
    initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: reduced ? 0 : .18, ease }}
    {...backdropDismiss(onClose)}>
    <motion.section ref={dialog} tabIndex={-1} className="artwork-preview" role="dialog" aria-modal="true" aria-labelledby={title}
      initial={reduced ? false : { y: 12, scale: .99 }} animate={{ y: 0, scale: 1 }}
      exit={reduced ? undefined : { y: 7, scale: .995 }} transition={{ duration: reduced ? 0 : .22, ease }}>
      <header className="artwork-preview-header">
        <h2 id={title}>{t("Artwork preview")}</h2>
      </header>
      <div className="artwork-preview-body">
        <div className="artwork-preview-media">
          <Img srcs={image.sources} className="artwork-preview-image" hero={image.hero || undefined}
            onLoad={(_src, loaded) => { if (image.hero || !image.dimensions) setSize(loaded); }}
            fallback={<p role="status">{t("Image unavailable")}</p>} />
        </div>
        <div className="artwork-preview-details">
          <div ref={facts} className="artwork-preview-facts">
            <dl>
              {image.source && <div><dt>{t("Source")}</dt><dd>{image.source === "iiDB" ? <IidbLogo label="iiDB" /> : image.source}</dd></div>}
              <div><dt>{t("Dimensions")}</dt><dd>{size ? `${size.width} × ${size.height} px` : t("Dimensions not specified")}</dd></div>
              {image.author && <div><dt>{t("Author")}</dt><dd>{image.author}</dd></div>}
            </dl>
            {notes && <div className="artwork-preview-notes"><h3>{t("Notes")}</h3><p>{notes}</p></div>}
          </div>
          {onApply && <button ref={apply} type="button" className="setting artwork-preview-apply" onClick={onApply}>{t("Use artwork")}</button>}
        </div>
      </div>
    </motion.section>
  </motion.div>, document.querySelector(".app") ?? document.body);
}
