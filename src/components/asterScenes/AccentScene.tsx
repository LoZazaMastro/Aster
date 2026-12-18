import { useEffect, useRef, useState } from "react";
import { useDirect, type SceneProps } from "./director";

/**
 * Accent colour: the colours themselves are the scene (a carousel through the eye, drawn by the
 * host). Aster holds its gaze straight so the new colour lands in the middle, and smiles once
 * it has clicked into place.
 */
export function AccentScene({ reduced, accent }: SceneProps & { accent: string }) {
  const [smile, setSmile] = useState(false);
  const first = useRef(true);
  useEffect(() => {
    if (first.current) { first.current = false; return; }
    if (reduced) return;
    let rest = 0;
    const start = window.setTimeout(() => {
      setSmile(true);
      rest = window.setTimeout(() => setSmile(false), 900);
    }, 420);
    return () => { window.clearTimeout(start); window.clearTimeout(rest); };
  }, [accent, reduced]);
  useDirect(smile ? { mood: "happy" } : { mood: "look", look: { x: 0, y: 0 } });
  return null;
}
