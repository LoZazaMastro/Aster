import { backdropDismiss } from "./backdropDismiss";
import { motion, useIsPresent } from "motion/react";
import { useEffect, useRef, useState } from "react";
import { activityOrigin, type ActivityOrigin } from "../activityFlights";
import { api } from "../api";
import { errorText, t } from "../i18n";
import { Layer, useInput } from "../input";
import { toast } from "../store";
import type { Edition, Editions } from "../types";
import { money } from "../util";
import { useHints } from "./Hints";

function note(edition: Edition, owned: boolean | null | undefined) {
  if (owned === undefined) return "…";
  if (owned) return t("On your account");
  return edition.price === null ? "" : money(edition.price, edition.currency);
}

/** The same list for a GOG or Steam game's DLC: its own heading, words and choice (Details.tsx). */
export type PickerUse = {
  heading: string;
  note: (edition: Edition) => string;
  /** A picture at the start of the row: a Steam DLC's header art. */
  art?: (edition: Edition) => string | null | undefined;
  /** "edge" when the choice does nothing (a DLC already installed). */
  pick: (edition: Edition, origin?: ActivityOrigin) => "edge" | void;
};

/** The row's picture. Its frame stays when the image can't load, so the names keep one column. */
function PickerArt({ src }: { src: string | null | undefined }) {
  const [failed, setFailed] = useState<string | null>(null);
  return (
    <span className="pkg-art" aria-hidden>
      {src && failed !== src && <img src={src} alt="" loading="lazy" decoding="async" draggable={false} onError={() => setFailed(src)} />}
    </span>
  );
}

/**
 * The editions of a Store game, as in the Xbox app: on the account or at their price. One on the
 * account installs the game; any other opens in the Xbox app, which is where buying happens.
 * With `use`, the same list shows a GOG game's DLC.
 */
export function EditionPicker({ found, owned, onInstall, onClose, use }: { found: Editions; owned: Record<string, boolean | null>; onInstall: (origin?: ActivityOrigin) => void; onClose: () => void; use?: PickerUse }) {
  const [at, setAt] = useState(0);
  const list = useRef<HTMLDivElement>(null);
  // A long DLC list scrolls with the focus.
  useEffect(() => { list.current?.querySelector(".pkg.is-focused")?.scrollIntoView({ block: "nearest" }); }, [at]);
  const pick = (edition: Edition, control?: Element | null) => {
    if (use) {
      const origin = activityOrigin(control);
      const result = use.pick(edition, origin);
      if (result !== "edge") onClose();
      return result;
    }
    if (owned[edition.id]) {
      const origin = activityOrigin(control);
      onClose();
      return onInstall(origin);
    }
    if (owned[edition.id] === undefined) return "edge" as const;
    api.openXboxStore(edition.id).catch((e) => toast(errorText(e), "warn"));
  };

  const present = useIsPresent();
  useInput((a) => {
    switch (a) {
      case "up":
        return at > 0 ? setAt(at - 1) : "edge";
      case "down":
        return at < found.editions.length - 1 ? setAt(at + 1) : "edge";
      case "a":
        return pick(found.editions[at], list.current?.querySelector(".pkg.is-focused"));
      case "b":
        return onClose();
      default:
        return "silent";
    }
  }, Layer.modal, present);
  useHints([["a", "Select"], ["b", "Back"]], Layer.modal, present);

  return (
    <motion.div className="prompt" {...backdropDismiss(onClose)} inert={!present}
      initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: .2 }}>
      <div className="prompt-card">
        <div className="eyebrow">{found.title}</div>
        <h2 className="pkg-title">{use?.heading ?? t("Choose an edition")}</h2>
        <div className="pkg-list" ref={list}>
          {found.editions.map((edition, n) => (
            <button
              key={edition.id}
              className={`pkg ${n === at ? "is-focused" : ""} ${owned[edition.id] ? "is-owned" : ""}`}
              onClick={(event) => {
                setAt(n);
                pick(edition, event.currentTarget);
              }}
            >
              {use?.art && <PickerArt src={use.art(edition)} />}
              <span className="pkg-name">{edition.title}</span>
              <span className="pkg-note">{use ? use.note(edition) : note(edition, owned[edition.id])}</span>
            </button>
          ))}
        </div>
      </div>
    </motion.div>
  );
}
