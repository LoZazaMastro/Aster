import "./setup-check.css";

export function CheckGlyph() {
  return <svg className="aster-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor"
    strokeWidth="2.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    <path d="m5 12 4 4 10-10" />
  </svg>;
}

export function SetupCheck({ checked }: { checked: boolean }) {
  return <span className={"setup-check" + (checked ? " is-checked" : "")} aria-hidden="true">
    {checked && <CheckGlyph />}
  </span>;
}
