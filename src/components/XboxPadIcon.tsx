import { xboxMark } from "../xboxMark";

/** «Use controller as Xbox One controller»: an arrow into the Xbox mark, for a 24×24 menu icon. Before it was
 *  a gamepad, the same picture as Gaming Mode. */
export const XBOX_PAD_ICON = <>
  <path d="M1.5 12h6.2M5.2 9.4l2.5 2.6-2.5 2.6" />
  <path d={xboxMark} transform="translate(9.6 5) scale(0.585)" fill="currentColor" stroke="none" />
</>;
