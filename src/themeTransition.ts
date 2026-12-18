import { flushSync } from "react-dom";
import "./theme-transition.css";

let running: ViewTransition | undefined;

/** Paint the previous theme while the new theme is revealed across the entire shell.
 *  "sweep" reveals it from right to left; "fade" dissolves it in place, with no movement. */
export async function transitionTheme<T>(update: () => T, style: "sweep" | "fade" = "sweep"): Promise<Awaited<T>> {
  if (document.hidden || !document.startViewTransition || matchMedia("(prefers-reduced-motion: reduce)").matches) {
    return await update();
  }

  running?.skipTransition();
  const root = document.documentElement;
  root.classList.add("is-theme-sweeping");
  root.classList.toggle("is-theme-fading", style === "fade");
  return new Promise<Awaited<T>>((resolve, reject) => {
    const animation = document.startViewTransition(() => {
      try {
        flushSync(() => { void Promise.resolve(update()).then(resolve, reject); });
      } catch (error) {
        reject(error);
      }
    });
    running = animation;
    void animation.ready.catch(() => {});
    const finish = () => {
      if (running !== animation) return;
      running = undefined;
      root.classList.remove("is-theme-sweeping", "is-theme-fading");
    };
    void animation.finished.then(finish, finish);
  });
}