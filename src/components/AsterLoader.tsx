import { useId, type CSSProperties, type ReactNode } from "react";
import { COUNTER, COUNTER_PATH } from "../brandMark";
import { AsterEye } from "./AsterEye";
import { t } from "../i18n";
import "./aster-loader.css";

/**
 * Aster waiting. Not a spinner: the eye waits the way a person does.
 *
 *  - inline: next to a line of text, 1em tall. The micro eye (only the counter, its rim and the stem):
 *    at 16-20 px a look around would be lost, so the pupil breathes slowly and now and then the lid
 *    lowers and rises again, gently. CSS keyframes only, so one per cover costs no React work.
 *  - block:  centred in a panel, the whole «a» in AsterEye's "loading" mood (glances while waiting).
 *  - page:   centred in a whole screen, the same, larger.
 */
export type AsterLoaderVariant = "inline" | "block" | "page";

const CENTER = { x: (COUNTER.left + COUNTER.right) / 2, y: (COUNTER.top + COUNTER.bottom) / 2 };
const SOCKET = COUNTER.bottom - COUNTER.top;

export function AsterLoader({ variant = "inline", caption, label, decorative = false, size, micro, delay, className = "" }: {
  variant?: AsterLoaderVariant;
  /** Visible text: beside the eye when inline, under it otherwise. */
  caption?: ReactNode;
  /** Accessible name; defaults to «Loading…» when there's no caption. */
  label?: string;
  /** The text next to it already speaks for it: hide the loader from assistive tech. */
  decorative?: boolean;
  /** CSS height of the eye. */
  size?: string;
  /** Force the micro eye (counter only) or the whole «a»; inline defaults to micro. */
  micro?: boolean;
  /** Ms before it fades in, so a wait that ends at once never flashes it. Pages and sections use 200. */
  delay?: number;
  className?: string;
}) {
  const clip = "aster-loader-" + useId().replace(/:/g, "");
  const small = micro ?? variant === "inline";
  const style = size || delay != null
    ? { ...(size ? { "--aster-loader-size": size } : {}), ...(delay != null ? { "--aster-loader-delay": `${delay}ms` } : {}) } as CSSProperties : undefined;
  const a11y = decorative ? { "aria-hidden": true as const }
    : { role: "status", "aria-label": caption ? label : label ?? t("Loading…") };

  return <span className={`aster-loader is-${variant}${small ? " is-micro" : ""} ${className}`.trim()} style={style} {...a11y}>
    {small
      ? <svg className="aster-loader-eye" viewBox="12 13 89 84" aria-hidden="true">
        <defs>
          <clipPath id={clip}><path d={COUNTER_PATH} /></clipPath>
          <clipPath id={`${clip}-lid`}><path d={COUNTER_PATH} transform={`translate(${CENTER.x} ${CENTER.y}) scale(1.05) translate(${-CENTER.x} ${-CENTER.y})`} /></clipPath>
        </defs>
        {/* At this size the bowl of the «a» closes up: only the socket stays, with a thicker rim, and the stem. */}
        <path className="aster-loader-ink aster-loader-rim" d={COUNTER_PATH} />
        <rect className="aster-loader-ink" x={83} y={13} width={13} height={84} />
        <g clipPath={`url(#${clip})`}>
          <circle className="aster-loader-pupil" cx={CENTER.x} cy={CENTER.y} r={13} />
        </g>
        <g clipPath={`url(#${clip}-lid)`}>
          <rect className="aster-loader-lid" x={COUNTER.left - 4} y={COUNTER.top - 4} width={COUNTER.right - COUNTER.left + 8} height={4 + .56 * SOCKET} />
        </g>
      </svg>
      : <AsterEye mood="loading" className="aster-loader-eye" />}
    {caption && <span className="aster-loader-caption">{caption}</span>}
  </span>;
}
