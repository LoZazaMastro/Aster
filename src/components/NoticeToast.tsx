import type { CSSProperties } from "react";
import { useControllerBatteries } from "../controllerBatteryState";
import { noticeCategoryText, noticeText, NOTICE_ICONS, TEXTURE_SERVER_UNREACHABLE, type Notice, type NoticeMedia, type NoticeTheme } from "../notifications";
import { AsterIcon } from "./AsterIcon";
import { Img } from "./Img";
import { useNoticeCovers } from "../store";
import { ControllerStatus } from "./ControllerStatus";
import { NotificationBanner } from "./NotificationBanner";
import "./controller-batteries.css";

/** Request 105: the controller's Home button (the generic controller when it has none of its own) and its battery. */
function ControllerNotice({ entry, controller }: { entry: Notice & { theme: NoticeTheme }; controller: NonNullable<NoticeMedia["controller"]> }) {
  const { padId, battery: captured } = controller;
  const battery = useControllerBatteries().find((pad) => pad.id === padId)?.battery ?? captured;
  const meter = <ControllerStatus className="aster-toast-controller" profile={controller.profile} battery={battery} label={noticeText(entry)} />;
  return <NotificationBanner theme={entry.theme} tone={entry.tone} title={meter} icon={null} iconKind="gamepad" compact />;
}

/** Gaming Mode's volume: the speaker, the level as a bar and its number, in the row the controller notice uses. */
function VolumeNotice({ entry, volume }: { entry: Notice & { theme: NoticeTheme }; volume: NonNullable<NoticeMedia["volume"]> }) {
  const level = volume.muted ? 0 : volume.level;
  const label = `${noticeText(entry)} ${level}%`;
  const icon = <AsterIcon name={level === 0 ? "systemMuted" : "systemVolume"} />;
  // Android: Material 3's slider, size M (Andrea, 15 Dec). The filled track carries the icon, then the handle, then
  // the rest; no number. With too little filled track to hold it, the icon moves to the empty one, as Material does.
  const meter = entry.theme === "android16"
    ? <span className="aster-toast-m3" role="img" aria-label={label} data-low={level < 16 || undefined} data-empty={level < 8 || undefined} data-full={level > 96 || undefined} style={{ "--level": level } as CSSProperties}>
      <span className="aster-toast-m3-active">{icon}</span><span className="aster-toast-m3-handle"><span /></span>
      <span className="aster-toast-m3-rest">{icon}</span>
    </span>
    : <span className="aster-toast-volume" role="img" aria-label={label}>
      {icon}
      <span className="aster-toast-volume-track"><span style={{ "--level": level } as CSSProperties} /></span>
      {entry.theme !== "playstation" && <span className="aster-toast-volume-level">{level}</span>}
    </span>;
  return <NotificationBanner theme={entry.theme} tone={entry.tone} title={meter} icon={null} iconKind="systemVolume" compact />;
}

/** One notice as a banner: the same drawing in Aster's window and above a game. */
export function NoticeToast({ entry, onOpen }: { entry: Notice & { theme: NoticeTheme }; onOpen?: () => void }) {
  const covers = useNoticeCovers(entry);
  if (entry.media?.volume) return <VolumeNotice entry={entry} volume={entry.media.volume} />;
  if (entry.media?.controller) return <ControllerNotice entry={entry} controller={entry.media.controller} />;
  const iconKind = entry.media?.icon ? "image" : entry.media?.brand ?? NOTICE_ICONS[entry.category];
  const mark = <AsterIcon name={entry.media?.brand ?? NOTICE_ICONS[entry.category]} />;
  const fallback = entry.media?.icon ? <Img srcs={[entry.media.icon]} fallback={mark} /> : mark;
  const icon = covers.length
    ? <Img className="notice-square" srcs={covers} requireShape="square" fallback={fallback} />
    : fallback;
  return <NotificationBanner theme={entry.theme} tone={entry.tone} title={noticeText(entry)}
    detail={entry.tone === "warn" && entry.message?.key === TEXTURE_SERVER_UNREACHABLE ? undefined : entry.media?.detail || noticeCategoryText(entry)}
    icon={icon} iconKind={iconKind}
    achievement={entry.category === "achievements"} onOpen={onOpen} />;
}
