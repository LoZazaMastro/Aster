import "./iidb-logo.css";

export function IidbLogo({ label }: { label?: string }) {
  return <span className="iidb-logo" role={label ? "img" : undefined} aria-label={label} aria-hidden={!label || undefined} />;
}
