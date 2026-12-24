import { AsterLoader } from "./AsterLoader";
import { formatCalendarDate } from "../clock";
import { motion, useIsPresent } from "motion/react";
import { useRef, useState } from "react";
import { chooseSuccessStoryProfile, successStoryGame, achievementLinks, GALAXY, setRetroGame } from "../achievementLinks";
import { api, isTauri, toSrc } from "../api";
import { isLocalArt, thumbSrc } from "../artLoader";
import { TextPrompt } from "./TextPrompt";
import { useScrollFocus } from "../hooks";
import { failureCode } from "../failureCodes";
import { errorText, locale, t } from "../i18n";
import { Layer, useInput } from "../input";
import { openSignIn } from "../store";
import { openAsterSettings } from "../settingsRoute";
import type { Achievement, Game } from "../types";
import { useHints, type Hint } from "./Hints";

const PAGE = 6;
const emulatorLabels = { rpcs3: "RPCS3", shadps4: "shadPS4", vita3k: "Vita3K", xenia: "Xenia" } as const;

export const TROPHY = <path d="M8 4h8v5a4 4 0 0 1-8 0zM8 6H5a3 3 0 0 0 3 4M16 6h3a3 3 0 0 1-3 4M12 13v4M8.5 20h7M10 17h4" />;

export function AchievementBadge({ a }: { a: Achievement }) {
  const secret = a.secret && !a.unlocked;
  if (a.icon && !secret) {
    // RPCS3 trophies come as pictures Aster keeps on this PC: a small copy, or the file itself if that fails.
    const original = a.icon;
    const local = isLocalArt(original);
    return <img className="ach-icon" src={local ? thumbSrc(original, 128) : original} alt="" loading="lazy" draggable={false}
      onError={local ? (event) => { const file = toSrc(original); if (event.currentTarget.src !== file) event.currentTarget.src = file; } : undefined} />;
  }
  return (
    <span className="ach-icon ach-icon-blank">
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round">
        {secret ? <><rect x="5" y="10.5" width="14" height="9.5" rx="2" /><path d="M8.5 10.5V8a3.5 3.5 0 0 1 7 0v2.5" /></> : TROPHY}
      </svg>
    </span>
  );
}

/**
 * Every achievement of a game with the player's progress, over the game page. The page loads
 * the list as it opens, so it's usually here before this is.
 */
export function AchievementList({ game, list, error, catalogOnly = false, onChanged, onClose, onXboxSignIn, priority = Layer.overlay }: {
  game: Game; list: Achievement[] | null; error: string | null; onChanged: () => void; onClose: () => void;
  onXboxSignIn?: () => void;
  catalogOnly?: boolean;
  priority?: number;
}) {
  const present = useIsPresent();
  const [selection, setIndex] = useState(0);
  const count = list?.length ?? 0;
  const index = Math.min(selection, Math.max(0, count - 1));
  const hasSavedRows = !!error && !catalogOnly && count > 0;
  const [prompt, setPrompt] = useState<string | null>(null);
  const [message, setMessage] = useState("");
  const [checking, setChecking] = useState(false);
  const nativeEmulator = game.emulatorAchievements ?? (game.tags?.includes("rpcs3") ? "rpcs3" : undefined);
  const emulated = isTauri && game.id.startsWith("custom:emu-") && !nativeEmulator;
  const configure = () => {
    void achievementLinks(game.id).then((links) => setPrompt(links.retroGame?.toString() ?? ""),
      (reason) => setMessage(errorText(reason)));
  };
  const failure = failureCode(error, t);
  const xboxSignIn = isTauri && game.source === "xbox" && failure === "xbox.signed_out";
  // Steam: the library still lists the games from this PC and the last saved list after the
  // sign-in is gone, so the page says what happened and offers the sign-in itself.
  const steamSignIn = isTauri && game.source === "steam" && failure === "steam.signed_out";
  const shownError = steamSignIn
    ? hasSavedRows ? t("Steam session expired: sign in again")
      : t("Aster is no longer signed in to Steam, so it can't read your achievements. Your games stay in the library. Sign in to Steam again to see them.")
    : error;
  const imported = isTauri && successStoryGame(game);
  const epicSignIn = isTauri && game.source === "epic" && failure === "epic.link_required";
  const retryEpic = isTauri && game.source === "epic" && !epicSignIn && (catalogOnly || !!error && failure !== "epic.link_required");
  // Andrea, 14 Dec: no «Open Epic profile», and Epic's Retry is only the Square hint, never a drawn button.
  async function selectProfile() {
    setChecking(true); setMessage("");
    try { await chooseSuccessStoryProfile(game.id); onChanged(); }
    catch (reason) { if (failureCode(String(reason)) !== "playnite.selection_cancelled") setMessage(errorText(reason)); }
    finally { setChecking(false); }
  }
  // Andrea, 11 Dec (E89): while a RetroArch game's list loads, only «Loading» shows: no ID button or hint.
  const listLoading = !error && !list;
  const providerAction = imported ? (checking ? undefined : selectProfile) : emulated ? (checking || listLoading ? undefined : configure) : xboxSignIn ? onXboxSignIn ?? (() => openSignIn("xbox")) : steamSignIn ? () => openSignIn("steam") : game.source === "gog" && error
    ? () => { void api.openUrl(GALAXY).catch((reason) => setMessage(errorText(reason))); } : epicSignIn
      ? () => openAsterSettings("accounts", "acc-epic") : retryEpic ? onChanged : undefined;
  const providerLabel = imported ? t("Choose Playnite profile") : emulated ? t("RetroAchievements game ID") : xboxSignIn ? t("Connect Xbox account") : steamSignIn ? t("Sign in to Steam") : epicSignIn ? t("Link account") : retryEpic ? t("Retry") : t("Open GOG GALAXY");
  const submit = async (value: string | null) => {
    setPrompt(null);
    if (value === null) return;
    const id = Number(value);
    if (!/^\d+$/.test(value) || !Number.isSafeInteger(id) || id < 1 || id > 0xffffffff) {
      setMessage(t("Enter a valid RetroAchievements game ID."));
      return;
    }
    setMessage("");
    setChecking(true);
    try {
      await setRetroGame(game.id, id);
      onChanged();
    } catch (reason) {
      setMessage(errorText(reason));
    } finally {
      setChecking(false);
    }
  };
  const box = useRef<HTMLDivElement>(null);
  useScrollFocus(box, index);

  useInput(
    (a) => {
      switch (a) {
        case "a":
          return "silent";
        case "x":
          return providerAction ? providerAction() : "edge";
        case "up":
          return index > 0 ? setIndex(index - 1) : "edge";
        case "down":
          return index < count - 1 ? setIndex(index + 1) : "edge";
        case "lb":
        case "lt":
          return index > 0 ? setIndex(Math.max(0, index - PAGE)) : "edge";
        case "rb":
        case "rt":
          return index < count - 1 ? setIndex(Math.min(count - 1, index + PAGE)) : "edge";
        case "b":
        case "y":
          return onClose();
        default:
          return "silent";
      }
    },
    priority,
    present && prompt === null,
  );
  const hints: Hint[] = [];
  if (providerAction) hints.push(["x", providerLabel]);
  hints.push(["b", "Back"]);
  useHints(hints, priority, present && prompt === null);

  const unlocked = list?.filter((a) => a.unlocked) ?? [];
  const percent = count ? Math.round((100 * unlocked.length) / count) : (game.achievements?.percent ?? 0);
  const score = (items: Achievement[]) => items.reduce((sum, a) => sum + (a.gamerscore ?? 0), 0);
  const gamerscore = list?.some((a) => a.gamerscore) ? `${score(unlocked)} / ${score(list)} G` : null;

  return (
    <motion.div className="ach" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}>
      <div className="ach-head">
        <div className="eyebrow">{t("Achievements")}</div>
        <h2 className="ach-title">{game.name}</h2>
        {nativeEmulator && <p className="ach-note">{t("Local achievements from {emulator}", { emulator: emulatorLabels[nativeEmulator] })}</p>}
        {imported && <p className="ach-note">{t("Achievements from the selected Playnite profile (SuccessStory)")}</p>}
        {catalogOnly && <p className="ach-note">{t("EGData public catalog · Personal progress unavailable")}</p>}
        {providerAction && !emulated && !retryEpic && <div className="ach-provider-actions">
          {/* Andrea, 11 Dec (E71): a game whose RetroAchievements list is here keeps only the X hint to change its ID.
              Andrea, 11 Dec: so does one with no achievements: no RetroAchievements game ID button, only X. */}
          <button className="btn btn-pill" type="button" onClick={providerAction}>{providerLabel}</button>
        </div>}
        {checking && <div className="ach-note"><AsterLoader delay={200} caption={t(imported ? "Loading achievements…" : "Checking game ID…")} /></div>}
        {message && <div className="ach-note" role="alert">{message}</div>}
        {hasSavedRows && <p className="ach-note" role="status">{t("Showing the last loaded achievements.")} {shownError}</p>}
        {!catalogOnly && count > 0 && <>
          <div className="ach-summary">
            <span>{unlocked.length === 1 ? t("1 of {total} unlocked", { total: count }) : t("{n} of {total} unlocked", { n: unlocked.length, total: count })}</span>
            <span>{percent}%</span>
            {gamerscore && <span>{gamerscore}</span>}
          </div>
          <div className="ach-meter"><span style={{ width: `${percent}%` }} /></div>
        </>}
      </div>
      <div className="ach-list" ref={box}
        onScroll={(event) => event.currentTarget.toggleAttribute("data-before", event.currentTarget.scrollTop > 1)}>
        {error && !catalogOnly && count === 0 ? (
          <div className="ach-note">{shownError}</div>
        ) : !list ? (
          <div className="ach-note"><AsterLoader caption={t("Loading achievements…")} /></div>
        ) : !count ? (
          <div className="ach-note">{t("This game has no achievements.")}</div>
        ) : (
          list.map((a, n) => (
            <div key={`${n}${a.name}`} className={`ach-row ${n === index ? "is-focused" : ""} ${a.unlocked || catalogOnly ? "" : "is-locked"}`} onClick={() => setIndex(n)}>
              <AchievementBadge a={a} />
              <div className="ach-text">
                <div className="ach-name">{a.secret ? t("Secret achievement") : a.name}</div>
                <div className="ach-desc">{a.secret && !catalogOnly ? t("Unlock it to see what it is.") : a.description}</div>
                {!a.unlocked && a.progress && a.progress.target > 0 && (
                  <div className="ach-progress" role="progressbar" aria-label={t("Achievement progress")}
                    aria-valuemin={0} aria-valuemax={a.progress.target} aria-valuenow={a.progress.current}>
                    <span className="ach-progress-bar"><span style={{ width: `${Math.min(100, (100 * a.progress.current) / a.progress.target)}%` }} /></span>
                    <span className="ach-progress-count">{a.progress.current.toLocaleString(locale())} / {a.progress.target.toLocaleString(locale())}</span>
                  </div>
                )}
              </div>
              <div className="ach-meta">
                {nativeEmulator && <span>{t(a.unlocked ? "Achievement unlocked" : "Achievement locked")}</span>}
                {a.gamerscore ? <span className="ach-score">{a.gamerscore} G</span> : null}
                {a.rarity != null && <span>{t("{percent}% of players", { percent: a.rarity.toLocaleString(locale(), { maximumFractionDigits: a.rarity < 10 ? 1 : 0 }) })}</span>}
                {a.unlockedAt ? (
                  <span>{formatCalendarDate(new Intl.DateTimeFormat(locale(), { day: "numeric", month: "short", year: "numeric" }), a.unlockedAt * 1000)}</span>
                ) : null}
              </div>
            </div>
          ))
        )}
      </div>
      {prompt !== null && <TextPrompt title={t("RetroAchievements game ID")} hint="retroachievements.org/game/…" initial={prompt}
        inputPriority={Math.max(Layer.modal + 5, priority + 1)} onDone={(value) => void submit(value)} />}
    </motion.div>
  );
}
