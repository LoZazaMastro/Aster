import { useLayoutEffect, useState } from "react";
import { api, isTauri } from "../api";
import { justInstalled } from "../autoGameThemes";
import { downloadYouTubeAudio, onThemeDownloadProgress, type YouTubeResult } from "../asterApi";
import { searchCurtainSoundbites, downloadCurtainSoundbite } from "../curtainMediaApi";
import { cancelBatch, enqueueBatch, hideBatch, isBatchPending, queuedDescription, showBatch, updateBatch, useBatchQueue, type Batch } from "../backgroundBatches";
import { assignMissingGameTheme, persistGameMedia, rememberStream, resolveGameAudioSrc, verifyAudioSource, withThemeDownload, youtubeVideoId, type GameTrack } from "../gameMedia";
import { findGameThemes, knownThemeMiss, rankGameThemes, rememberThemeMiss } from "../gameThemeBatch";
import { carriesFailure } from "../failureCodes";
import { errorText, t } from "../i18n";
import { useStore } from "../store";
import type { Game } from "../types";
import type { AccountAction } from "./AccountCard";
import { BatchDialog } from "./BatchDialog";
import type { ActivityOrigin } from "../activityFlights";
import { downloadRate, type DownloadSample } from "../activityTransfers";

type Delivery = "stream" | "download" | "soundbite";
type Status = "queued" | "searching" | "matched" | "missing" | "downloading" | "applying" | "applied" | "skipped" | "failed";
type Entry = { id: string; name: string; status: Status; reason?: string };
export const gameThemeBatchTitle: Record<Delivery, string> = {
  stream: "Find and apply missing themes", download: "Find and download missing themes", soundbite: "Download missing iiDB soundbites",
};
const ids = { stream: "gameThemesStream", download: "gameThemesDownload", soundbite: "gameSoundbitesDownload" } as const;
/** Which games a batch covers: only those installed on this PC, or the whole library. Asked every time. */
type Scope = "installed" | "all";
const visibleGame = (game: Game) => !game.hidden && game.kind !== "app";
const lastScope: Partial<Record<Delivery, Scope>> = {};
const liveGames = (scope: Scope = "all") => useStore.getState().games.filter(game => visibleGame(game) && (scope === "all" || game.installed));
const themesLimited = (error: unknown) => (["youtube.rate_limited", "iidb.key_required", "iidb.key_invalid", "iidb.rate_limited"] as const)
  .some((code) => carriesFailure(error, code));
/** Andrea, 19 Dec: the log showed 45 themes in a row refused with «Sign in to confirm you're not a bot», one every
 *  two seconds. YouTube asks that of a single video now and then, but once it asks of every video it is the
 *  connection being checked, and every further request only makes the check stricter. After a few refusals in a
 *  row the batch stops, the games left stay to retry, as with the request limit. */
const verificationRequired = (error: unknown) => carriesFailure(error, "youtube.verification");
const VERIFICATION_STOP = 3;
function hasAsset(id: string, delivery: Delivery) {
  const media = useStore.getState().settings?.aster?.gameMedia?.[id];
  if (delivery === "soundbite") return !!media?.curtain?.track;
  const theme = media?.theme;
  return !!theme && (delivery !== "download" || theme.downloaded === true || !youtubeVideoId(theme.src));
}

async function applyPlayableTheme(
  delivery: "stream" | "download", candidates: YouTubeResult[], signal: AbortSignal,
  apply: (track: GameTrack) => Promise<boolean>, download: (result: YouTubeResult) => Promise<GameTrack>,
) {
  let lastFailure: unknown;
  for (const candidate of candidates) {
    if (signal.aborted) return;
    if (delivery === "stream") {
      let verified: GameTrack | undefined;
      try {
        const media = await rememberStream(candidate.id);
        await verifyAudioSource(media.url, false, signal);
        verified = { src: "https://www.youtube.com/watch?v=" + candidate.id, title: media.title || candidate.title, kind: "youtube", loop: true };
      } catch (error) {
        if (signal.aborted || themesLimited(error)) throw error;
      }
      if (verified) return signal.aborted ? undefined : apply(verified);
    }
    // Keep removal from racing with the interval between a verified download and its association.
    const outcome = await withThemeDownload(async () => {
      let track: GameTrack;
      try {
        track = await download(candidate);
      } catch (error) {
        return { error };
      }
      return { applied: signal.aborted ? undefined : await apply(track) };
    });
    if (!("error" in outcome)) return outcome.applied;
    if (signal.aborted || themesLimited(outcome.error)) throw outcome.error;
    lastFailure = outcome.error;
  }
  throw lastFailure ?? new Error("Could not play this track");
}
type TrackDownload = <T>(title: string, run: (requestId: string) => Promise<T>) => Promise<T>;

async function downloadMissingSoundbite(entry: Entry, signal: AbortSignal, change: (patch: Partial<Entry>) => void, trackDownload: TrackDownload) {
  const items = await searchCurtainSoundbites(entry.name, true);
  if (signal.aborted) return;
  if (!items.length) { rememberThemeMiss("soundbite", entry.name); change({ status: "missing" }); return; }
  change({ status: "downloading" });
  let first: { path: string; title: string } | undefined;
  for (const item of items) {
    if (signal.aborted) return;
    const saved = await trackDownload(entry.name, requestId => downloadCurtainSoundbite(entry.id, item, requestId));
    first ??= saved;
  }
  if (!first || signal.aborted) return;
  if (!liveGames().some(game => game.id === entry.id) || hasAsset(entry.id, "soundbite")) {
    change({ status: "skipped" });
    return;
  }
  const curtain = useStore.getState().settings?.aster?.gameMedia?.[entry.id]?.curtain;
  await persistGameMedia(entry.id, { curtain: { ...curtain, track: { src: first.path, title: first.title, kind: "local", downloaded: true, loop: false } } });
  change({ status: "applied" });
}
function summary(entries: Entry[]) {
  const applied = entries.filter(e => e.status === "applied").length;
  const missing = entries.filter(e => e.status === "missing").length;
  const failed = entries.filter(e => e.status === "failed").length;
  const result = [t(applied === 1 ? "1 applied" : "{n} applied", { n: applied }),
    t(missing === 1 ? "1 unavailable" : "{n} unavailable", { n: missing })].join(" · ");
  return failed ? result + " · " + (failed === 1 ? t("1 error") : t("{failed} errors", { failed })) : result;
}
function changeEntry(delivery: Delivery, id: string, patch: Partial<Entry>) {
  updateBatch<Entry[]>(ids[delivery], (job) => ({
    data: job.data.map((e) => e.id === id ? { ...e, ...patch } : e),
  }));
}

/** `fresh` asks the service again for the games it had nothing for: «Retry» does, an automatic pass does not.
 *  `only`: the games just installed, looked after in the background and without a notice. */
export function startGameThemeBatch(delivery: Delivery, scope: Scope, origin?: ActivityOrigin, fresh = false, only?: readonly string[]) {
  const id = ids[delivery];
  lastScope[delivery] = scope;
  enqueueBatch<Entry[]>(id, gameThemeBatchTitle[delivery], [], async ({ signal, update }) => {
    if (!isTauri) throw new Error("Theme downloads are available in the desktop app");
    const games = liveGames(scope).filter(g => !only || only.includes(g.id));
    if (only) update({ onComplete: () => {} });
    const queue: Entry[] = games.filter(g => !hasAsset(g.id, delivery)).map(({ id, name }) => ({ id, name, status: "queued" }));
    update({ data: queue, done: 0, total: queue.length });
    const titles = liveGames().map(g => g.name);
    let index = 0;
    let current: { requestId: string; title: string; sample?: DownloadSample } | undefined;
    let expiry: number | undefined;
    const clearDownload = () => {
      current = undefined;
      window.clearTimeout(expiry);
      update({ download: undefined });
    };
    const trackDownload: TrackDownload = async (title, run) => {
      const requestId = crypto.randomUUID();
      current = { requestId, title };
      try { return await run(requestId); }
      finally { if (current?.requestId === requestId) clearDownload(); }
    };
    const off = await onThemeDownloadProgress(p => {
      const transfer = current;
      if (!transfer || transfer.requestId !== p.requestId || signal.aborted) return;
      const done = delivery !== "soundbite" && p.total && p.received >= 0
        ? index + Math.min(.99, p.received / p.total) : undefined;
      if (p.phase !== "downloading") {
        clearDownload();
        if (done !== undefined) update({ done });
        return;
      }
      const sample = p.elapsedMs === undefined ? undefined : { received: p.received, elapsedMs: p.elapsedMs };
      if (sample && transfer.sample && (sample.elapsedMs < transfer.sample.elapsedMs || sample.received < transfer.sample.received)) return;
      const speed = sample ? downloadRate(transfer.sample, sample) : undefined;
      transfer.sample = sample;
      update({ ...(done === undefined ? {} : { done }), download: { title: transfer.title, speed } });
      window.clearTimeout(expiry);
      if (speed) expiry = window.setTimeout(() => {
        if (current === transfer) update({ download: { title: transfer.title } });
      }, 2000);
    }).catch(() => undefined);
    const missKind = delivery === "soundbite" ? "soundbite" : "theme";
    const chosenVideo = (entryId: string) => youtubeVideoId(useStore.getState().settings?.aster?.gameMedia?.[entryId]?.theme?.src ?? "");
    // The searches of the next games start while this one is verified or downloaded: the answers
    // are kept by findGameThemes, so each game finds its own ready. Downloads stay one at a time.
    const searchAhead = (from: number) => {
      if (delivery === "soundbite") return;
      let started = 0;
      for (let next = from; next < queue.length && started < 3; next++) {
        const { id: nextId, name } = queue[next];
        if (hasAsset(nextId, delivery) || chosenVideo(nextId) || (!fresh && knownThemeMiss(missKind, name))) continue;
        const first = !started++;
        const found = findGameThemes(name);
        // The very next game also has its best match resolved ahead (the slow part of a stream):
        // one at a time, so the extractor never has more than this game and the next in hand.
        if (first && delivery === "stream") void found.then((items) => {
          const best = signal.aborted ? undefined : rankGameThemes(name, titles, items)[0];
          if (best) return rememberStream(best.id);
        }).catch(() => undefined);
        else void found.catch(() => undefined);
      }
    };
    let refusedInRow = 0;
    try {
      for (const [position, entry] of queue.entries()) {
        if (signal.aborted) break;
        const change = (patch: Partial<Entry>) => changeEntry(delivery, entry.id, patch);
        try {
          if (hasAsset(entry.id, delivery)) { change({ status: "skipped" }); continue; }
          if (!fresh && !chosenVideo(entry.id) && knownThemeMiss(missKind, entry.name)) { change({ status: "missing" }); continue; }
          change({ status: "searching" });
          if (delivery === "soundbite") {
            await downloadMissingSoundbite(entry, signal, change, trackDownload);
            continue;
          }
          const previous = useStore.getState().settings?.aster?.gameMedia?.[entry.id]?.theme;
          const selectedVideo = previous && youtubeVideoId(previous.src);
          const candidates = selectedVideo
            ? [{ id: selectedVideo, title: previous.title }]
            : rankGameThemes(entry.name, titles, await findGameThemes(entry.name)).slice(0, 3);
          if (signal.aborted) break;
          searchAhead(position + 1);
          if (!candidates.length) { rememberThemeMiss("theme", entry.name); change({status:"missing"}); continue; }
          if (signal.aborted) break;
          if (!liveGames().some(g => g.id === entry.id) || hasAsset(entry.id, delivery)) { change({ status: "skipped" }); continue; }
          change({ status: delivery === "download" ? "downloading" : "applying", reason: undefined });
          const applied = await applyPlayableTheme(delivery, candidates, signal, (track) => assignMissingGameTheme(entry.id, track, previous), async (candidate) => {
            change({ status: "downloading" });
            const { path, folder, title } = await trackDownload(entry.name,
              requestId => downloadYouTubeAudio(candidate.id, entry.id, requestId, signal));
            await verifyAudioSource(await resolveGameAudioSrc(path, folder, true), true, signal);
            return { src: path, folder, title, kind: "local", loop: true, downloaded: true };
          });
          if (applied === undefined || signal.aborted) break;
          refusedInRow = 0;
          change({ status: applied ? "applied" : "skipped" });
        } catch (error) {
          if (signal.aborted) break;
          change({ status: "failed", reason: errorText(error) });
          // The service limit applies to the whole batch. Keep later items available for retry.
          if (themesLimited(error)) break;
          refusedInRow = verificationRequired(error) ? refusedInRow + 1 : 0;
          if (refusedInRow >= VERIFICATION_STOP) break;
        } finally {
          update({ done: ++index });
        }
      }
      const entries = useBatchQueue.getState().jobs[id]!.data as Entry[];
      update({ detail: summary(entries) });
      if (only && !signal.aborted) {
        void api.log("info", `game themes after installation: ${entries.map(e => `${e.id} ${e.status}${e.reason ? ` (${e.reason})` : ""}`).join(", ") || "nothing missing"}`);
        return "complete";
      }
      return signal.aborted ? "cancelled" : entries.some(e => e.status === "failed") ? "warning" : "complete";
    } finally { off?.(); clearDownload(); }
  }, origin, only && { background: true });
}

/** Settings › Game themes › «Download themes for new games». One pass at a time: a game installed while themes are
 *  being downloaded waits for its own. */
export function watchInstalledGameThemes() {
  const waiting = new Set<string>();
  const start = () => {
    if (!waiting.size || isBatchPending(useBatchQueue.getState().jobs.gameThemesDownload?.phase)) return;
    const games = [...waiting];
    waiting.clear();
    startGameThemeBatch("download", "installed", undefined, false, games);
  };
  const offGames = useStore.subscribe((state, previous) => {
    if (state.games === previous.games || !state.settings?.aster?.gameThemeAfterInstall) return;
    for (const id of justInstalled(previous.games, state.games, Date.now() / 1000)) waiting.add(id);
    start();
  });
  // The queue frees the finished job right after saying so.
  const offQueue = useBatchQueue.subscribe(() => { if (waiting.size) window.setTimeout(start, 0); });
  return () => { offGames(); offQueue(); };
}

export function GameThemeBatch({ onClose, delivery, ask, origin }: {
  onClose: () => void; delivery: Delivery; ask: boolean; origin?: ActivityOrigin;
}) {
  const id = ids[delivery];
  const job = useBatchQueue(s => s.jobs[id]) as Batch<Entry[]> | undefined;
  // A batch already running is shown as it is; otherwise the dialog first asks which games to cover.
  const [asking, setAsking] = useState(() => ask && (!job || !isBatchPending(job.phase)));
  useLayoutEffect(() => { showBatch(id); return () => hideBatch(id); }, [id]);
  const missing = (scope: Scope) => liveGames(scope).filter(g => !hasAsset(g.id, delivery)).length;
  if (asking) {
    const choose = (scope: Scope) => {
      setAsking(false);
      startGameThemeBatch(delivery, scope, origin);
    };
    const installed = missing("installed"), all = missing("all");
    const subject = delivery === "soundbite" ? "soundbites" : "themes";
    return <BatchDialog key="scope" title={t(gameThemeBatchTitle[delivery])}
      status={t(subject === "soundbites" ? "Download soundbites only for the games installed on this PC, or for all your games, including those not installed?"
        : delivery === "stream" ? "Find themes only for the games installed on this PC, or for all your games, including those not installed?"
        : "Download themes only for the games installed on this PC, or for all your games, including those not installed?")}
      summary={t("Missing: {installed} installed · {all} in total", { installed, all })}
      actions={[
        { id: "installed", icon: "installed", label: t("Installed games only"), run: () => choose("installed") },
        { id: "all", icon: "library", label: t("All games"), run: () => choose("all") },
      ]} onClose={onClose} />;
  }
  if (!job) return null;
  const entries = job.data;
  const close = () => { hideBatch(id); onClose(); };
  const pending = isBatchPending(job.phase);
  const actions: AccountAction[] = [];
  if (pending) {
    actions.push({ id: "background", icon: "back", label: t("Continue in background"), run: close });
    if (job.phase !== "stopping") actions.push({ id: "stop", icon: "cancel", label: t("Cancel"), run: () => cancelBatch(id) });
  } else {
    const scope = lastScope[delivery] ?? "all";
    if (isTauri && liveGames(scope).some(g => !hasAsset(g.id, delivery))) {
      actions.push({ id: "automatic", icon: "sync", label: t("Retry"), run: () => startGameThemeBatch(delivery, scope, undefined, true) });
    }
  }
  const status = job.phase === "queued" ? queuedDescription()
    : job.phase === "stopping" ? t("Canceling…") : job.phase === "cancelled" ? t(delivery === "soundbite" ? "Operation cancelled" : "Theme processing stopped")
    : job.total > 0 ? t("{done} / {total} processed", { done: Math.floor(job.done), total: job.total })
    : pending ? t("Searching…") : t(delivery === "soundbite" ? "{n} games without a soundbite" : "{n} games without a theme", { n: liveGames(lastScope[delivery] ?? "all").filter(g => !hasAsset(g.id, delivery)).length });
  return <BatchDialog title={t(job.title)} status={status} actions={actions} completed={job.phase === "complete"}
    progress={job.total ? { done: job.done, total: job.total } : pending && job.phase !== "queued" ? true : undefined}
    summary={entries.length ? summary(entries) : undefined}
    error={job.error || entries.find(e => e.status === "failed" && e.reason)?.reason}
    onClose={close} backLabel={pending ? "Continue in background" : undefined} />;
}
