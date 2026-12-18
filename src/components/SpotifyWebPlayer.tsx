import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { t } from "../i18n";

let layout = Promise.resolve();
type PanelBounds = { x: number; y: number; width: number; height: number };
function position(bounds: PanelBounds | null) {
  const result = layout.then(() => invoke<void>("spotify_web_panel", { bounds }));
  layout = result.catch(() => {});
  return result;
}
export function SpotifyWebPlayer({ active }: { active: boolean }) {
  const host = useRef<HTMLDivElement>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    const element = host.current;
    if (!active || !element) return;
    let live = true;
    let frame = 0;
    const measure = () => {
      const { x, y, width, height } = element.getBoundingClientRect();
      if (width < 100 || height < 100) return;
      void position({ x, y, width, height }).then(() => { if (live) setFailed(false); }, () => { if (live) setFailed(true); });
    };
    const resize = new ResizeObserver(() => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(measure);
    });
    resize.observe(element);
    measure();
    return () => { live = false; resize.disconnect(); cancelAnimationFrame(frame); void position(null).catch(() => {}); };
  }, [active]);
  return <div ref={host} className="spotify-web-player" style={{ flex: "1 1 auto", minHeight: "50vh", width: "100%" }} role="region" aria-label="Spotify">
    {failed && <p role="status">{t("Could not load Spotify")}</p>}
  </div>;
}
