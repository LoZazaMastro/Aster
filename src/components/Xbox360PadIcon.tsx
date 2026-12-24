import type { ReactNode } from "react";
import { xboxMark } from "../xboxMark";

/** The Xbox mark, the same size in both icons below: only the Xbox 360 one has the ring around it. */
const MARK = <path d={xboxMark} transform="translate(3.24 3.24) scale(0.73)" fill="currentColor" stroke="none" />;

const icon = (content: ReactNode) => <svg className="aster-icon" aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor"
  strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round">{content}</svg>;

/** The Xbox One controller, at the size and stroke of Settings' own row icons. */
export const XboxOneIcon = () => icon(MARK);

/** The Xbox 360 controller: the mark inside the console's ring of four lights. */
export const Xbox360Icon = () => icon(<>
  {MARK}
  <path d="M22.564 14.245A10.8 10.8 0 0 1 14.245 22.564" strokeWidth="1.4" />
  <path d="M9.755 22.564A10.8 10.8 0 0 1 1.436 14.245" strokeWidth="1.4" />
  <path d="M1.436 9.755A10.8 10.8 0 0 1 9.755 1.436" strokeWidth="1.4" />
  <path d="M14.245 1.436A10.8 10.8 0 0 1 22.564 9.755" strokeWidth="1.4" />
</>);
