import { useEffect, useRef, useState } from "react";
import { AnimatePresence } from "motion/react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { isTauri } from "../api";
import { timeText } from "../clock";
import { locale, t } from "../i18n";
import { Layer, useInput } from "../input";
import { usePageHidden } from "../hooks";
import { useStartupTurn } from "../startupSheets";
import { gameById, gamesRunning, toast, useStore } from "../store";
import { size } from "../util";
import { AccountCard } from "./AccountCard";
import { AsterIcon } from "./AsterIcon";
import { HintBar, useHints } from "./Hints";
import "./save-conflict.css";

/** What Aster could read of one copy. Missing values are shown as unavailable, never estimated.
 *  `modifiedText` is a date as the store wrote it (Steam's own window), shown as it is. */
export type SaveCopy = { modified?: number | null; bytes?: number | null; files?: number | null; modifiedText?: string };
export type SaveSide = "local" | "cloud";

const sides: SaveSide[] = ["local", "cloud"];
const other = (side: SaveSide): SaveSide => side === "local" ? "cloud" : "local";

/** «Today at 15:21», «Yesterday at 09:02», otherwise the full date with a four-digit year, so the newer copy reads at a glance. */
function whenText(when: Date, timeFormat: Parameters<typeof timeText>[1]) {
  const time = timeText(when, timeFormat);
  const day = new Date(when); day.setHours(0, 0, 0, 0);
  const today = new Date(); today.setHours(0, 0, 0, 0);
  const days = Math.round((today.getTime() - day.getTime()) / 86_400_000);
  if (days === 0) return t("Today at {time}", { time });
  if (days === 1) return t("Yesterday at {time}", { time });
  const date = when.toLocaleDateString(locale(), { day: "numeric", month: "long", year: "numeric" });
  return t("{date} at {time}", { date, time });
}

/** The side whose copy was changed later, when both dates are known and more than a minute apart. */
function newerSide(local: SaveCopy, cloud: SaveCopy): SaveSide | undefined {
  if (!local.modified || !cloud.modified || Math.abs(local.modified - cloud.modified) < 60) return undefined;
  return local.modified > cloud.modified ? "local" : "cloud";
}

function CopyCard({ side, copy, newer, focused, onPick }: { side: SaveSide; copy: SaveCopy; newer?: boolean; focused?: boolean; onPick?: () => void }) {
  const timeFormat = useStore((s) => s.settings?.aster?.timeFormat);
  const when = copy.modified ? new Date(copy.modified * 1000) : undefined;
  const modified = when ? whenText(when, timeFormat) : copy.modifiedText || t("Not available");
  const amount = copy.bytes != null ? (copy.bytes > 0 ? size(copy.bytes) : t("Empty"))
    : copy.files != null ? t("{n} files", { n: copy.files }) : t("Not available");
  const body = <>
    <span className="save-copy-icon"><AsterIcon name={side === "local" ? "deviceDesktop" : "cloud"} /></span>
    <strong className="save-copy-name">{t(side === "local" ? "This PC" : "Cloud")}
      {newer && <span className="save-copy-newer">{t("Newer")}</span>}</strong>
    <dl className="save-copy-facts">
      <div><dt>{t("Last modified")}</dt><dd>{modified}</dd></div>
      <div><dt>{t("Size")}</dt><dd>{amount}</dd></div>
    </dl>
  </>;
  return onPick
    ? <button type="button" className={`keyflow-step save-copy${focused ? " is-focused" : ""}`} onClick={onPick}>{body}</button>
    : <div className="keyflow-step save-copy is-static">{body}</div>;
}

/** The two steps of the choice, as on a console: which copy, then a confirmation that shows what is written over
 *  what. Nothing is decided here: `onConfirm` gets the copy the player keeps. */
export function SaveConflictChooser({ name, local, cloud, priority, busy, error, note, onConfirm, onCancel }: {
  name: string; local: SaveCopy; cloud: SaveCopy; priority: number;
  busy?: string; error?: string; note?: (keep: SaveSide) => string | undefined;
  onConfirm: (keep: SaveSide) => void; onCancel: () => void;
}) {
  const [keep, setKeep] = useState<SaveSide>();
  const [focus, setFocus] = useState(0);
  const copies = { local, cloud };
  const newer = newerSide(local, cloud);
  const cards = useRef<HTMLDivElement>(null);
  const choosing = !keep && !busy;
  useEffect(() => {
    if (choosing) cards.current?.querySelectorAll<HTMLButtonElement>(".save-copy")[focus]?.focus({ preventScroll: true });
  }, [choosing, focus]);
  useInput((action, repeat) => {
    if (repeat && (action === "a" || action === "b")) return "silent";
    if (action === "left" || action === "right") {
      const next = focus + (action === "left" ? -1 : 1);
      if (next < 0 || next > 1) return "edge";
      setFocus(next);
      return;
    }
    if (action === "a") { setKeep(sides[focus]); return; }
    if (action === "b") { onCancel(); return; }
    return "silent";
  }, priority + 1, choosing);
  useHints([["a", "Select"], ["b", "Cancel"]], priority + 1, choosing);

  return !keep ? <AccountCard key="choose" className="save-conflict-card" title={t("Multiple saves were found for this game: the one in the cloud and the one on this PC. Which one do you want to use?")}
      service={name} actions={[]} backHint={false} active={choosing} busy={!!busy} status={busy} feedback={error}
      inputPriority={priority} onClose={onCancel}>
      <div ref={cards} className="save-conflict-copies">
        {sides.map((side, index) => <CopyCard key={side} side={side} copy={copies[side]} newer={newer === side} focused={choosing && focus === index}
          onPick={() => { setFocus(index); setKeep(side); }} />)}
      </div>
    </AccountCard>
      : <AccountCard key="confirm" className="save-conflict-card is-confirm" role="alertdialog"
        title={t(keep === "local" ? "Overwrite the save in the cloud?" : "Overwrite the save on this PC?")}
        actions={[
          { id: "no", icon: "none", label: t("No"), run: () => setKeep(undefined) },
          { id: "yes", icon: "none", label: t("Yes"), run: () => onConfirm(keep) },
        ]} actionsInRow initialAction="no" busy={!!busy} status={busy} feedback={error}
        inputPriority={priority} backLabel="Back" onClose={() => { if (!busy) setKeep(undefined); }}>
        <div className="save-conflict-game">
          <strong>{name}</strong>
        </div>
        <div className="save-conflict-copies is-transfer">
          <CopyCard side={keep} copy={copies[keep]} newer={newer === keep} />
          <span className="save-conflict-arrow"><AsterIcon name="arrowRight" /></span>
          <CopyCard side={other(keep)} copy={copies[other(keep)]} newer={newer === other(keep)} />
        </div>
        {note?.(keep) && <p className="keyflow-note">{note(keep)}</p>}
      </AccountCard>;
}

/** Where the conflict was found: before a launch, by a sync from the game menu, or after a game closed. */
type Reason = "launch" | "manual" | "session";
/** `working`: the copy being kept now, after the confirmation. `noCopy`: the choices whose overwritten copy can't
 *  be kept, so confirming one goes on without it. `localPartial`: some of this PC's saves can't be copied. */
type Question = { ask: number; gameId: string; store: string; reason: Reason; local: SaveCopy; cloud: SaveCopy;
  working?: SaveSide | null; noCopy?: SaveSide[]; localPartial?: boolean };

/** What the confirmation says about the copy that is written over, for a Steam game. */
export function steamCopyNote(keep: SaveSide, noCopy: boolean, localPartial: boolean) {
  if (noCopy) return t(keep === "local" ? "Aster can't copy the Steam Cloud save first: Steam overwrites it."
    : "Aster can't copy this PC's saves first: Steam overwrites them.");
  if (keep === "cloud" && localPartial) return t("Some of this PC's saves are in folders Aster can't copy.");
  return t("A copy of the overwritten save is kept in Aster's data folder.");
}

const withQuestion = (list: Question[], question: Question) =>
  [...list.filter((item) => item.ask !== question.ask && item.gameId !== question.gameId), question];

/** The choice for saves Aster syncs itself (Epic and GOG games it installed). A launch's is on the finestra d'avvio
 *  and a menu sync's opens at once; one found after a game closed waits until Aster is in front with no game
 *  running or starting, and takes its turn with the other sheets Aster opens on its own. */
export function SaveConflictSheet() {
  const [questions, setQuestions] = useState<Question[]>([]);
  const [sent, setSent] = useState<number>();
  const hidden = usePageHidden(true);
  const busy = useStore((s) => !!s.launching || s.appInFront || gamesRunning(s).length > 0);
  const direct = questions.find((item) => item.reason !== "session");
  const later = questions.find((item) => item.reason === "session");
  const turn = useStartupTurn("save-conflict", !!later && !direct && !hidden && !busy);
  const question = direct ?? (turn ? later : undefined);
  const game = gameById(question?.gameId ?? null);
  useEffect(() => {
    if (!isTauri) return;
    let ended = false;
    let stops: (() => void)[] = [];
    void Promise.all([
      listen<{ ask: number; question: Question | null }>("save-conflict", ({ payload }) => {
        const asked = payload.question;
        setQuestions((list) => asked ? withQuestion(list, asked) : list.filter((item) => item.ask !== payload.ask));
        setSent((current) => current === payload.ask ? undefined : current);
      }),
      // Told by the native side when the chosen copy couldn't be applied: the game starts with both as they were.
      listen<{ gameId: string; name: string; outcome: string; bothKept?: boolean }>("cloud-saves", ({ payload }) => {
        if (payload.outcome === "unresolved") toast(t("The chosen save for {name} wasn't applied. Both copies are as they were.", { name: payload.name }), "warn", "system", payload.gameId);
        // The game started and Steam never asked: it settled the saves itself, maybe not as the player chose.
        if (payload.outcome === "unused") toast(t(payload.bothKept
          ? "Steam didn't ask which save to use for {name}: your choice may not have been applied. Copies of both saves are in Aster's data folder."
          : "Steam didn't ask which save to use for {name}: your choice may not have been applied.", { name: payload.name }), "warn", "system", payload.gameId);
      }),
    ]).then((unlisten) => {
      if (ended) unlisten.forEach((stop) => stop());
      else stops = unlisten;
      return invoke<Question[]>("save_conflict_pending").then((open) => {
        if (!ended) setQuestions((list) => open.reduce(withQuestion, list));
      });
    }).catch(() => {});
    return () => { ended = true; stops.forEach((stop) => stop()); };
  }, []);

  const answer = (choice: SaveSide | "cancel") => {
    if (!question || sent === question.ask || question.working) return;
    const { ask } = question;
    setSent(ask);
    void invoke<boolean>("save_conflict_answer", { ask, choice }).then((taken) => {
      if (!taken || choice === "cancel") setQuestions((list) => list.filter((item) => item.ask !== ask));
    }).catch(() => setSent(undefined));
  };
  return <AnimatePresence>
    {question && <div key={question.ask} className="save-conflict">
      <SaveConflictChooser name={game?.name ?? ""} local={question.local} cloud={question.cloud}
        priority={Layer.modal + 6} busy={question.working ? t(question.working === "local" ? "Copying this PC's saves…" : "Copying the Steam Cloud save…")
          : sent === question.ask ? t("Applying your choice…") : undefined}
        note={(keep) => steamCopyNote(keep, !!question.noCopy?.includes(keep), !!question.localPartial)}
        onConfirm={(keep) => answer(keep)} onCancel={() => answer("cancel")} />
      <HintBar />
    </div>}
  </AnimatePresence>;
}
