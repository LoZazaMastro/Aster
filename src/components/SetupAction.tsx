import type { ComponentPropsWithRef } from "react";

type Props = ComponentPropsWithRef<"button"> & { compact?: boolean; focused?: boolean };

export function SetupAction({ compact = false, focused = false, className = "", type = "button", ...props }: Props) {
  return <button type={type}
    className={`setup-action ${compact ? "" : "setup-text-action"} ${focused ? "is-focused" : ""} ${className}`.trim()}
    {...props} />;
}
