import { useRef, useState } from "react";
import { motion, useReducedMotion } from "motion/react";
import { patchAster } from "../aster";
import { useScrollFocus } from "../hooks";
import { errorText, t } from "../i18n";
import { Layer, useInput } from "../input";
import { toast, useStore } from "../store";
import type { Game, HeroMode } from "../types";
import { AsterIcon } from "./AsterIcon";
import { GameWorkspace } from "./GameWorkspace";
import { useHints } from "./Hints";
import { Img } from "./Img";

const layouts: { mode?: HeroMode; label: string; icon: string; id: string }[] = [
  { label: "Use interface setting", icon: "layoutDefault", id: "hero" },
  { mode: "fit", label: "Wide · fit", icon: "layoutWide", id: "hero-fit" },
  { mode: "full", label: "Full screen", icon: "layoutFull", id: "hero-full" },
];

export function GamePersonalization({ game, onClose }: { game: Game; onClose: () => void }) {
  const selected = useStore((s) => s.settings?.aster?.heroByGame?.[game.id]);
  // Andrea, 9 Dec: no general choice in Settings any more; every background is wide unless a game picks otherwise.
  const general = "fit";
  const [focused, setFocused] = useState(() => Math.max(0, layouts.findIndex(({ mode }) => mode === selected)));
  const viewport = useRef<HTMLDivElement>(null);
  const preview = selected ?? general;
  const reduced = useReducedMotion();
  useScrollFocus(viewport, focused);

  const changeMode = (mode: HeroMode | undefined) => {
    if (mode === selected) return;
    const all = { ...useStore.getState().settings?.aster?.heroByGame };
    if (mode) all[game.id] = mode;
    else delete all[game.id];
    void patchAster({ heroByGame: all }).catch((error) => toast(errorText(error), "warn"));
  };
  useInput((button) => {
    if (button === "b") return onClose();
    if (button === "a") return changeMode(layouts[focused].mode);
    if (button === "left" || button === "right") {
      const next = focused + (button === "left" ? -1 : 1);
      if (!layouts[next]) return "edge";
      setFocused(next);
      return;
    }
    return "silent";
  }, Layer.modal);
  useHints([["a", "Select"], ["b", "Back"]], Layer.modal);

  return <GameWorkspace game={game} className="game-personalization" title={t("Background layout")}>
    <div className="game-personalization-layout" ref={viewport}>
      {(game.art.hero.length > 0 || game.art.cover.length > 0) &&
        <div className="game-personalization-art">
          <motion.div key={preview} className={"game-personalization-preview " + preview}
            initial={reduced ? false : { opacity: 0 }} animate={{ opacity: 1 }} transition={{ duration: .22 }}>
            <Img srcs={game.art.hero} hero fallback={<Img srcs={game.art.cover} />} />
          </motion.div>
        </div>}
      <div className="game-personalization-actions">
        <div className="game-personalization-cards">
          {layouts.map((entry, index) => <button key={entry.id} type="button"
            className={"setting game-layout-card" + (index === focused ? " is-focused" : "")}
            aria-pressed={entry.mode === selected} data-guide-target={"row-" + entry.id}
            onFocus={() => setFocused(index)} onClick={() => { setFocused(index); changeMode(entry.mode); }}>
            <AsterIcon name={entry.icon} />
            <span>{t(entry.label)}</span>
          </button>)}
        </div>
      </div>
    </div>
  </GameWorkspace>;
}
