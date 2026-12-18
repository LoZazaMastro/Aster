import { useEffect, useRef, useState } from "react";
import { isTauri, toSrc } from "../api";
import { invoke } from "../asterApi";

/**
 * Famous games of different consoles, with their European boxes as LaunchBox has them, read from
 * LaunchBox's own image server as the step opens (Andrea, 9 Dec). Each box keeps its console's shape:
 * measured on these files, PS3 0.87, Switch 0.62, PS2 0.70, PSP 0.58, Mega Drive 0.73, Nintendo 64
 * 1.37 and Super Nintendo 1.45 wide for each unit of height. The square example is the same game's IGN
 * square cover, as the library shows it (request 150: never a crop of the box).
 */
const EXAMPLES = [
  { console: "ps3", title: "The Last of Us", file: "r2_1fdc430c-6aa6-4819-9f30-71d225a1faee.jpg" },
  { console: "n64", title: "Super Mario 64", file: "fd86df10-543a-457a-8b6a-20719d2b47f5.jpg" },
  { console: "switch", title: "Super Mario Odyssey", file: "6729485f-ae47-4915-8dd7-2b1584050d4b.jpg" },
  { console: "ps2", title: "God of War", file: "1eb1fea8-f413-4230-b345-be82db7af44b.jpg" },
  { console: "snes", title: "Super Mario World", file: "26001864-a123-4d4c-a771-77ac7cf02641.jpg" },
  { console: "psp", title: "God of War: Chains of Olympus", file: "r2_35ef642e-7f44-4dcb-883d-838097a908f2.jpg" },
  { console: "mega-drive", title: "Sonic the Hedgehog", file: "22895a70-b7e6-41da-bca4-d6d184405e74.jpg" },
] as const;
const IMAGE_ROOT = "https://images.launchbox-app.com/";
/** How long each box stays, cross-fade included: one picture every 1.5 s (Andrea, 16 Dec). */
const TURN_MS = 1500;

type Example = (typeof EXAMPLES)[number] & { src: string; square: string };

async function decoded(src: string) {
  const image = new Image();
  image.decoding = "async";
  image.src = src;
  await image.decode();
  return image.src;
}

/** The games whose box and IGN square cover both arrived and decoded, in their order, and the one shown now. */
export function useLaunchBoxExamples(active: boolean) {
  const [ready, setReady] = useState<Example[]>([]);
  const [turn, setTurn] = useState(0);
  const found = useRef<Array<Example | undefined>>([]);
  const complete = useRef(false);
  useEffect(() => {
    if (!active || complete.current) return;
    let current = true;
    // A pair shows only once both pictures are decoded: no picture arrives in pieces, and the two choices
    // always show the same game.
    void Promise.all(EXAMPLES.map(async (example, order) => {
      if (found.current[order]) return;
      try {
        const squarePath = isTauri ? await invoke<string | null>("emulation_square_example", { title: example.title, console: example.console }) : null;
        if (!squarePath) return;
        const [src, square] = await Promise.all([decoded(IMAGE_ROOT + example.file), decoded(toSrc(squarePath))]);
        if (!current) return;
        found.current[order] = { ...example, src, square };
        setReady(found.current.filter((item): item is Example => item !== undefined));
      } catch { /* this game is left out of the examples */ }
    })).then(() => { if (current) complete.current = true; });
    return () => { current = false; };
  }, [active]);
  useEffect(() => {
    if (!active || ready.length < 2) return;
    const timer = window.setInterval(() => setTurn((value) => value + 1), TURN_MS);
    return () => window.clearInterval(timer);
  }, [active, ready.length]);
  return { examples: ready, shown: ready.length ? turn % ready.length : -1 };
}

/**
 * One choice's picture: the covers stacked, the one shown at full opacity, the others faded out.
 * "original": each box whole, in its own shape, standing on the stage's floor. "square": the same game's
 * IGN square cover.
 */
export function EmulationCoverStage({ shape, examples, shown }: { shape: "original" | "square"; examples: Example[]; shown: number }) {
  return <span className="setup-emulation-cover" data-cover-shape={shape} aria-hidden="true">
    <span className="setup-emulation-cover-stage">
      {examples.map((example, index) => <img key={example.file} src={shape === "square" ? example.square : example.src} alt="" draggable={false}
        className={index === shown ? "is-shown" : undefined} />)}
    </span>
  </span>;
}
