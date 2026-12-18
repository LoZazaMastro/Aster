import { useRef, useState } from "react";
import { AsterState } from "../design";
import { useIsPresent } from "motion/react";
import { locale, t } from "../i18n";
import { useInput } from "../input";
import { useScrollFocus } from "../hooks";
import { gameById, openGameDetails, useNoticeCovers } from "../store";
import { noticeCategoryText, noticeText, NOTIFICATION_CATEGORIES, NOTIFICATION_LABELS, NOTICE_ICONS, useNotifications, type Notice } from "../notifications";
import { AsterIcon } from "./AsterIcon";
import { useHints, type Hint } from "./Hints";
import { PanelRowButton } from "./PanelList";
import { SetupScroll } from "./SetupScroll";
import { Img } from "./Img";
import { openAsterUpdates } from "../asterUpdate";
import "./notification-history.css";

const categories = ["all", ...NOTIFICATION_CATEGORIES] as const;
type Category = typeof categories[number];

export function NoticeIcon({ notice }: { notice: Notice }) {
  const covers = useNoticeCovers(notice);
  const kind = notice.media?.brand ?? NOTICE_ICONS[notice.category];
  const mark = <AsterIcon name={kind} />;
  const fallback = notice.media?.icon ? <Img srcs={[notice.media.icon]} fallback={mark} /> : mark;
  return <span className="cc-notice-icon" data-tone={notice.tone} data-icon={kind}>
    {covers.length ? <Img className="notice-square" srcs={covers} requireShape="square" fallback={fallback} /> : fallback}
  </span>;
}

export function NotificationHistory({ back, priority }: { back(): void; priority: number }) {
  const notices = useNotifications((state) => state.history);
  const present = useIsPresent();
  const [category, setCategory] = useState<Category>("all");
  const [focus, setFocus] = useState<string | null>(null);
  const list = useRef<HTMLDivElement>(null);
  const title = t("Notification history");
  const date = new Intl.DateTimeFormat(locale(), { dateStyle: "short", timeStyle: "short" });
  const visible = notices.filter((notice) => category === "all" || notice.category === category);
  const index = Math.max(0, visible.findIndex((notice) => notice.id === focus));
  const notice = visible[index];
  useScrollFocus(list, notice?.id);

  const selectCategory = (next: Category) => {
    setCategory(next);
    setFocus(null);
    list.current?.scrollTo({ top: 0, behavior: "instant" });
  };
  // A notice about a game (installed, install failed…) opens that game. Andrea, 14 Dec: a notice no longer
  // opens on its own and has no delete button: the row already says everything.
  const game = (item?: Notice) => item?.media?.gameId ? gameById(item.media.gameId) : undefined;
  // A new version of Aster: its notice opens Settings → Aster updates.
  const update = (item?: Notice) => item?.media?.open === "aster-update";
  const open = (item: Notice) => {
    if (update(item)) return openAsterUpdates();
    const target = game(item);
    if (target) openGameDetails(target);
  };
  useInput((action) => {
    if (action === "home") return false;
    if (action === "b") return back();
    if (action === "lb" || action === "rb") {
      const next = categories.indexOf(category) + (action === "lb" ? -1 : 1);
      return categories[next] ? selectCategory(categories[next]) : "edge";
    }
    if (action === "a") return game(notice) || update(notice) ? open(notice!) : "edge";
    if ((action === "up" || action === "down")) {
      const row = visible[index + (action === "up" ? -1 : 1)];
      return row ? setFocus(row.id) : "edge";
    }
    return "silent";
  }, priority, present);
  useHints([
    [["lb", "rb"], "Notification category"],
    ...(game(notice) ? [["a", "Game details"]] as Hint[] : update(notice) ? [["a", "Open"]] as Hint[] : []),
    ["b", "Back"], ["home", "Close"],
  ], priority, present);
  return <section className="cc-notification-page" aria-label={title}>
    <header className="aster-panel-heading"><h1>{title}</h1></header>
    <nav className="notice-categories" aria-label={t("Notification category")}>
      {categories.map((id) => {
        const label = t(id === "all" ? "All categories" : NOTIFICATION_LABELS[id]);
        // Andrea, 14 Dec: tabs as in the navigation menu, an icon each; the chosen one opens to show its name.
        return <button type="button" className="notice-category" key={id} aria-label={label} aria-pressed={category === id} title={label} onClick={() => selectCategory(id)}>
          <AsterIcon name={id === "all" ? "allNotices" : NOTICE_ICONS[id]} />
          <span className="notice-category-label" aria-hidden="true"><span>{label}</span></span>
        </button>;
      })}
    </nav>
    {visible.length ? <SetupScroll label={title} className="aster-list cc-notice-viewport" frameClassName="is-panel-list" viewportRef={list}>
      {visible.map((item) => <div className="notice-history-item" key={item.id} data-row-id={item.id}>
        <PanelRowButton row={{ label: noticeText(item), detail: item.media?.squareCovers && item.media.detail ? item.media.detail : `${noticeCategoryText(item)} · ${date.format(item.at)}`,
          value: item.media?.squareCovers && item.media.detail ? date.format(item.at) : undefined }}
          leading={<NoticeIcon notice={item} />}
          focused={present && item.id === notice?.id} onFocus={() => setFocus(item.id)}
          onClick={() => open(item)} />
      </div>)}
    </SetupScroll> : <AsterState kind="empty" compact title={t(category === "all" ? "No notifications yet" : "No notifications in this category")} />}
  </section>;
}
