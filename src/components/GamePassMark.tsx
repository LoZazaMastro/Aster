import gamePassLogo from "../assets/game-pass.svg";
import "./game-pass-mark.css";

/** The Xbox Game Pass logo, in the colour of the text around it: where a Game Pass title shows
 *  its store (cover badge, game page, Home), in place of the Xbox mark. */
export function GamePassMark({ className = "" }: { className?: string }) {
  return <span className={`source-icon game-pass-mark ${className}`} style={{ maskImage: `url(${JSON.stringify(gamePassLogo)})` }}
    role="img" aria-label="Xbox Game Pass" />;
}
