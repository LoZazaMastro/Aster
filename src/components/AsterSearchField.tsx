import type { ComponentPropsWithRef } from "react";
import { AsterIcon } from "./AsterIcon";
import "./setup-extras.css";
import "./aster-search-field.css";

type Props = ComponentPropsWithRef<"input"> & { focused?: boolean; submit: () => void; submitLabel: string };

export function AsterSearchField({ focused, submit, submitLabel, className = "", onKeyDown, ...input }: Props) {
  return <div className={"setup-input-row aster-search-field " + className}>
    <form className="setup-input-field" onSubmit={(event) => { event.preventDefault(); submit(); }}>
      <input {...input} type="search" autoComplete="off" spellCheck={false}
        className={"prompt-input setup-input aster-keyboard-field" + (focused ? " is-focused" : "")}
        onKeyDown={(event) => {
          if (event.key === "Enter" && !event.nativeEvent.isComposing) event.stopPropagation();
          onKeyDown?.(event);
        }} />
      <button className="setup-input-icon aster-search-submit" type="submit" data-aster-search-submit disabled={input.disabled} aria-label={submitLabel}>
        <AsterIcon name="search" />
      </button>
    </form>
  </div>;
}
