import { useId } from "react";
import brand from "../assets/store-amazon.png";

export function AmazonGamesIcon() {
  const id = useId();
  const filter = id + "-alpha";
  const mask = id + "-mark";
  return (
    <svg className="source-icon" style={{ color: "var(--ink)" }} viewBox="18 82 220 111" aria-hidden="true">
      <defs>
        <filter id={filter} colorInterpolationFilters="sRGB">
          <feColorMatrix type="matrix" values="0 0 0 0 0  0 0 0 0 0  0 0 0 0 0  1.12 0 0 0 -.060" />
        </filter>
        <mask id={mask} x="18" y="82" width="220" height="111" maskUnits="userSpaceOnUse" style={{ maskType: "alpha" }}>
          <image href={brand} width="256" height="256" filter={`url(#${filter})`} />
        </mask>
      </defs>
      <rect x="18" y="82" width="220" height="111" fill="currentColor" mask={`url(#${mask})`} />
    </svg>
  );
}
