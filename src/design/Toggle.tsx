import type { ComponentPropsWithRef } from "react";

/** Visual only, for a row that is itself the switch (role="switch" + aria-checked on the row). */
export function ToggleMark({ on }: { on: boolean }) {
  return <span aria-hidden="true" className={`ui-toggle${on ? " is-on" : ""}`}><span /></span>;
}

type Props = Omit<ComponentPropsWithRef<"button">, "onChange"> & { checked: boolean; label: string; focused?: boolean; onChange: (next: boolean) => void };

/** A standalone switch. Prefer a whole row as the switch in lists (see ToggleMark). */
export function Toggle({ checked, label, focused, onChange, className = "", ...props }: Props) {
  return <button type="button" role="switch" aria-checked={checked} aria-label={label}
    className={`ui-toggle ui-focusable${checked ? " is-on" : ""}${focused ? " is-focused" : ""}${className ? " " + className : ""}`}
    onClick={() => onChange(!checked)} {...props}><span /></button>;
}
