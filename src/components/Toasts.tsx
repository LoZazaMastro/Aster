import { AnimatePresence } from "motion/react";
import { useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { NOTIFICATION_POSITIONS, useNotifications } from "../notifications";
import { DiscordIncomingCall } from "./DiscordIncomingCall";
import { NoticeToast } from "./NoticeToast";
import { openAsterUpdates } from "../asterUpdate";
import "../notifications.css";

export function Toasts({ target, inControlCenter, onIncomingCall, onCallPresence, canAnswerCall, onRenderedNoticesChange }: {
  target?: HTMLElement;
  inControlCenter?: boolean; onIncomingCall: () => void; onCallPresence: (ringing: boolean) => void; canAnswerCall: boolean;
  onRenderedNoticesChange?: (visible: boolean) => void;
}) {
  const banners = useNotifications(state => state.banners);
  const position = useNotifications(state => state.global.position);
  const [callSlot, setCallSlot] = useState<HTMLDivElement | null>(null);
  const surface = useRef<HTMLDivElement>(null);

  // The native YouTube surface is above this WebView. Keep it suspended until exit animations remove the notices.
  useLayoutEffect(() => {
    const node = surface.current;
    if (!node || !onRenderedNoticesChange) return;
    let visible: boolean | undefined;
    const report = () => {
      const current = node.querySelector(".aster-toast") !== null;
      if (current === visible) return;
      visible = current;
      onRenderedNoticesChange(current);
    };
    report();
    const observer = new MutationObserver(report);
    observer.observe(node, { childList: true, subtree: true });
    return () => {
      observer.disconnect();
      onRenderedNoticesChange(false);
    };
  }, [onRenderedNoticesChange, target]);

  const notices = <div ref={surface} className="aster-notifications" aria-live="polite">
    {NOTIFICATION_POSITIONS.map((anchor) => <div key={anchor} className={`toasts toast-${anchor}`}>
      {anchor === position && <div ref={setCallSlot} className="aster-discord-call-slot" />}
      <AnimatePresence>{banners.filter((entry) => (entry.position ?? position) === anchor)
        .map((entry) => <NoticeToast key={entry.id} entry={entry}
          onOpen={entry.media?.open === "aster-update" ? openAsterUpdates : undefined} />)}</AnimatePresence>
    </div>)}
  </div>;
  // Only move the visual surface. Keep the call queue and its listeners mounted.
  return <>
    {target ? createPortal(notices, target) : notices}
    <DiscordIncomingCall inControlCenter={inControlCenter} host={callSlot} onIncoming={onIncomingCall} onPresence={onCallPresence} canAnswer={canAnswerCall} />
  </>;
}
