import type { CSSProperties } from "react";
import { AnimatePresence, useIsPresent, usePresenceData } from "motion/react";
import { useControllerBatteries } from "../controllerBatteryState";
import { noticeCategoryText, noticeText, NOTICE_ICONS, TEXTURE_SERVER_UNREACHABLE, type Notice, type NoticeMedia, type NoticeTheme } from "../notifications";
import { AsterIcon } from "./AsterIcon";
import { Img } from "./Img";
import { useNoticeCovers } from "../store";
import { ControllerStatus } from "./ControllerStatus";
import { DEVICE_ICONS } from "./deviceIcons";
import { ShortcutGlyph } from "./ShortcutGlyph";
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

/** What the pad works as from now on, in signs alone (Andrea, 21 Dec: the text was too small to read): a mouse and
 *  a keyboard, or the controller again. Pressing the shortcut once more changes the signs in the same banner. */
function PadControlNotice({ entry, padControl }: { entry: Notice & { theme: NoticeTheme }; padControl: NonNullable<NoticeMedia["padControl"]> }) {
  const signs = <span className="aster-toast-controller aster-toast-input controller-battery controller-status" role="img" aria-label={noticeText(entry)}>
    {padControl.mouse
      ? <><ShortcutGlyph icon={DEVICE_ICONS.mouse} /><ShortcutGlyph icon={DEVICE_ICONS.keyboard} /></>
      : <ShortcutGlyph icon={DEVICE_ICONS.gamepad} />}
  </span>;
  return <NotificationBanner theme={entry.theme} tone={entry.tone} title={signs} icon={null} iconKind="gamepad" compact />;
}

/** One notice as a banner: the same drawing in Aster's window and above a game. */
export function NoticeToast({ entry, onOpen }: { entry: Notice & { theme: NoticeTheme }; onOpen?: () => void }) {
  const covers = useNoticeCovers(entry);
  if (entry.media?.volume) return <VolumeNotice entry={entry} volume={entry.media.volume} />;
  if (entry.media?.padControl) return <PadControlNotice entry={entry} padControl={entry.media.padControl} />;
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

type Banner = Notice & { theme: NoticeTheme };
function priority(entry: Banner) {
  return entry.media?.open || entry.media?.controller || entry.media?.volume || entry.media?.padControl ? true : undefined;
}

function Presented({ entry, onOpen }: { entry: Banner; onOpen?: () => void }) {
  const present = useIsPresent();
  const waiting = usePresenceData() as Set<string> | undefined;
  // A row displaced by a call must not flash past the edge while Motion
  // finishes the exit. A natural timeout still plays its normal animation.
  const displaced = !present && waiting?.has(entry.id);
  return <div data-notice-id={entry.id} data-priority={priority(entry)} data-leaving={!present || undefined}
    aria-hidden={displaced || undefined} inert={displaced} style={{ display: "contents", visibility: displaced ? "hidden" : undefined }}>
    <NoticeToast entry={entry} onOpen={onOpen} />
  </div>;
}

/** Measure the same theme, text and compact geometry without fetching an
 * image, animating the entrance or announcing a title before it is shown. */
export function NoticeRows({ entries, visible, onUpdate }: {
  entries: Banner[]; visible: ReadonlySet<string>; onUpdate?: () => void;
}) {
  const waiting = entries.filter(entry => !visible.has(entry.id));
  return <>
    <AnimatePresence custom={new Set(waiting.map(entry => entry.id))}>{entries.filter(entry => visible.has(entry.id)).map(entry =>
      <Presented key={entry.id} entry={entry} onOpen={entry.media?.open === "aster-update" ? onUpdate : undefined} />)}
    </AnimatePresence>
    {waiting.map(entry =>
      <div key={entry.id} data-notice-id={entry.id} data-priority={priority(entry)} data-waiting
        aria-hidden="true" inert style={{ position: "absolute", visibility: "hidden", pointerEvents: "none" }}>
        <NotificationBanner theme={entry.theme} tone={entry.tone} title={noticeText(entry)} icon={null}
          detail={entry.tone === "warn" && entry.message?.key === TEXTURE_SERVER_UNREACHABLE ? undefined : entry.media?.detail || noticeCategoryText(entry)}
          iconKind={NOTICE_ICONS[entry.category]} compact={!!(entry.media?.controller || entry.media?.volume || entry.media?.padControl)}
          achievement={entry.category === "achievements"} measuring />
      </div>)}
  </>;
}
