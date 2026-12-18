import { Component, type ReactNode } from "react";
import { api } from "../api";
import { restoreGuide } from "../asterApi";
import { t } from "../i18n";
import { Layer, useInput } from "../input";
import { toast, useStore } from "../store";

/** A second crash this soon, in ms, means going back to Home didn't help. */
const AGAIN = 5000;

function Stuck() {
  useInput(() => {
    location.reload();
  }, Layer.modal);
  return (
    <main className="home" onClick={() => location.reload()}>
      <div className="empty-state">
        <h1>{t("Aster ran into a problem")}</h1>
        <p>{t("Press any button to reload")}</p>
      </div>
    </main>
  );
}

/**
 * One tab that throws only takes itself down: the bar, the other tabs kept open and what is
 * playing stay as they are, where the shell's boundary below would build all of them again.
 * The tab is tried again the next time it is opened.
 */
export class ViewBoundary extends Component<{ selected: boolean; children: ReactNode }, { failed: boolean }> {
  state = { failed: false };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  componentDidCatch(error: Error) {
    api.log("error", `ui crash in a tab: ${error.message}`);
    // A tab prepared or kept in the background fails without a word: nothing on screen changed.
    if (!this.props.selected) return;
    // The Home has nowhere to go back to: the shell's boundary tries it again, then offers a reload.
    if (useStore.getState().view === "home") return this.setState(() => { throw error; });
    useStore.setState({ view: "home", detailsId: null, overlay: null });
    toast(t("That screen couldn't open"), "warn");
  }

  componentDidUpdate(previous: { selected: boolean }) {
    if (this.state.failed && this.props.selected && !previous.selected) this.setState({ failed: false });
  }

  render() {
    return this.state.failed ? null : this.props.children;
  }
}

/**
 * A screen that throws while rendering would otherwise blank the whole app, with no way back on
 * a handheld. This returns to Home and says so; if Home itself is what's broken, it offers a reload.
 */
export class Boundary extends Component<{ children: ReactNode }, { failed: boolean; stuck: boolean }> {
  state = { failed: false, stuck: false };
  private lastCrash = 0;

  static getDerivedStateFromError() {
    return { failed: true };
  }

  componentDidCatch(error: Error) {
    // Keep only local bundle coordinates. Never log URLs, query strings or user content from the stack.
    const frames = error.stack?.match(/[\w.-]+\.js:\d+:\d+/g)?.slice(0, 5).join(",");
    api.log("error", `ui crash: ${error.message}${frames ? " frames=" + frames : ""}`);
    // The failed tree can no longer finish its exit. Release any native
    // presentation and live previews without stealing another app's focus.
    void restoreGuide(false).catch(() => {});
    const stuck = Date.now() - this.lastCrash < AGAIN;
    this.lastCrash = Date.now();
    if (stuck) return this.setState({ stuck });
    useStore.setState({ view: "home", detailsId: null, overlay: null, launching: null });
    toast(t("That screen couldn't open"), "warn");
    this.setState({ failed: false });
  }

  render() {
    if (this.state.stuck) return <Stuck />;
    return this.state.failed ? null : this.props.children;
  }
}
