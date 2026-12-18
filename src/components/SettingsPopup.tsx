import { pagePopupHost } from "../surface";
import { motion, useIsPresent, useReducedMotion } from "motion/react";
import type { ReactNode } from "react";
import { createPortal } from "react-dom";
import { Layer, useInput } from "../input";
import { ease, screenEntryDuration } from "../motion";
import { backdropDismiss } from "./backdropDismiss";
import { HintBar, type Hint } from "./Hints";
import { PanelList, type PanelRow } from "./PanelList";
import "./action-confirmation.css";
import "./store-install-dialog.css";
import "./installed-games-dialog.css";
import "./settings-popup.css";

/**
 * Andrea, 10 Dec (E79): what opens over a screen to choose or set something is a pop-up, the card of
 * «Manage installed games» (InstalledGamesDialog). Mounted inside AnimatePresence: it fades in and out once.
 *
 * Not a top-layer <dialog>: the folder picker, the text prompt and the icon picker open over it in
 * `.app`, and a modal dialog would cover them. Its pages change inside the same card, so moving
 * between them never makes the card vanish and come back.
 */
export function PopupCard({ label, heading, intro, active = true, onClose, className = "", children }: {
  label: string;
  heading?: ReactNode;
  intro?: ReactNode;
  active?: boolean;
  onClose: () => void;
  className?: string;
  children: ReactNode;
}) {
  const present = useIsPresent();
  const reduced = useReducedMotion();
  const live = present && active;
  // What's behind the pop-up gets no input during its fade out.
  useInput(() => "silent", Layer.modal, !present);
  const host = pagePopupHost();
  return createPortal(<div className={`action-confirm store-install-dialog installed-games-dialog settings-popup ${className}`.trim()}
    role="dialog" aria-modal="true" aria-label={label} inert={!present}>
    <motion.div className="action-confirm-layer" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
      transition={{ duration: reduced ? 0 : screenEntryDuration, ease }}>
      <div className="keyflow store-install-scrim" {...backdropDismiss(() => { if (live) onClose(); })}>
        <div className="keyflow-card account-card account-card-compact store-install-card installed-games-card" inert={!live} tabIndex={-1}>
          {(heading || intro) && <header className="installed-games-heading">
            {heading && <h2 className="keyflow-title">{heading}</h2>}
            {intro && <p className="keyflow-intro">{intro}</p>}
          </header>}
          {children}
        </div>
      </div>
      {live && <HintBar />}
    </motion.div>
  </div>, host);
}

/** A pop-up holding one list of Settings' rows, dropdowns and switches. `heading` is optional:
 *  Sort and filter has none, by Andrea's choice. B, Esc or a click outside close it. */
export function SettingsPopup({ label, heading, intro, rows, onClose, initialId, extraHints, active = true, className, children, listKey, onFocusRow, context, closeWithMenu }: {
  label: string;
  heading?: ReactNode;
  intro?: ReactNode;
  rows: PanelRow[];
  onClose: () => void;
  initialId?: string;
  extraHints?: readonly Hint[];
  active?: boolean;
  className?: string;
  children?: ReactNode;
  /** A new key gives the list its own focus (another page of the same pop-up); the card stays. */
  listKey?: string;
  onFocusRow?: (id: string) => void;
  context?: (row: PanelRow, choice?: ReactNode, choiceId?: string) => ReactNode;
  closeWithMenu?: boolean;
}) {
  const present = useIsPresent();
  const live = present && active;
  const close = () => { if (live) onClose(); };
  return <PopupCard label={label} heading={heading} intro={intro} active={active} onClose={close}
    className={context ? `settings-popup-with-context ${className ?? ""}` : className}>
    <PanelList key={listKey} title={label} rows={rows} active={live} settingsRows canonical syncFocus embedded themedScroll entryAnimation={false}
      initialId={initialId} onClose={close} extraHints={extraHints} onFocusRow={onFocusRow} context={context} closeWithMenu={closeWithMenu}>{children}</PanelList>
  </PopupCard>;
}
