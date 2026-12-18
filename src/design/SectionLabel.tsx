import type { ReactNode } from "react";

/** The spur: the stem of the «a» with its 12° cut, used as a quiet marker. */
export function Stem({ accent = false, className = "" }: { accent?: boolean; className?: string }) {
  return <span aria-hidden="true" className={`ui-stem${accent ? " is-accent" : ""}${className ? " " + className : ""}`} />;
}

/** Eyebrow heading for a group of rows or a card: uppercase, tracked, led by the stem. */
export function SectionLabel({ children, as: Tag = "h2", className = "", id }: { children: ReactNode; as?: "h2" | "h3" | "p"; className?: string; id?: string }) {
  return <Tag id={id} className={`ui-eyebrow${className ? " " + className : ""}`}>{children}</Tag>;
}
