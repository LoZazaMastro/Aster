import type { Art } from "../types";
import { GameName } from "./GameName";
import { Img } from "./Img";
import "./game-hero.css";

type Composition = {
  mark: "off" | "logo" | "title";
  x: number;
  y: number;
  width: number;
  opacity: number;
  shadow: boolean;
};

declare module "../types" {
  interface AsterSettings {
    heroComposition?: Record<string, Composition>;
  }
}

export function GameHeroMark({ composition, art, title }: { composition: Composition; art: Art; title: string }) {
  if (composition.mark === "off") return null;
  const titleMark = <GameName name={title} />;
  return <span aria-hidden="true" className={`aster-hero-mark${composition.shadow ? " with-shadow" : ""}`} style={{
    left: composition.x + "%",
    top: composition.y + "%",
    width: composition.width + "%",
    opacity: composition.opacity / 100,
  }}>
    {composition.mark === "logo" ? <Img srcs={art.logo} trim fallback={titleMark} /> : titleMark}
  </span>;
}
