import { useId, type ReactNode } from "react";
import { motion, useReducedMotion } from "motion/react";
import { ease, useScreenEntry } from "../motion";
import { usePanelEntry } from "../panelMotion";
import { isGame } from "../store";
import type { Game } from "../types";
import { Img } from "./Img";
import { emulationCoverSources } from "./Cover";
import "./game-workspace.css";

export function GameWorkspace({ game, title, children, className = "", headingAction, hero = false, entryKey = title }: {
  game?: Game;
  title: string;
  children: ReactNode;
  className?: string;
  headingAction?: ReactNode;
  hero?: boolean;
  entryKey?: string | null;
}) {
  const titleId = useId();
  const frame = useScreenEntry<HTMLDivElement>(entryKey);
  const reduced = useReducedMotion();
  const animateEntry = usePanelEntry();
  const app = game && !isGame(game);
  // Andrea, 10 Dec (E38): a game's Properties and the screens under them show its square cover, PC or
  // emulated, whichever cover shape the Library uses.
  const coverClass = "game-workspace-cover is-square" + (app ? " is-app-icon" : "");
  const coverSources = !game ? [] : app
    ? [...game.art.icon, ...game.art.cover]
    : game.emulationPlatform ? emulationCoverSources(game, true)
    : [...game.art.squareCover ?? [], ...game.art.cover, ...game.art.icon];
  return <motion.section className={`game-workspace ${animateEntry ? "aster-screen-enter " : ""}${className}`} role="dialog" aria-modal="true" aria-labelledby={titleId}
    initial={false} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
    transition={{ duration: reduced ? 0 : .22, ease }}>
    {hero && game && <div className="game-workspace-art" aria-hidden="true">
      <Img srcs={game.art.hero} className="game-workspace-art-image" hero
        fallback={<Img srcs={game.art.cover} className="game-workspace-art-image" />} />
    </div>}
    <div className="game-workspace-frame" ref={frame}>
      <header className="game-workspace-header">
        <div className="game-workspace-context">
          {game && <span className={coverClass}>
            <Img srcs={coverSources} className="game-workspace-cover-image" cacheLocalCover showLoading
              fallback={<span className="game-workspace-cover-empty" aria-hidden="true">
                {app ? game.name.trim().slice(0, 1).toLocaleUpperCase() : <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round">
                  <path d="M7 8h10a3 3 0 0 1 2.9 2.3l1.5 5.2a2.1 2.1 0 0 1-3.5 2L15.7 15H8.3l-2.2 2.5a2.1 2.1 0 0 1-3.5-2l1.5-5.2A3 3 0 0 1 7 8Z" />
                  <path d="M7.5 11v3m-1.5-1.5h3m6.5 1h.01m2.5-2h.01" />
                </svg>}
              </span>} />
          </span>}
          <div className="game-workspace-heading">
            {game && <p>{game.name}</p>}
            <h1 className={game ? undefined : "page-title"} id={titleId}>{title}</h1>
          </div>
        </div>
        {headingAction && <div className="game-workspace-header-actions">{headingAction}</div>}
      </header>
      <div className="game-workspace-content">{children}</div>
    </div>
  </motion.section>;
}
