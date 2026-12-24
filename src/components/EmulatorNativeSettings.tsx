import { invoke } from "@tauri-apps/api/core";
import { motion, useIsPresent } from "motion/react";
import { useEffect, useRef, useState } from "react";
import { errorText, t } from "../i18n";
import { Layer, useInput } from "../input";
import { sliderJump } from "../rightStick";
import { useHints } from "./Hints";
import { sliderSound } from "../sound";
import { useStore } from "../store";
import { ActionConfirmation } from "./ActionConfirmation";
import { AsterIcon } from "./AsterIcon";
import { AsterLoader } from "./AsterLoader";
import { FolderPicker } from "./FolderPicker";
import { EmulatorMark } from "./EmulatorMark";
import { PanelList, type PanelRow } from "./PanelList";
import { SettingsContext } from "./SettingsContext";
import { nativeSettingHelp } from "../locales/native-setting-help";

const sections = [
  ["CPU", "cpu", "Change how the emulator runs the console's processors."],
  ["Graphics", "video", "Change how the emulator renders and scales the game."],
  ["Performance", "activity", "Adjust timing and the work the emulator does while running the game."],
  ["Audio", "audioOutput", "Change how the emulator produces and outputs game audio."],
  ["System", "emulator", "Change the system settings seen by emulated games."],
  ["Controls", "gamepad", "Change how the emulator handles controllers."],
  ["Saves", "diskDrive", "Change how the emulator handles save states."],
  ["Interface", "settings", "Change the information and notifications displayed by the emulator."],
] as const;

type NativeSetting = {
  id: string;
  label: string;
  group: typeof sections[number][0];
  options: [string, string][];
  selected: string | null;
  effective: string;
  general: boolean;
  folder: boolean;
  /** A RetroArch core's own option: listed under «Core settings». */
  core?: string | null;
};

/** Andrea, 10 Dec: «Prima del nome del core metti sempre il nome della console e poi il nome del core tra parentesi
 *  quadra». Only the cores of the consoles Aster runs through RetroArch. */
export const CORE_NAMES: Record<string, [string, string]> = {
  fceumm_libretro: ["NES / Famicom Disk System", "FCEUmm"],
  mesen_libretro: ["NES / Famicom Disk System", "Mesen"],
  nestopia_libretro: ["NES / Famicom Disk System", "Nestopia"],
  snes9x_libretro: ["SNES", "Snes9x"],
  bsnes_libretro: ["SNES", "bsnes"],
  gambatte_libretro: ["Game Boy / Game Boy Color", "Gambatte"],
  mgba_libretro: ["Game Boy / Game Boy Color / Game Boy Advance", "mGBA"],
  gpsp_libretro: ["Game Boy Advance", "gpSP"],
  mupen64plus_next_libretro: ["Nintendo 64", "Mupen64Plus-Next"],
  parallel_n64_libretro: ["Nintendo 64", "ParaLLEl N64"],
  melondsds_libretro: ["Nintendo DS", "melonDS DS"],
  desmume_libretro: ["Nintendo DS", "DeSmuME"],
  genesis_plus_gx_libretro: ["Master System / Mega Drive / Sega CD", "Genesis Plus GX"],
  fbneo_libretro: ["Arcade", "FinalBurn Neo"],
  dosbox_pure_libretro: ["DOS", "DOSBox Pure"],
  scummvm_libretro: ["ScummVM", "ScummVM"],
  picodrive_libretro: ["Master System / Mega Drive", "PicoDrive"],
};
const coreName = (core: string) => { const [consoles, name] = CORE_NAMES[core] ?? ["", core]; return consoles && consoles !== name ? `${consoles} [${name}]` : name; };
const CORES_ROW = "__cores";
const RESET_ROW = "__reset";

const INHERIT = "__inherit";
type GameSettings = { profile: string; rows: NativeSetting[] };

function inheritLabel(setting: Pick<NativeSetting, "general" | "group">, emulator: string) {
  return setting.general
    ? t(setting.group === "Audio" ? "Use Emulation audio" : "Use Emulation graphics")
    : t("Use {emulator} settings", { emulator });
}

/** Andrea, 10 Dec (E85): which step of the resolution is about 1080p, 1440p and 4K, worked out from each
 *  console's native height (PS2 448, PS1 and 3DS 240, PSP 272, Vita 544, PS3 and Xbox 360 720, Switch 1080 on a TV,
 *  GameCube/Wii and Xbox 528/480, Dreamcast 480). */
const resolutionMarks: Record<string, [string, string, string]> = {
  pcsx2: ["3×", "4×", "6×"], duckstation: ["4×", "6×", "9×"], ppsspp: ["4×", "5×", "8×"], rpcs3: ["1.5×", "2×", "3×"],
  eden: ["1×", "1.25×", "2×"], azahar: ["4×", "6×", "9×"], vita3k: ["2×", "2.75×", "4×"], xbased: ["2×", "3×", "4×"],
  dolphin: ["2×", "3×", "4×"], flycast: ["2×", "3×", "4.5×"],
};
const resolutionLabels = new Set(["Internal resolution", "Resolution scale", "Horizontal internal resolution scale", "Vertical internal resolution scale"]);

/** How a native setting is shown: a switch for Off/On, a slider for a scale of numbers, otherwise a dropdown. */
export function controlKind(setting: Pick<NativeSetting, "options" | "folder">): "toggle" | "slider" | "dropdown" {
  if (setting.folder) return "dropdown";
  const labels = setting.options.map(([, text]) => text);
  if (labels.length === 2 && labels.includes("On") && labels.includes("Off")) return "toggle";
  if (labels.length >= 3 && labels.every(text => /^[−+-]?\d/.test(text))) return "slider";
  return "dropdown";
}

// Native sliders can contain a more precise value saved outside Aster. Keep
// that value until the user actually moves the slider, even on a round trip.
function sliderPosition(row: NativeSetting) {
  const exact = row.options.findIndex(([id]) => id === row.effective);
  if (exact >= 0) return { at: exact, text: row.options[exact][1] };
  const value = Number(row.effective);
  const ids = row.options.map(([id]) => Number(id));
  if (!Number.isFinite(value) || !ids.every(Number.isFinite)) return { at: 0, text: row.effective };
  const at = ids.reduce((best, id, index) => Math.abs(id - value) < Math.abs(ids[best] - value) ? index : best, 0);
  const percent = row.options.every(([, text]) => text.endsWith("%"));
  const max = ids[ids.length - 1];
  if (percent && ids[0] === 0 && max > 0) {
    const scale = parseFloat(row.options[row.options.length - 1][1]) / max;
    return { at, text: String(Math.round(value * scale)) + "%" };
  }
  return { at, text: row.effective + (row.options.every(([, text]) => text.endsWith(" ms")) ? " ms" : "") };
}

// Native option IDs can be unrelated to their displayed values and the intervals can vary.
// Only jump on increasing scalar scales, leaving resolutions and aspect ratios alone.
function nativeSliderJump(options: NativeSetting["options"], at: number, action: "lb" | "rb") {
  const values = options.map(([, label]) => Number(label.replace("−", "-").match(/^([+-]?\d+(?:\.\d+)?)(?:%|×.*| (?:frames|ms|slots|Hz|dB|px))?$/)?.[1]));
  if (!values.every((value, i) => Number.isFinite(value) && (!i || value > values[i - 1]))) return undefined;
  const target = sliderJump(action, values[at], values[0], values[values.length - 1]);
  if (target === undefined) return at;
  const direction = action === "lb" ? -1 : 1;
  let best = at;
  for (let i = at + direction; i >= 0 && i < values.length; i += direction) {
    if (best !== at && Math.abs(values[i] - target) >= Math.abs(values[best] - target)) break;
    best = i;
  }
  return best;
}

export function EmulatorNativeSettings({ id: profileId, game, onClose, embedded }: {
  id?: string; onClose: () => void; embedded?: { active: boolean; activate: () => void };
  /** Andrea, 14 Dec: the same page for one game alone («Ogni impostazione in questa pagina si applica solo a
   *  questo gioco»), for the emulators that keep settings per game. The profile then comes with the answer. */
  game?: { id: string; name: string };
}) {
  const [gameProfile, setGameProfile] = useState<string>();
  const id = profileId ?? gameProfile;
  const name = useStore(state => state.settings?.aster?.emulatorProfiles?.find(item => item.id === id)?.name) ?? t("Emulator");
  const preset = useStore(state => state.settings?.aster?.emulatorProfiles?.find(item => item.id === id)?.preset);
  const present = useIsPresent();
  const active = present && (!embedded || embedded.active);
  const [values, setValues] = useState<NativeSetting[]>();
  const [error, setError] = useState("");
  const [folder, setFolder] = useState<NativeSetting>();
  // Andrea, 10 Dec: «un menu "Impostazioni dei core" che apre l'elenco core e dentro ognuno c'è una schermata come
  // quella di impostazione dell'emulatore». null: the emulator's page; "list": the cores; otherwise one core.
  const [corePage, setCorePage] = useState<string | null>(null);
  const [lastCore, setLastCore] = useState<string>();
  // Andrea, 10 Dec: «occhio alle transizioni tra le pagine che non mostrino il fondo delle impostazioni o facciano
  // flash». The pages change with Settings' own page transition: one picture fades into the next, nothing between.
  // The list's own entry animation plays only when the screen opens: replayed under the cross-fade it would
  // flash the page behind for a frame.
  const navigated = useRef(false);
  // Andrea, 11 Dec (E69, after E61): the cross-fade still let Settings' main page show for an instant between
  // RetroArch, Core settings and a console. «Piuttosto togli il fade solo per quelle pagine»: they change in place.
  const goTo = (page: string | null) => { navigated.current = true; setCorePage(page); };
  type Draft = { at: number; value: string };
  const [direct, setDirect] = useState<Record<string, Draft>>({});
  const pending = useRef(new Map<string, Draft>());
  const timer = useRef<number | undefined>(undefined);
  const writes = useRef(Promise.resolve());
  const generation = useRef(0);
  useEffect(() => {
    let current = true;
    setDirect({});
    void (game
      ? invoke<GameSettings>("emulator_game_settings", { game: game.id }).then(next => { if (current) setGameProfile(next.profile); return next.rows; })
      : invoke<NativeSetting[]>("emulator_native_settings", { id: profileId })
    ).then(next => {
      if (current) setValues(next);
    }).catch(error => {
      if (current) setError(errorText(error));
    });
    return () => {
      current = false;
      flushDirect();
      generation.current++;
    };
  }, [profileId, game?.id]);

  // Each response contains the whole profile. Apply writes in order and keep
  // newer stick positions visible until their own write completes.
  function save(key: string | null, value: string | null, draft?: Draft) {
    const session = generation.current;
    writes.current = writes.current.then(async () => {
      try {
        const updated = game
          ? (await invoke<GameSettings>("save_emulator_game_setting", { game: game.id, key, value })).rows
          : key === null ? await invoke<NativeSetting[]>("reset_emulator_native_settings", { id })
          : await invoke<NativeSetting[]>("save_emulator_native_setting", { id, key, value });
        if (session === generation.current) setValues(updated);
      } catch (issue) {
        if (session === generation.current) setError(errorText(issue));
      } finally {
        if (draft && key && session === generation.current) setDirect(previous => {
          if (previous[key] !== draft) return previous;
          const next = { ...previous };
          delete next[key];
          return next;
        });
      }
    });
  }

  function flushDirect() {
    window.clearTimeout(timer.current);
    for (const [key, draft] of pending.current) save(key, draft.value, draft);
    pending.current.clear();
  }

  function adjustDirect(row: NativeSetting, at: number) {
    const draft = { at, value: row.options[at][0] };
    setError("");
    setDirect(previous => ({ ...previous, [row.id]: draft }));
    pending.current.set(row.id, draft);
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(flushDirect, 350);
  }

  function select(setting: NativeSetting, option: string) {
    const value = option === INHERIT ? null : option;
    if (value === (direct[setting.id]?.value ?? setting.selected)) return;
    flushDirect();
    setError("");
    save(setting.id, value);
  }

  const [resetting, setResetting] = useState(false);
  function restore() {
    setResetting(false);
    flushDirect();
    setError("");
    save(null, null);
  }

  const [slider, setSlider] = useState<{ id: string; at: number; initial: number }>();
  const sliderSetting = slider && values?.find(item => item.id === slider.id);
  function commitSlider() {
    if (!slider || !sliderSetting) return setSlider(undefined);
    const option = sliderSetting.options[slider.at];
    setSlider(undefined);
    if (slider.at !== slider.initial && option && option[0] !== (direct[slider.id]?.value ?? sliderSetting.effective)) void select(sliderSetting, option[0]);
  }
  const editingSlider = active && !folder && !!sliderSetting;
  useInput((action) => {
    if (!slider || !sliderSetting) return false;
    if (action === "a" || action === "b") return commitSlider();
    if (action === "left" || action === "right" || action === "lb" || action === "rb") {
      const next = action === "lb" || action === "rb"
        ? nativeSliderJump(sliderSetting.options, slider.at, action)
        : slider.at + (action === "left" ? -1 : 1);
      if (next === undefined) return "silent";
      if (next === slider.at || next < 0 || next >= sliderSetting.options.length) return "edge";
      sliderSound(slider.at, next, sliderSetting.options.length - 1);
      setSlider({ ...slider, at: next });
      return;
    }
    return "silent";
  }, Layer.modal + (embedded ? 2 : 0) + 1, editingSlider);
  useHints([["dpadx", "Adjust"], ["a", "Done"], ["b", "Done"]], Layer.modal + (embedded ? 2 : 0) + 1, editingSlider);
  const cores = [...new Set((values ?? []).flatMap(row => row.core ? [row.core] : []))]
    .sort((a, b) => coreName(a).localeCompare(coreName(b)));
  const shown = (values ?? []).filter(row => (row.core ?? null) === (corePage === "list" ? "\0" : corePage));
  const settingRows = sections.flatMap(([section, icon]) => shown.filter(row => row.group === section).map((row, index): PanelRow => {
    const label = t(row.label);
    const effective = t(row.options.find(([id]) => id === row.effective)?.[1] ?? row.effective);
    const base = { id: row.id, label, leading: <AsterIcon name={icon} />, sectionTitle: index === 0 ? t(section) : undefined };
    // Andrea, 10 Dec (E68): «usa tendine, toggle, e slider». Off/On is a switch, a scale of numbers is a slider,
    // everything else stays a dropdown.
    const kind = controlKind(row);
    if (kind === "toggle") {
      const on = row.options.find(([, text]) => text === "On")?.[0];
      const off = row.options.find(([, text]) => text === "Off")?.[0];
      const isOn = row.effective === on;
      return { ...base, checked: isOn, run: () => { if (on && off) void select(row, isOn ? off : on); },
        value: <span aria-hidden="true" className={`switch${isOn ? " on" : ""}`}><span /></span> };
    }
    if (kind === "slider") {
      const editing = slider?.id === row.id;
      const position = sliderPosition(row);
      const at = editing ? slider.at : direct[row.id]?.at ?? position.at;
      return { ...base, hint: "Adjust",
        run: () => editing ? commitSlider() : setSlider({ id: row.id, at, initial: at }),
        scale: { value: at, max: Math.max(1, row.options.length - 1), editing,
          text: t(!direct[row.id] && at === position.at ? position.text : row.options[at][1]),
          onDirectChange: editing ? undefined : next => adjustDirect(row, next),
          onChange: (next) => setSlider({ id: row.id, at: next, initial: editing ? slider.initial : at }) } };
    }
    return {
      ...base,
      choice: {
        value: row.selected ?? INHERIT,
        display: effective || t("None"),
        options: [{ id: INHERIT, label: inheritLabel(row, name) }, ...(row.folder
          ? [{ id: "__choose", label: t("Choose folder") }]
          : row.options.map(([id, label]) => ({ id, label: t(label) })))],
        onSelect: option => { if (option === "__choose") setFolder(row); else void select(row, option); },
      },
    };
  }));
  const resetRow: PanelRow[] = corePage === null && values?.length ? [{ id: RESET_ROW, label: t(game ? "Use the emulator’s global settings" : "Restore Aster’s settings"),
    leading: <AsterIcon name="restore" />, sectionTitle: t("Reset"), run: () => setResetting(true) }] : [];
  const rows: PanelRow[] = corePage === "list"
    ? cores.map((core): PanelRow => ({ id: core, label: coreName(core), leading: <AsterIcon name="emulator" />,
      run: () => { setLastCore(core); goTo(core); } }))
    : corePage === null && cores.length
      ? [{ id: CORES_ROW, label: t("Core settings"), leading: <AsterIcon name="emulator" />, sectionTitle: t("Cores"),
        run: () => goTo("list") }, ...settingRows, ...resetRow]
      : [...settingRows, ...resetRow];
  const back = () => corePage === null ? onClose() : goTo(corePage === "list" ? null : "list");
  const heading = corePage && corePage !== "list" ? coreName(corePage) : corePage === "list" ? t("Core settings") : name;
  const description = (row: PanelRow, choiceId?: string) => {
    if (row.id === RESET_ROW) {
      return <SettingsContext item={{ id: row.id, label: row.label, icon: "restore",
        description: t(game ? "Removes this game’s own settings: it goes back to using the settings of {emulator}."
          : "Puts every setting on this page back to the value Aster chose for {emulator}.", { emulator: name }) }} />;
    }
    if (row.id === CORES_ROW || CORE_NAMES[row.id] || (corePage === "list" && cores.includes(row.id))) {
      return <SettingsContext item={{ id: row.id, label: row.label, icon: "emulator",
        description: t("Each console runs in a RetroArch core: these are the settings of the core that actually plays the game.") }} />;
    }
    const setting = values?.find(item => item.id === row.id);
    const [, icon, help] = sections.find(([section]) => section === setting?.group) ?? sections[0];
    const automatic = setting?.general && (choiceId === INHERIT || (!choiceId && setting.selected == null));
    // Andrea, 10 Dec (E67): «per ogni opzione ci vuole a destra la spiegazione», not only the section's line.
    // «Adaptive» is RPCS3's alone: Eden explains its own modes, the other emulators the plain sync.
    const explanation = !setting ? undefined : setting.label === "Screen layout" && setting.core === "desmume_libretro"
      ? "Arrange the Nintendo DS screens vertically or side by side, show one screen, or give one screen more space with Hybrid."
      : setting.label === "Vertical sync" && preset === "cemu"
      ? "Syncs frames with the display to reduce tearing. Triple buffering adds a frame buffer. Match emulated display follows the Wii U’s display timing with Vulkan."
      : setting.label === "VSync" && preset === "eden"
      ? "Syncs frames with your screen to stop tearing. FIFO is the classic sync; Mailbox shows the newest frame with little delay; FIFO Relaxed syncs only when the game keeps up; Immediate doesn't sync and can tear."
      : setting.label === "VSync" && preset !== "rpcs3" ? nativeSettingHelp["Vertical sync"] : nativeSettingHelp[setting.label];
    const marks = setting && resolutionLabels.has(setting.label) && preset ? resolutionMarks[preset] : undefined;
    const reference = preset === "xenia" && setting?.label === "Vertical internal resolution scale"
      ? " " + t("For a game rendered at 720p, 2× and 3× give 1440 and 2160 pixels of internal height.")
      : marks ? " " + t("For reference: {a} is about 1080p, {b} about 1440p (2K) and {c} about 4K.", { a: marks[0], b: marks[1], c: marks[2] }) : "";
    return <SettingsContext item={{ id: row.id, label: row.label, icon, description: t(explanation ?? help) + reference }}
      choice={automatic ? t(setting?.group === "Audio" ? "Value from Emulation audio" : "Value from Emulation graphics")
        : game ? t("Applies only to this game") : t("Saved in {emulator} configuration", { emulator: name })} />;
  };

  const body = <><PanelList key={corePage ?? "emulator"} title={heading} rows={rows} onClose={back} active={active && !folder && !resetting} embedded
    initialId={corePage === "list" ? lastCore : corePage === null && lastCore ? CORES_ROW : undefined}
    inputPriority={Layer.modal + (embedded ? 2 : 0)} themedScroll settingsRows canonical syncFocus entryAnimation={!navigated.current} context={(row, _, choiceId) => description(row, choiceId)}>
    {error && <p className="emulation-graphics-error" role="alert">{error}</p>}
    {/* Andrea, 10 Dec (E84): saving a value showed this loader under the list for a moment and the whole page
        jumped down and back. Only the first load shows it. */}
    {!values && !error && <AsterLoader decorative />}
  </PanelList>
  {folder && <FolderPicker cancelDirect initial={folder.effective.includes(":") ? folder.effective : null}
    title={t(folder.label)} priority={Layer.modal + 3} onDone={path => {
      if (path) void select(folder, path);
      setFolder(undefined);
    }} />}
  {resetting && <ActionConfirmation title={t(game ? "Use the global settings of {emulator}?" : "Restore Aster’s settings for {emulator}?", { emulator: name })}
    description={t(game ? "Every choice made on this page for this game is removed, and the game goes back to the settings of {emulator}."
      : "Every choice you made on this page is undone. Games, saves and the emulator’s other settings stay as they are.", { emulator: name })}
    confirmLabel={t(game ? "Use global settings" : "Restore")} priority={Layer.modal + 4} showCancel close={() => setResetting(false)} confirm={() => void restore()} />}
  </>;
  if (embedded) return <section className="emulator-native-settings" onPointerDown={embedded.activate}>
    <header className="aster-panel-heading"><h2>{heading}</h2></header>
    {body}
  </section>;
  return <motion.section className="aster-modal emulator-native-settings aster-screen-enter" role="dialog" aria-modal="true" aria-label={name}
    inert={!present} exit={{ opacity: 0 }}>
    {/* Andrea, 10 Dec: the emulator's icon beside its name, as on the emulator's own page. */}
    <header className="aster-panel-heading"><h1><span className="emulator-profile-heading is-emulator">
      {preset && <EmulatorMark preset={preset} />}<span>{heading}</span></span></h1></header>
    {game && <p className="emulator-game-settings-note">{t("Settings for {game}. Every setting on this page applies only to this game.", { game: game.name })}</p>}
    {body}
  </motion.section>;
}
