import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { dismissNativeCurtain, isTauri } from "../api";
import { patchAster } from "../aster";
import { errorText, t } from "../i18n";
import { Layer, navigationScrollBehavior, useInput } from "../input";
import { useStore } from "../store";
import { AsterIcon } from "./AsterIcon";
import { AsterLoader } from "./AsterLoader";
import { HintBar } from "./Hints";
import { PanelList, type PanelRow } from "./PanelList";
import { AccountCard, type AccountAction } from "./AccountCard";
import { useFamilyLaunchHint } from "./SteamFamily";
import { SaveConflictChooser, steamCopyNote, type SaveCopy, type SaveSide } from "./SaveConflict";
import { gameById } from "../store";
import "./steam-dialog-frame.css";

type Control = { id: number; name: string; kind: "button" | "radio" | "checkbox"; selected: boolean | null; enabled: boolean };
type Prompt = { launch: number; version: number; title: string; text: string[]; controls: Control[] };
/** "auto": Aster is pressing Play or OK on a plain Steam notice. "native": Steam's own window is in front of
 *  the launch scene, driven by the controller. Neither draws anything here. */
type Notice = { id: string; launch: number; phase: "checking" | "proxy" | "auto" | "native" | "fallback" | "license" | "closed"; prompt: Prompt | null; responding: boolean };
const priority = Layer.modal + 3;
/** The way to start chosen in this launch. After an agreement the game starts again and Steam asks once more:
 *  the same launch gets the same answer. */
let picked: { launch: number; way: string; answered: boolean } | undefined;
const cancelLabels = ["cancel", "annulla", "annuler", "abbrechen", "cancelar", "отмена"];

// Steam's «Cloud Conflict» window: its two choices and their «Modified …» line, in Steam's own words
// (CloudConflict_KeepLocal / _KeepRemote / _LastModified / _Newer / _Older of its interface strings).
const steamSaveLabels: Record<SaveSide, string[]> = {
  local: [
    "local save", "lokaler speicherstand", "로컬 저장 데이터", "本機存檔", "almacenamiento local", "místní data",
    "ملف الحفظ المحلي", "helyi mentés", "salvataggio locale", "simpanan setempat", "gem data lokalt",
    "yerel kayıt", "paikallinen tallennus", "penyimpanan lokal", "lokale opslag", "локальні збереження",
    "локално съхранение", "lokal lagring", "spara lokalt", "dados locais", "bản lưu trên máy",
    "บันทึกภายในเครื่อง", "ローカルセーブ", "локальные сохранения", "τοπική αποθήκευση", "本地存档", "salvarea locală",
    "sauvegarde locale", "zapis lokalny",
  ],
  cloud: [
    "cloud save", "cloudspeicherstand", "클라우드 저장 데이터", "雲端存檔", "almacenamiento en cloud", "cloudová data",
    "ملف حفظ السحابة", "felhőmentés", "salvataggio su steam cloud", "simpanan awan", "gem data i skyen",
    "bulut kaydı", "cloud-tallennus", "penyimpanan cloud", "cloudopslag", "збереження у steam cloud",
    "съхранение в облака", "skylagring", "spara i cloud", "dados na cloud", "bản lưu trên cloud",
    "almacenamiento en la nube", "บันทึกบนคลาวด์", "クラウドセーブ", "облачные сохранения", "αποθήκευση cloud", "云存档",
    "dados na nuvem", "salvarea din cloud", "sauvegarde sur le cloud", "zapis w chmurze",
  ],
};
const steamModified = [
  "modified ", "geändert am ", "마지막 수정: ", "修改時間：", "modificado: ", "poslední změna: ", "عُدّل بتاريخ ",
  "módosítva: ", "data di modifica: ", "diubah suai ", "ændret ", "değiştirilme: ", "muokattu ",
  "dimodifikasi: ", "gewijzigd op ", "змінено: ", "променени: ", "endret ", "modifierades ",
  "última modificação: ", "chỉnh sửa vào ", "แก้ไขล่าสุด ", "最終更新：", "изменено ", "τροποποιήθηκε: ", "修改于：",
  "modificat la: ", "dernière modification : ", "zmodyfikowano: ",
];
const steamAge = [
  "newer", "older", "più recenti", "più vecchi", "neuer", "최신", "較新", "lo más reciente", "novější", "الأحدث",
  "újabb", "lebih baru", "nyere", "daha yeni", "uudempi", "terbaru", "nieuwer", "новіші", "по-нови", "nyare",
  "mais recentes", "mới hơn", "más nuevos", "ใหม่กว่า", "新しい", "новее", "νεότερη", "更晚", "mais novos",
  "mai noi", "la plus récente", "nowszy", "älter", "오래됨", "較舊", "lo más antiguo", "starší", "الأقدم",
  "régebbi", "lebih lama", "ældre", "daha eski", "vanhempi", "terlama", "ouder", "старіші", "по-стари",
  "eldre", "äldre", "mais antigos", "cũ hơn", "más antiguos", "เก่ากว่า", "古い", "старее", "παλαιότερη", "更早",
  "mai vechi", "la plus ancienne", "starszy",
];

const plain = (text: string) => text.replace(/[\s\u00a0]+/g, " ").trim();

/** The date Steam wrote on a choice, as it wrote it; nothing when it isn't there or doesn't read as one. */
function steamDate(name: string) {
  const text = plain(name);
  const lower = text.toLocaleLowerCase();
  for (const prefix of steamModified) {
    const at = lower.indexOf(prefix);
    if (at < 0) continue;
    const start = at + prefix.length;
    const end = Math.min(...steamAge.map((word) => lower.indexOf(` ${word}`, start)).filter((index) => index >= 0), text.length);
    const date = text.slice(start, end).trim();
    return date && date.length <= 40 && /\d/.test(date) ? date : undefined;
  }
}

/** Steam's cloud conflict, when its two choices can be told apart without doubt. */
function steamSaveConflict(prompt: Prompt | null) {
  const buttons = prompt?.controls.filter((control) => control.enabled && control.kind === "button") ?? [];
  const pick = (side: SaveSide) => buttons.filter((control) => steamSaveLabels[side].some((label) => plain(control.name).toLocaleLowerCase().startsWith(label)));
  const [local, cloud] = [pick("local"), pick("cloud")];
  if (local.length !== 1 || cloud.length !== 1 || local[0] === cloud[0]) return null;
  return { local: local[0], cloud: cloud[0], localDate: steamDate(local[0].name), cloudDate: steamDate(cloud[0].name) };
}
type SteamLocal = { copy: SaveCopy; complete: boolean };

export function SteamDialogFrame({ id, provider = "steam" }: { id: string; provider?: "steam" | "xenia" }) {
  const xenia = provider === "xenia";
  const [notice, setNotice] = useState<Notice | null>(null);
  const [error, setError] = useState<string>();
  const [sending, setSending] = useState(false);
  const [canScrollText, setCanScrollText] = useState(false);
  const textViewport = useRef<HTMLDivElement>(null);
  const inFlight = useRef(false);
  const reduced = useReducedMotion();

  useEffect(() => {
    if (!isTauri) return;
    let stop = () => {};
    let ended = false;
    let received = false;
    void listen<Notice>("game-launch-dialog", ({ payload }) => {
      if (ended || payload.id !== id) return;
      received = true;
      setNotice((before) => before && before.launch > payload.launch ? before : payload);
      setError(undefined);
    }).then((unlisten) => {
      if (ended) { unlisten(); return; }
      stop = unlisten;
      return invoke<Notice | null>(xenia ? "xenia_launch_prompt" : "steam_launch_prompt", { id }).then((current) => {
        if (!ended && !received) setNotice(current);
      });
    }).catch(() => {});
    return () => { ended = true; stop(); };
  }, [id, xenia]);

  const prompt = notice?.phase === "proxy" ? notice.prompt : null;
  const saveConflict = xenia ? null : steamSaveConflict(prompt);
  // Andrea, 24 Dec: Steam's questions are Steam's own windows. Of Steam, Aster draws only the choice between
  // two saves, which it backs up; while Steam is waited for or read, nothing is drawn over the finestra d'avvio.
  const active = notice?.id === id && notice.phase !== "closed" && notice.phase !== "auto" && notice.phase !== "native"
    && (xenia || !!saveConflict);
  const [steamLocal, setSteamLocal] = useState<SteamLocal | null>();
  const [saveError, setSaveError] = useState<string>();
  const [keeping, setKeeping] = useState<SaveSide>();
  // Whether Aster's own Steam session can read the Steam Cloud copy, so it is kept before «This PC» overwrites
  // it. The download starts as soon as the conflict shows, while the player chooses.
  const [cloudKept, setCloudKept] = useState<boolean>();
  const cloudCheck = useRef<Promise<boolean>>(undefined);
  // The choices whose overwritten copy turned out impossible to keep. Steam wasn't answered; confirmed again,
  // such a choice goes on without a copy, and the confirmation says so.
  const [noCopy, setNoCopy] = useState<SaveSide[]>([]);
  const conflictShown = !!saveConflict;
  // The copy the player already chose on the finestra d'avvio before this launch (save_conflict_steam.rs),
  // with the overwritten one already kept: Steam's window gets that answer without asking again.
  // Undefined while asked, null when there is none.
  const [chosen, setChosen] = useState<SaveSide | null>();
  const pressedChosen = useRef(false);
  useEffect(() => {
    if (!conflictShown || !isTauri) return;
    let live = true;
    void invoke<string | null>("steam_save_chosen", { id })
      .then((value) => { if (live) setChosen(value === "local" || value === "cloud" ? value : null); })
      .catch(() => { if (live) setChosen(null); });
    return () => { live = false; pressedChosen.current = false; setChosen(undefined); };
  }, [conflictShown, id]);
  const choosing = chosen === null;
  useEffect(() => {
    if (!choosing || !isTauri) return;
    let live = true;
    void invoke<SteamLocal | null>("steam_local_saves", { id }).then((value) => { if (live) setSteamLocal(value); })
      .catch(() => { if (live) setSteamLocal(null); });
    const check = invoke<boolean>("prepare_steam_cloud_saves", { id }).catch(() => false);
    cloudCheck.current = check;
    void check.then((value) => { if (live) setCloudKept(value); });
    return () => { live = false; cloudCheck.current = undefined; setCloudKept(undefined); setNoCopy([]); };
  }, [choosing, id]);
  const waiting = notice?.phase === "checking";
  const busy = sending || !!notice?.responding || waiting;
  const blocked = !xenia && (notice?.phase === "license" || notice?.phase === "fallback");
  const title = prompt?.title ?? (xenia ? "Xenia" : blocked ? t("Steam launch paused") : prompt ? t("Steam needs your response") : "Steam");
  const buttons = prompt?.controls.filter(({ kind }) => kind === "button") ?? [];
  const cancel = prompt?.controls.find(({ name, kind, enabled }) =>
    enabled && kind === "button" && cancelLabels.includes(
      name.replace(/\s*\(&.\)\s*$/, "").replace(/&/g, "").trim().replace(/[.…]+$/, "").toLocaleLowerCase()))
    // Steam's ways to start end with «Play» and «Cancel», in that order in every language.
    ?? (!xenia && buttons.length === 2 && prompt?.controls.some(({ kind }) => kind === "radio") ? buttons[1] : undefined);
  const firstAllowed = cancel ?? prompt?.controls.find(({ enabled }) => enabled);
  // Andrea, 22 Dec: a game with more than one way to start asks only which one. A starts it, B backs out:
  // Steam's own «Play» and «Cancel» are pressed for the player and are not rows of their own.
  const ways = !xenia && prompt ? prompt.controls.filter(({ kind }) => kind === "radio") : [];
  const starts = prompt?.controls.filter((control) => control.kind === "button" && control.enabled && control !== cancel) ?? [];
  const start = ways.length > 0 && starts.length === 1 ? starts[0] : undefined;
  const wanted = useRef<string | undefined>(undefined);
  useEffect(() => {
    if (!start || busy || !wanted.current) return;
    const way = ways.find(({ name }) => name === wanted.current);
    if (!way) { wanted.current = undefined; return; }
    // Steam has taken the choice: now its «Play» is pressed.
    if (way.selected) { wanted.current = undefined; choose(start); }
  });
  // The ways Steam offers are remembered, so the game's Properties can show them; a way marked «always» there
  // or here answers Steam's question for the player. Steam's own box is left alone: it would stop Steam asking,
  // and the choice could no longer be changed from Aster.
  const savedWays = useStore((state) => state.settings?.aster?.steamLaunchWays?.[id]);
  const [always, setAlways] = useState(false);
  const wayNames = ways.map(({ name }) => name);
  const wayList = wayNames.join("\n");
  const offered = !!start;
  const rememberWays = (kept: string | undefined) => {
    const all = useStore.getState().settings?.aster?.steamLaunchWays ?? {};
    void patchAster({ steamLaunchWays: { ...all, [id]: { options: wayList.split("\n"), ...(kept ? { always: kept } : {}) } } }).catch(() => {});
  };
  useEffect(() => {
    if (!offered || savedWays?.options.join("\n") === wayList) return;
    rememberWays(savedWays?.always && wayNames.includes(savedWays.always) ? savedWays.always : undefined);
  }, [offered, wayList, id]);
  const presetName = savedWays?.always ?? (picked?.answered && picked.launch === prompt?.launch ? picked.way : undefined);
  const preset = start && presetName ? ways.find(({ name, enabled }) => enabled && name === presetName) : undefined;
  useEffect(() => offered ? () => { if (picked) picked.answered = true; } : undefined, [offered]);
  const presetUsed = useRef(false);
  // Steam did not take the remembered way in a few seconds: the question is shown after all.
  const [presetLate, setPresetLate] = useState(false);
  const hasPreset = !!preset;
  useEffect(() => { if (!offered) { presetUsed.current = false; setAlways(false); } }, [offered]);
  useEffect(() => {
    if (!hasPreset) { setPresetLate(false); return; }
    const timer = window.setTimeout(() => setPresetLate(true), 5000);
    return () => window.clearTimeout(timer);
  }, [hasPreset]);
  // No way chosen for good, or Steam did not take it: Steam's own window asks.
  const handOver = !xenia && !!prompt && !saveConflict && (!preset || presetLate);
  const askedLaunch = prompt?.launch;
  useEffect(() => {
    if (handOver && askedLaunch !== undefined) void invoke("steam_launch_show", { launch: askedLaunch }).catch(() => {});
  }, [handOver, askedLaunch]);
  useEffect(() => {
    if (!preset || !start || busy || presetUsed.current) return;
    presetUsed.current = true;
    if (preset.selected) choose(start); else { wanted.current = preset.name; choose(preset); }
  });
  const shared = useFamilyLaunchHint(active && !xenia && notice?.phase === "fallback" ? id : undefined);
  const text = blocked ? (notice?.phase === "license"
    ? t("Reading the Steam dialog…")
    : t(shared ? "A shared copy may be in use. Try launching the game again later."
      // Steam asked without a window Aster can find yet: it comes in front as soon as it shows.
      : "Waiting for Steam…"))
    : prompt?.text.join("\n");

  useLayoutEffect(() => {
    const viewport = textViewport.current;
    if (!active || !viewport) { setCanScrollText(false); return; }
    viewport.scrollTop = 0;
    const measure = () => setCanScrollText(viewport.scrollHeight > viewport.clientHeight + 1);
    measure();
    const resize = new ResizeObserver(measure);
    resize.observe(viewport);
    for (const paragraph of viewport.children) resize.observe(paragraph);
    return () => resize.disconnect();
  }, [active, text]);

  async function perform(command: string, args: Record<string, number>) {
    if (busy || inFlight.current) return;
    inFlight.current = true;
    setSending(true);
    setError(undefined);
    try { await invoke(command, args); }
    catch (reason) { setError(errorText(reason)); }
    finally {
      inFlight.current = false;
      setSending(false);
    }
  }

  const choose = (control: Control) => {
    if (!prompt || !control.enabled) return;
    const args = { launch: prompt.launch, version: prompt.version, controlId: control.id };
    void perform(xenia ? "xenia_launch_respond" : "steam_launch_respond", args);
  };
  const back = () => {
    if (xenia) {
      if (!prompt || sending || inFlight.current) return;
      inFlight.current = true;
      setSending(true);
      void invoke("xenia_launch_cancel", { launch: prompt.launch, version: prompt.version }).then(() => {
        useStore.setState((state) => state.launching?.id === id ? { launching: null } : state);
      }).catch((reason) => setError(errorText(reason))).finally(() => {
        inFlight.current = false;
        setSending(false);
      });
      return;
    }
    if (busy) return;
    if (cancel) { choose(cancel); return; }
    useStore.setState((state) => state.launching?.id === id ? { launching: null } : state);
    void dismissNativeCurtain(id);
  };
  // The ways to start are the choices of Aster's own question card, the one every other question uses.
  const startActions: AccountAction[] = start ? [...ways.filter(({ enabled }) => enabled).map((control): AccountAction => ({
    id: String(control.id), icon: "play", label: control.name, scroll: true,
    run: () => {
      if (always) rememberWays(control.name);
      if (prompt) picked = { launch: prompt.launch, way: control.name, answered: false };
      if (control.selected) choose(start); else { wanted.current = control.name; choose(control); }
    },
  })), {
    id: "always", icon: "none", scroll: true, checked: always, run: () => setAlways((on) => !on),
    label: prompt?.controls.find(({ kind }) => kind === "checkbox")?.name ?? t("Always use this option"),
  }] : [];
  const rows: PanelRow[] = (prompt?.controls ?? []).map((control) => ({
    id: String(control.id), label: xenia ? t(control.name) : control.name,
    pressed: control.kind === "button" ? undefined : !!control.selected,
    disabled: busy || !control.enabled,
    leading: <AsterIcon name={xenia ? "gamepad" : control.kind === "button" ? "steam" : control.selected ? "setupChecklist" : "square"} />,
    run: () => choose(control),
  }));


  useInput((action, repeat) => {
    if (xenia && action === "b" && !repeat) return back();
    if (busy || repeat && (action === "a" || action === "b")) return "silent";
    if (canScrollText && (action === "lt" || action === "rt")) {
      const viewport = textViewport.current;
      if (viewport) viewport.scrollBy({
        top: viewport.clientHeight * (action === "lt" ? -.8 : .8),
        behavior: navigationScrollBehavior(!!reduced),
      });
      return;
    }
    return false;
  }, priority + 1, active);

  // Steam's cloud conflict is asked like Aster's own: which copy, then a confirmation. Steam's window gets the
  // matching answer only once the copy it overwrites is kept: this PC's files, or the Steam Cloud copy when
  // Aster's own Steam session can read it. When keeping fails, Steam isn't answered.
  const keepSave = async (keep: SaveSide) => {
    if (!saveConflict || busy || keeping) return;
    setSaveError(undefined);
    const command = noCopy.includes(keep) ? undefined : keep === "cloud" ? "keep_steam_local_saves"
      : await (cloudCheck.current ?? Promise.resolve(false)) ? "keep_steam_cloud_saves" : undefined;
    if (command) {
      setKeeping(keep);
      let kept: string;
      try { kept = await invoke<string>(command, { id }); }
      catch (reason) { setSaveError(errorText(reason)); return; }
      finally { setKeeping(undefined); }
      // No copy can be made, now or on another try: Steam isn't answered, and the confirmation asks again.
      if (kept === "noCopy") {
        setNoCopy((sides) => [...sides, keep]);
        setSaveError(t(keep === "cloud" ? "Aster couldn't copy this PC's saves" : "Aster couldn't copy the Steam Cloud save"));
        return;
      }
    }
    void invoke("steam_save_choice", { id, choice: keep }).catch(() => {});
    choose(keep === "local" ? saveConflict.local : saveConflict.cloud);
  };
  // Once, with the choice made before the launch. When Steam doesn't take it, its window comes in front.
  useEffect(() => {
    if (!chosen || !saveConflict || busy || pressedChosen.current) return;
    pressedChosen.current = true;
    choose(chosen === "local" ? saveConflict.local : saveConflict.cloud);
  });
  const bothDated = !!saveConflict?.localDate && !!saveConflict.cloudDate;
  const localCopy: SaveCopy = { ...steamLocal?.copy, ...(bothDated || !steamLocal?.copy.modified ? { modified: null, modifiedText: saveConflict?.localDate } : {}) };
  const cloudCopy: SaveCopy = { modifiedText: saveConflict?.cloudDate };
  const steamGame = gameById(id);
  if (active && start && prompt && preset && !presetLate) return null;
  if (active && start && prompt) return <AnimatePresence>
    <motion.div key="steam-launch-options" className="steam-dialog-options" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
      transition={{ duration: reduced ? .12 : .25 }}>
      <AccountCard role="alertdialog" service="Steam" title={steamGame?.name || prompt.title} intro={prompt.text.join(" ")} busy={busy}
        inputPriority={priority + 2} backLabel="Cancel" onClose={back} actions={startActions} feedback={error}
        initialAction={String((ways.find(({ selected, enabled }) => selected && enabled) ?? ways.find(({ enabled }) => enabled) ?? ways[0]).id)} />
      <HintBar />
    </motion.div>
  </AnimatePresence>;
  if (active && saveConflict) return <AnimatePresence>
    <motion.div key="steam-save-conflict" className="save-conflict" initial={{ opacity: 1 }} exit={{ opacity: 0 }}
      transition={{ duration: reduced ? .12 : .25 }}>
      <SaveConflictChooser name={steamGame?.name ?? ""} local={localCopy} cloud={cloudCopy} priority={priority + 3}
        busy={keeping ? t(keeping === "cloud" ? "Copying this PC's saves…" : "Copying the Steam Cloud save…")
          : chosen ? t("Applying your choice…")
          : busy || chosen === undefined ? t("Waiting for Steam…") : undefined} error={saveError ?? error}
        note={(keep) => steamCopyNote(keep, noCopy.includes(keep) || keep === "local" && !cloudKept, steamLocal?.complete === false)}
        onConfirm={(keep) => void keepSave(keep)} onCancel={back} />
      <HintBar />
    </motion.div>
  </AnimatePresence>;

  return <AnimatePresence>
    {active && <motion.div key="steam-launch-question" className="steam-dialog-shade"
      initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
      transition={{ duration: reduced ? .12 : .25 }}>
      <section className="steam-dialog-frame" role="dialog" aria-modal="true" aria-label={title} aria-busy={busy}>
        <h2>{title}</h2>
        <PanelList key={`${notice.launch}-${notice.phase}`} title={title} rows={rows} embedded themedScroll syncFocus settingsRows entryAnimation={false}
          initialId={xenia && firstAllowed ? String(firstAllowed.id) : cancel ? String(cancel.id) : undefined} inputPriority={priority}
          focusEmpty={blocked} onClose={back} backLabel={xenia || cancel ? "Cancel" : "Close"}
          extraHints={canScrollText ? [[["lt", "rt"], "Scroll"]] : undefined}>
          {blocked && <div ref={textViewport} className="steam-dialog-text"><p>{text}</p></div>}
          {prompt && <div ref={textViewport} className="steam-dialog-text">{xenia
            ? <p>{t("Xenia is for games from your Xbox 360. Its team does not support unauthorized copies. Open the quickstart guide?")}</p>
            : prompt.text.map((text, index) => <p key={index}>{text}</p>)}</div>}
          {busy && <AsterLoader caption={xenia ? t("Waiting for {name}…", { name: "Xenia" })
            : t(waiting ? "Reading the Steam dialog…" : "Waiting for Steam…")} />}
          {error && <p className="steam-dialog-status" role="alert">{error}</p>}
        </PanelList>
        {!busy && <HintBar />}
      </section>
    </motion.div>}
  </AnimatePresence>;
}
