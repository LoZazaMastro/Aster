/** The wave under a click; `secondary` (right button) is the same wave in Aster's warm accent. */
export function showPointerRipple(x: number, y: number, secondary = false) {
  if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
  if (document.querySelector(".app > .launch-fade, [data-hide-launch-pointer]")) return;
  const ripple = document.createElement("span");
  ripple.className = secondary ? "aster-pointer-ripple is-secondary" : "aster-pointer-ripple";
  ripple.setAttribute("aria-hidden", "true");
  ripple.style.left = x + "px";
  ripple.style.top = y + "px";
  document.body.appendChild(ripple);
  window.setTimeout(() => ripple.remove(), 760);
}
