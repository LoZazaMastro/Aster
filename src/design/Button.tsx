import type { ComponentPropsWithRef, ReactNode } from "react";

export type ButtonVariant = "text" | "tonal" | "icon";

type Props = ComponentPropsWithRef<"button"> & {
  /** text: icon + label with the line of light (default) · tonal: contained, swaps to ink on focus · icon: squircle key, needs aria-label. */
  variant?: ButtonVariant;
  size?: "md" | "lg";
  icon?: ReactNode;
  /** Controller focus, owned by the screen's input handler. */
  focused?: boolean;
  /** The current choice in a set (tab, filter, option). */
  selected?: boolean;
  /** Destructive: arm on the first A, act on the second. */
  danger?: boolean;
  armed?: boolean;
};

/** Aster UI action. Labels come from t(); an icon-only button must pass aria-label. */
export function Button({ variant = "text", size = "md", icon, focused, selected, danger, armed, className = "", type = "button", children, ...props }: Props) {
  const classes = ["ui-button", `is-${variant}`, size === "lg" && "is-lg", focused && "is-focused", selected && "is-selected",
    danger && "is-danger", armed && "is-armed", className].filter(Boolean).join(" ");
  return <button type={type} className={classes} {...props}>
    {icon && <span className="ui-button-icon" aria-hidden="true">{icon}</span>}
    {variant !== "icon" && children}
  </button>;
}
