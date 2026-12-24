import { AsterIcon } from "./AsterIcon";
import { useEffect, useRef, useState } from "react";
import rpcs3 from "../assets/rpcs3.svg";

const files = import.meta.glob<string>("../assets/emulator-marks/*", { eager: true, import: "default", query: "?url" });
const sources: Record<string, string> = { rpcs3 };
for (const [file, url] of Object.entries(files)) {
  const match = /\/([a-z0-9]+)\.(?:png|ico|svg)$/.exec(file);
  if (match) sources[match[1]] = url;
}

/** The logo's address, for a notice about that emulator. */
export const emulatorMarkSource = (preset: string): string | undefined => sources[preset];

export function EmulatorMark({ preset }: { preset: string }) {
  const source = sources[preset];
  const [unavailable, setUnavailable] = useState<string>();
  // The list fades each mark in once it is decoded (emulator-profiles.css). Andrea, 9 Dec (141): nothing
  // set «is-loaded», so every mark stayed invisible.
  const [loaded, setLoaded] = useState<string>();
  const image = useRef<HTMLImageElement>(null);
  useEffect(() => {
    const node = image.current;
    if (node?.complete && node.naturalWidth) setLoaded(source);
  }, [source]);
  const icon = <AsterIcon name="emulator" />;
  return <span className="emulator-mark" data-emulator-mark={preset} aria-hidden="true">
    {source && unavailable !== source
      ? <img ref={image} src={source} alt="" draggable={false} className={loaded === source ? "is-loaded" : undefined}
        onLoad={() => setLoaded(source)} onError={() => setUnavailable(source)} />
      : icon}
  </span>;
}
