import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "@fontsource-variable/google-sans-flex/opsz.css";
import "./design/tokens.css";
import "./styles.css";
import "./aster.css";
// The Aster UI component layer is global: shared controls (.switch, focus) are drawn by it on every screen.
import "./design/aster-ui.css";
import "./cover-life.css";
import { App } from "./App";
import { api } from "./api";
import { startupMark } from "./startupTrace";
import { watchSurfaces } from "./surfaceMarks";

// Chromium reports a skipped ResizeObserver delivery as a window error each time it happens: it is
// harmless, and logging every one costs a native call and a file write. Anything else that repeats
// is logged once every five seconds.
const lastLogged = new Map<string, number>();
function logOnce(text: string) {
  if (text.includes("ResizeObserver loop")) return;
  const now = Date.now();
  if (now - (lastLogged.get(text) ?? 0) < 5000) return;
  if (lastLogged.size > 200) lastLogged.clear();
  lastLogged.set(text, now);
  api.log("error", text);
}
window.addEventListener("error", (e) => logOnce(`${e.message} at ${e.filename}:${e.lineno}`));
window.addEventListener("unhandledrejection", (e) => logOnce(`unhandled: ${e.reason}`));

// A launcher has no use for the browser's context menu.
window.addEventListener("contextmenu", (e) => e.preventDefault());

// Every window has its own page, so each one keeps its own marks.
watchSurfaces();

const root = createRoot(document.getElementById("root")!);
if (new URLSearchParams(location.search).get("overlay") === "external-keyboard") {
  document.documentElement.classList.add("aster-external-keyboard-window");
  void import("./components/ExternalKeyboard").then(({ ExternalKeyboard }) => root.render(<ExternalKeyboard />));
} else if (new URLSearchParams(location.search).get("overlay") === "notice") {
  document.documentElement.classList.add("aster-notice-window");
  void import("./components/NoticeOverlay").then(({ NoticeOverlay }) => root.render(<NoticeOverlay />));
} else if (new URLSearchParams(location.search).get("overlay") === "app-hints") {
  document.documentElement.classList.add("aster-app-hints-window");
  void import("./components/AppHints").then(({ AppHints }) => root.render(<AppHints />));
} else {
  startupMark("module-ready");
  root.render(<StrictMode><App /></StrictMode>);
}
