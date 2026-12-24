import { useNoticeScale } from "../useNoticeScale";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { noticeClocks, NOTIFICATION_POSITIONS, useNotifications } from "../notifications";
import { DiscordIncomingCall } from "./DiscordIncomingCall";
import { NoticeRows } from "./NoticeToast";
import { openAsterUpdates } from "../asterUpdate";
import "../notifications.css";

export function Toasts({ target, aboveNavigation, inControlCenter, onIncomingCall, onCallPresence, canAnswerCall, onRenderedNoticesChange }: {
  target?: HTMLElement;
  /** The navigation menu is a modal: over it the notices need the top layer too. */
  aboveNavigation?: boolean;
  inControlCenter?: boolean; onIncomingCall: () => void; onCallPresence: (ringing: boolean) => void; canAnswerCall: boolean;
  onRenderedNoticesChange?: (visible: boolean) => void;
}) {
  const banners = useNotifications(state => state.banners);
  const position = useNotifications(state => state.global.position);
  const size = useNotifications(state => state.global.size);
  const [callSlot, setCallSlot] = useState<HTMLDivElement | null>(null);
  const surface = useRef<HTMLDivElement>(null);

  const { visible } = useNoticeScale(surface, target);
  useLayoutEffect(() => noticeClocks.sync(banners, visible), [banners, visible]);

  // After the menu's own showModal, so the notices end up over it. A manual popover takes no focus and no input.
  useEffect(() => {
    const node = surface.current;
    if (!node || !aboveNavigation || target) return;
    node.popover = "manual";
    node.showPopover();
    return () => node.removeAttribute("popover");
  }, [aboveNavigation, target]);

  // The native YouTube surface is above this WebView. Keep it suspended until exit animations remove the notices.
  useLayoutEffect(() => {
    const node = surface.current;
    if (!node || !onRenderedNoticesChange) return;
    let visible: boolean | undefined;
    const report = () => {
      const current = node.querySelector(".aster-notification-call, [data-notice-id]:not([data-waiting])") !== null;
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

  const notices = <div ref={surface} className="aster-notifications" data-size={size === 100 ? undefined : size} aria-live="polite">
    {NOTIFICATION_POSITIONS.map((anchor) => <div key={anchor} className={`toasts toast-${anchor}`}>
      {anchor === position && <div ref={setCallSlot} className="aster-discord-call-slot" />}
      <NoticeRows entries={banners.filter(entry => (entry.position ?? position) === anchor)}
        visible={visible} onUpdate={openAsterUpdates} />
    </div>)}
  </div>;
  // Only move the visual surface. Keep the call queue and its listeners mounted.
  return <>
    {target ? createPortal(notices, target) : notices}
    <DiscordIncomingCall inControlCenter={inControlCenter} host={callSlot} onIncoming={onIncomingCall} onPresence={onCallPresence} canAnswer={canAnswerCall} />
  </>;
}
