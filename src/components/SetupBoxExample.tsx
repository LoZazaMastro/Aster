import { useEffect, useState } from "react";
import { t } from "../i18n";
import pcPortrait from "../assets/setup-covers/wukong-portrait.jpg";
import pcSquare from "../assets/setup-covers/wukong-square.jpg";
import mario from "../assets/setup-covers/mario64-original.jpg";
import marioSquare from "../assets/setup-covers/mario64-square.jpg";
import crash from "../assets/setup-covers/crash-original.jpg";
import crashSquare from "../assets/setup-covers/crash-square.jpg";
import drake from "../assets/setup-covers/uncharted-original.jpg";
import drakeSquare from "../assets/setup-covers/uncharted-square.jpg";
import redSquare from "../assets/setup-covers/pokemon-red-square.png";
import red from "../assets/setup-covers/pokemon-red-original.png";

const examples = [
  { id: "n64", original: mario, square: marioSquare, ratio: 2100 / 1536 },
  { id: "ps1", original: crash, square: crashSquare, ratio: 1 },
  { id: "ps3", original: drake, square: drakeSquare, ratio: 800 / 933 },
  { id: "gb", original: red, square: redSquare, ratio: 1 },
];

export function useBoxExample(active: boolean) {
  const [index, setIndex] = useState(0);
  useEffect(() => {
    if (!active) return;
    const timer = window.setInterval(() => {
      if (!document.hidden) setIndex(i => (i + 1) % examples.length);
    }, 4000);
    return () => window.clearInterval(timer);
  }, [active]);
  return index;
}

export function SetupBoxExample({ square, index }: { square: boolean; index: number }) {
  const current = examples[index];
  return <span className="setup-box-pair" data-cover-game={current.id} aria-hidden="true">
    <span>
      <span className="setup-cover-shape" data-cover-shape={square ? "square" : "portrait"}>
        <img className="is-loaded" src={square ? pcSquare : pcPortrait} alt="" draggable={false} />
      </span>
      <small>PC</small>
    </span>
    <span>
      <span className="setup-cover-shape setup-box-cycle" data-cover-shape={square ? "square" : "original"}
        style={{ width: `calc(var(--box-height) * ${square ? 1 : current.ratio})` }}>
        {examples.map((game, i) => <img key={game.id} alt="" draggable={false}
          src={square ? game.square : game.original} className={index === i ? "is-loaded" : undefined} />)}
      </span>
      <small>{t("Emulation")}</small>
    </span>
  </span>;
}

