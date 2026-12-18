import type { ComponentPropsWithRef, ReactNode } from "react";
import { SectionLabel } from "./SectionLabel";

type Props = Omit<ComponentPropsWithRef<"section">, "title"> & {
  title?: ReactNode;
  eyebrow?: ReactNode;
  /** Trailing header content: a value, a text action, a status dot. */
  aside?: ReactNode;
  /** raised: floating (popover, dialog body) · on-art: drawn over artwork, translucent, never blurred. */
  tone?: "flat" | "raised" | "on-art";
  /** The whole card is one focus target (a widget, a tile with text). */
  focusable?: boolean;
  focused?: boolean;
};

/** Aster UI card: a squircle surface that groups related content. */
export function Panel({ title, eyebrow, aside, tone = "flat", focusable, focused, className = "", children, ...props }: Props) {
  const classes = ["ui-panel", tone !== "flat" && `is-${tone}`, focusable && "is-focusable", focused && "is-focused", className].filter(Boolean).join(" ");
  return <section className={classes} {...props}>
    {(title || eyebrow || aside) && <header className="ui-panel-header">
      <div className="ui-panel-titles">
        {eyebrow && <SectionLabel as="p">{eyebrow}</SectionLabel>}
        {title && <h2 className="ui-panel-title">{title}</h2>}
      </div>
      {aside}
    </header>}
    {children}
  </section>;
}
