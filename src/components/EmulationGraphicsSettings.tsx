import { AnimatePresence, motion, useIsPresent, useReducedMotion } from "motion/react";
import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { patchAster } from "../aster";
import { downloadWidescreenPatches, emulatedGameGraphics, emulatedGameSettings, saveEmulatedGameSettings, type SavedEmulatedGame, emulatorProfileGraphics, saveEmulatedGameGraphics, type EmulatedGameGraphics, type SavedEmulatorProfile } from "../emulator";
import { useScrollFocus } from "../hooks";
import { errorText, t } from "../i18n";
import { Layer, useInput } from "../input";
import { ease, screenEntryDuration } from "../motion";
import { commitSettings, toast, useStore } from "../store";
import type { AsterSettings, EmulationGraphicsPreferences, Game } from "../types";
import { ActionConfirmation } from "./ActionConfirmation";
import { AsterIcon } from "./AsterIcon";
import { AsterLoader } from "./AsterLoader";
import { EMULATION_AUDIO_LAYOUTS, EmulationAudio, type AudioChoice } from "./EmulationAudio";
import { DEFAULT_EMULATION_GRAPHICS, EMULATION_GRAPHICS_OPTIONS, EMULATION_GRAPHICS_PRESETS, EmulationGraphicsControls, EmulationGraphicsOption, withEmulationGraphicsPreset } from "./EmulationGraphicsControls";
import { EmulationEnhancements } from "./EmulationEnhancements";
import { EmulationPersonalize } from "./EmulationPersonalize";
import { PanelList, PanelRowButton } from "./PanelList";
import { PreferenceDropdown } from "./PreferenceDropdown";
import { useHints, type Hint } from "./Hints";
import { SetupScroll } from "./SetupScroll";
import { VolumeSlider } from "./VolumeSlider";
import { EmulatorNativeSettings } from "./EmulatorNativeSettings";
import "./emulation-graphics-settings.css";

const noProfiles: SavedEmulatorProfile[] = [];
type Preset = EmulationGraphicsPreferences["graphics"];
type PspTexture = NonNullable<SavedEmulatorProfile["pspTexture"]>;
const pspFilterChoices = [
  { id: "native", label: "Use PPSSPP settings" },
  { id: "1", label: "Automatic" },
  { id: "2", label: "Nearest neighbor" },
  { id: "3", label: "Linear" },
  { id: "4", label: "Automatic, highest quality" },
] as const;
const pcsx2FilterChoices = [
  { id: "native", label: "Use PCSX2 settings" },
  { id: "0", label: "Nearest neighbor" },
  { id: "1", label: "Forced bilinear" },
  { id: "2", label: "PS2 bilinear" },
  { id: "3", label: "Forced bilinear except sprites" },
] as const;
const duckstationFilterChoices = [
  { id: "native", label: "Use DuckStation settings" },
  { id: "Nearest", label: "Nearest neighbor" },
  { id: "BilinearBinAlpha", label: "Bilinear with sharp transparency" },
] as const;
type DuckStationFilter = NonNullable<SavedEmulatorProfile["duckstationTextureFilter"]>;
type TextureFilterChoice = typeof pspFilterChoices[number]["id"] | typeof pcsx2FilterChoices[number]["id"] | DuckStationFilter;

type EmbeddedEditor = { active: boolean; activate: () => void };
/** `withoutAudio`: Settings › Emulation shows the audio format as its own row (Andrea, 9 Dec), so its graphics page is graphics only. */
export function EmulationGraphicsSettings({ profileId, game, onClose, configure, embedded, withoutAudio }: {
  profileId?: string; game?: Game; onClose: () => void; configure?: () => void; embedded?: EmbeddedEditor; withoutAudio?: boolean;
}) {
  const aster = useStore(state => state.settings?.aster);
  const profile = aster?.emulatorProfiles?.find(candidate => candidate.id === profileId);
  const global = aster?.emulation ?? DEFAULT_EMULATION_GRAPHICS;
  const [draft, setDraft] = useState<EmulationGraphicsPreferences>(() => {
    const { graphics, widescreen, crt } = profile?.graphicsOverride ?? global;
    return { graphics, widescreen, crt };
  });
  const [loaded, setLoaded] = useState<{ id: string; settings: EmulatedGameGraphics }>();
  const [audio, setAudio] = useState<AudioChoice>(() => profileId
    ? profile?.audioLayoutOverride === null ? "native" : profile?.audioLayoutOverride ?? "inherit"
    : aster?.emulation?.audioLayout ?? "native");
  const [audioOpen, setAudioOpen] = useState(false);
  const [audioEdited, setAudioEdited] = useState(false);
  const [pspScale, setPspScale] = useState(() => {
    const scale = profile?.pspRenderScale;
    return typeof scale === "number" && Number.isInteger(scale) && scale >= 0 && scale <= 10 ? scale : undefined;
  });
  const [pspScaleEdited, setPspScaleEdited] = useState(false);
  const [pspTextureChanges, setPspTextureChanges] = useState<PspTexture>({});
  const [dolphinAnisotropy, setDolphinAnisotropy] = useState<{ value?: number }>();
  const [pcsx2Filter, setPcsx2Filter] = useState<{ value?: number }>();
  const [duckstationFilter, setDuckstationFilter] = useState<{ value?: DuckStationFilter }>();
  const [filterFocus, setFilterFocus] = useState<TextureFilterChoice>();
  const filterOpen = filterFocus !== undefined;
  const popupOpen = audioOpen || filterOpen;
  const [inherited, setInherited] = useState(!!game || !!profileId && !profile?.graphicsOverride);
  const [selected, select] = useState(game || profileId ? "inherit" : "preset:" + draft.graphics);
  const [saving, setSaving] = useState(false);
  const [customizing, setCustomizing] = useState(false);
  const [replacement, setReplacement] = useState<Preset>();
  const committing = useRef(false);
  // Leaving always saves (Andrea, 7 December): what the screen showed when it opened is kept to
  // tell whether there is anything to save, and a save that failed lets the next B leave anyway.
  const baseline = useRef(JSON.stringify([draft, inherited]));
  const saveFailed = useRef(false);
  const [issue, setIssue] = useState("");
  const frame = useRef<HTMLElement>(null);
  const viewport = useRef<HTMLDivElement>(null);
  const heading = useId();
  const helpId = useId();
  const tooltip = useRef<HTMLParagraphElement>(null);
  const present = useIsPresent();
  const reduced = useReducedMotion();
  const priority = Layer.modal + 1;
  const [texturesOpen, setTexturesOpen] = useState(false);
  const gameId = game?.id;
  // E4: «Starting disc» lived in the old emulation settings; it is here now, for games on more than one disc.
  const [discGame, setDiscGame] = useState<SavedEmulatedGame>();
  const [discOpen, setDiscOpen] = useState(false);
  useEffect(() => {
    if (!gameId) return;
    let live = true;
    void emulatedGameSettings(gameId).then((result) => { if (live) setDiscGame(result); }, () => {});
    return () => { live = false; };
  }, [gameId]);
  const discs = discGame?.discs ?? [];
  const disc = discs.length > 1 ? discs.find((item) => item.path === discGame?.romPath) : undefined;
  async function chooseDisc(path: string) {
    setDiscOpen(false);
    if (!gameId || !discGame || path === discGame.romPath) return;
    try {
      const games = await saveEmulatedGameSettings(gameId, { ...discGame, romPath: path });
      useStore.setState({ games });
      setDiscGame({ ...discGame, romPath: path });
      toast(t("Settings saved"), "good");
    } catch (error) { toast(errorText(error), "warn"); }
  }
  const interactive = present && !customizing && !replacement && !texturesOpen && !discOpen && (embedded?.active ?? true);
  const scopeId = gameId ?? profileId;
  const scoped = loaded && loaded.id === scopeId ? loaded.settings : undefined;
  const videoAvailable = !scopeId || scoped?.available === true;
  const audioLayouts = profileId ? scoped?.audioOptions ?? [] : EMULATION_AUDIO_LAYOUTS;
  const audioAvailable = !withoutAudio && !gameId && audioLayouts.length > 0;
  const available = videoAvailable || audioAvailable;
  const audioOnly = !videoAvailable && audioAvailable;
  const inheritedGraphics = scopeId ? scoped?.inherited : global;
  const loading = !!scopeId && !scoped && !issue;
  const canInherit = !!scopeId;
  const canCustomize = !scopeId && !!configure;
  const canSetPspScale = !!embedded && profile?.preset === "ppsspp" && videoAvailable;
  const canSetDolphinAnisotropy = !!embedded && profile?.preset === "dolphin" && videoAvailable;
  const canSetPcsx2Filter = !!embedded && profile?.preset === "pcsx2" && videoAvailable;
  const canSetDuckstationFilter = !!embedded && profile?.preset === "duckstation" && videoAvailable;
  const hasTextureFilter = canSetPspScale || canSetPcsx2Filter || canSetDuckstationFilter;
  const options = scoped?.options;
  const textures = { ...profile?.pspTexture, ...pspTextureChanges };
  const filterChoices = canSetDuckstationFilter ? duckstationFilterChoices : canSetPcsx2Filter ? pcsx2FilterChoices : pspFilterChoices;
  const filterValue = canSetDuckstationFilter
    ? duckstationFilter ? duckstationFilter.value : profile?.duckstationTextureFilter
    : canSetPcsx2Filter ? pcsx2Filter ? pcsx2Filter.value : profile?.pcsx2TextureFilter : textures.filter;
  const filterChoice = filterChoices.find(choice => choice.id === (typeof filterValue === "number" ? String(filterValue) : filterValue)) ?? filterChoices[0];
  const filter = filterChoice.id;
  const anisotropy = canSetDolphinAnisotropy
    ? dolphinAnisotropy ? dolphinAnisotropy.value : profile?.dolphinAnisotropy
    : textures.anisotropy;
  const hasAnisotropy = canSetPspScale || canSetDolphinAnisotropy;
  const anisotropyOffset = canSetDolphinAnisotropy ? 2 : 1;
  const anisotropyMax = 4 + anisotropyOffset;
  const anisotropyPosition = typeof anisotropy === "number" && Number.isInteger(anisotropy) && anisotropy >= 1 - anisotropyOffset && anisotropy <= 4
    ? anisotropy + anisotropyOffset : 0;

  function chooseFilter(id: TextureFilterChoice) {
    if (canSetDuckstationFilter) {
      setDuckstationFilter({ value: id === "Nearest" || id === "BilinearBinAlpha" ? id : undefined });
    } else {
      const value = id === "native" ? undefined : Number(id);
      if (canSetPcsx2Filter) setPcsx2Filter({ value });
      else setPspTextureChanges(changes => ({ ...changes, filter: value }));
    }
    setFilterFocus(undefined);
  }
  function changeAnisotropy(position: number) {
    const value = position === 0 ? undefined : position - anisotropyOffset;
    if (canSetDolphinAnisotropy) setDolphinAnisotropy({ value });
    else setPspTextureChanges(changes => ({ ...changes, anisotropy: value }));
  }

  useLayoutEffect(() => {
    if (!interactive) {
      setAudioOpen(false);
      setFilterFocus(undefined);
    }
  }, [interactive]);

  useEffect(() => {
    if (!scopeId) return;
    let active = true;
    const request = gameId ? emulatedGameGraphics(gameId) : emulatorProfileGraphics(scopeId);
    void request.then(result => {
      if (!active) return;
      const shown = result.preference ?? result.inherited ?? DEFAULT_EMULATION_GRAPHICS;
      baseline.current = JSON.stringify([shown, !result.preference]);
      setDraft(shown);
      setInherited(!result.preference);
      setLoaded({ id: scopeId, settings: result });
    }).catch(error => {
      if (active) setIssue(errorText(error));
    });
    return () => { active = false; };
  }, [gameId, scopeId]);

  function preset(id: Preset) {
    if (canCustomize && aster?.emulatorProfiles?.some(profile => profile.graphicsOverride !== undefined || profile.pspRenderScale !== undefined || profile.pspTexture !== undefined || profile.dolphinAnisotropy !== undefined || profile.pcsx2TextureFilter !== undefined || profile.duckstationTextureFilter !== undefined)) {
      setReplacement(id);
    } else {
      setDraft(value => withEmulationGraphicsPreset(value, id));
    }
  }
  const toggle = (id: "widescreen" | "crt") => setDraft(value => ({ ...value, [id]: !value[id] }));

  async function persist<T extends "emulation" | "emulatorProfiles">(field: T, next: AsterSettings[T], previous: AsterSettings[T]) {
    try {
      await patchAster({ [field]: next });
    } catch (error) {
      const settings = useStore.getState().settings;
      if (settings && settings.aster?.[field] === next) useStore.setState({ settings: { ...settings, aster: { ...settings.aster, [field]: previous } } });
      throw error;
    }
  }

  async function save(replaceProfilesWith?: Preset) {
    if (!present || !available || committing.current) return;
    committing.current = true;
    setIssue("");
    setSaving(true);
    try {
      const latest = useStore.getState().settings?.aster;
      if (gameId) {
        await saveEmulatedGameGraphics(gameId, inherited ? null : draft);
      } else if (profileId) {
        const checked = await emulatorProfileGraphics(profileId);
        if (videoAvailable && !checked.available) throw t("This profile uses the emulator's own graphics settings.");
        if (audioEdited && audio !== "inherit" && audio !== "native" && !checked.audioOptions?.includes(audio)) {
          throw t("Could not apply the emulator audio format");
        }
        await commitSettings(settings => {
          const profiles = settings.aster?.emulatorProfiles;
          if (!profiles?.some(profile => profile.id === profileId)) throw t("This emulator profile is no longer available.");
          const updated = profiles.map(profile => {
            if (profile.id !== profileId) return profile;
            const result = { ...profile };
            if (videoAvailable) {
              if (inherited) delete result.graphicsOverride;
              else result.graphicsOverride = draft;
            }
            if (canSetPspScale && pspScaleEdited) {
              if (pspScale === undefined) delete result.pspRenderScale;
              else result.pspRenderScale = pspScale;
            }
            if (canSetPspScale && Object.keys(pspTextureChanges).length) {
              const texture = { ...profile.pspTexture, ...pspTextureChanges };
              if (texture.filter === undefined && texture.anisotropy === undefined) delete result.pspTexture;
              else result.pspTexture = texture;
            }
            if (canSetDolphinAnisotropy && dolphinAnisotropy) {
              if (dolphinAnisotropy.value === undefined) delete result.dolphinAnisotropy;
              else result.dolphinAnisotropy = dolphinAnisotropy.value;
            }
            if (canSetPcsx2Filter && pcsx2Filter) {
              if (pcsx2Filter.value === undefined) delete result.pcsx2TextureFilter;
              else result.pcsx2TextureFilter = pcsx2Filter.value;
            }
            if (canSetDuckstationFilter && duckstationFilter) {
              if (duckstationFilter.value === undefined) delete result.duckstationTextureFilter;
              else result.duckstationTextureFilter = duckstationFilter.value;
            }
            if (audioEdited) {
              if (audio === "inherit") delete result.audioLayoutOverride;
              else result.audioLayoutOverride = audio === "native" ? null : audio;
            }
            return result;
          });
          return { ...settings, aster: { ...settings.aster, emulatorProfiles: updated } };
        });
      } else {
        if (replaceProfilesWith) {
          const preferences = withEmulationGraphicsPreset(draft, replaceProfilesWith);
          await commitSettings(settings => {
            const current = settings.aster;
            const profiles = current?.emulatorProfiles?.map(profile => {
              if (profile.graphicsOverride === undefined && profile.pspRenderScale === undefined && profile.pspTexture === undefined && profile.dolphinAnisotropy === undefined && profile.pcsx2TextureFilter === undefined && profile.duckstationTextureFilter === undefined) return profile;
              const next = { ...profile };
              delete next.graphicsOverride;
              delete next.pspRenderScale;
              delete next.pspTexture;
              delete next.dolphinAnisotropy;
              delete next.pcsx2TextureFilter;
              delete next.duckstationTextureFilter;
              return next;
            });
            const emulation = { ...current?.emulation, roots: current?.emulation?.roots ?? [], ...preferences };
            if (audioEdited) emulation.audioLayout = audio === "native" || audio === "inherit" ? undefined : audio;
            return { ...settings, aster: { ...current, emulation, emulatorProfiles: profiles } };
          });
        } else {
          const audioLayout = audioEdited ? audio === "native" || audio === "inherit" ? undefined : audio : latest?.emulation?.audioLayout;
          await persist("emulation", { ...latest?.emulation, roots: latest?.emulation?.roots ?? [], ...draft, audioLayout }, latest?.emulation);
        }
      }
      saveFailed.current = false;
      onClose();
    } catch (error) {
      saveFailed.current = true;
      setIssue(errorText(error));
    } finally {
      committing.current = false;
      setSaving(false);
    }
  }
  // A new choice after a failed save is worth another try on the way out.
  useEffect(() => { saveFailed.current = false; }, [draft, inherited, audio, pspScale, pspTextureChanges, dolphinAnisotropy, pcsx2Filter, duckstationFilter]);
  const edited = JSON.stringify([draft, inherited]) !== baseline.current || audioEdited || pspScaleEdited
    || Object.keys(pspTextureChanges).length > 0 || !!dolphinAnisotropy || !!pcsx2Filter || !!duckstationFilter;
  // Andrea (E5): under «Fill the screen (16:9)» the Widescreen Patch is downloaded and applied; it takes
  // effect only with 16:9 on (PCSX2 turns its patches on with the 16:9 switch).
  const widescreenPatchRow = !!game?.tags?.includes("pcsx2");
  const patchRunning = useRef(false);
  const downloadPatch = () => {
    if (patchRunning.current) return;
    patchRunning.current = true;
    toast(t("Downloading the Widescreen Patches"), "info", "installs");
    void downloadWidescreenPatches().then((report) => toast(t(report.updated
      ? "Widescreen Patches updated for PlayStation 2" : "The Widescreen Patches are already the newest"), "good"),
    (error) => toast(errorText(error), "warn")).finally(() => { patchRunning.current = false; });
  };
  function leave() {
    if (available && !loading && edited && !saveFailed.current) void save();
    else onClose();
  }

  const actions = available ? [
    ...(videoAvailable && canInherit ? [{ id: "inherit", run: () => setInherited(value => !value) }] : []),
    ...(!videoAvailable || inherited ? [] : [
      ...EMULATION_GRAPHICS_PRESETS.map(({ id }) => ({ id: "preset:" + id, run: () => preset(id) })),
      // Andrea, 10 Dec (E79): no «Customize» here: the same settings are in Settings › Emulators and ROMs.
      ...EMULATION_GRAPHICS_OPTIONS.filter(({ id }) => !options || options.includes(id)).flatMap(({ id }) => [
        { id, run: () => toggle(id) },
        ...(id === "widescreen" && widescreenPatchRow ? [{ id: "widescreen-patch", run: downloadPatch }] : []),
        ...(id === "crt" && game ? [{ id: "texture-pack", run: () => setTexturesOpen(true) }] : []),
      ]),
    ]),
    ...(canSetPspScale ? [
      { id: "psp-scale", run: () => frame.current?.querySelector<HTMLInputElement>('[data-emulation-focus="psp-scale"]')?.focus() },
    ] : []),
    ...(hasTextureFilter ? [{ id: "texture-filter", run: () => setFilterFocus(filter) }] : []),
    ...(hasAnisotropy ? [{ id: "anisotropy", run: () => frame.current?.querySelector<HTMLInputElement>('[data-emulation-focus="anisotropy"]')?.focus() }] : []),
    ...(audioAvailable ? [{ id: "audio-layout", run: () => setAudioOpen(true) }] : []),
    ...(disc ? [{ id: "starting-disc", run: () => setDiscOpen(true) }] : []),
    // Andrea, 9 Dec (request 132): no Save. Leaving with B saves what changed (leave()).
  ] : [];
  const index = Math.max(0, actions.findIndex(({ id }) => id === selected));
  const current = actions[index];
  const currentId = current?.id;
  const help = embedded && interactive && !popupOpen && currentId ? (
    EMULATION_GRAPHICS_PRESETS.find(({ id }) => "preset:" + id === currentId)?.detail ??
    ({
      inherit: "Follow the graphics preference shared by all emulator profiles.",
      widescreen: "Show the game in 16:9 when supported.",
      crt: "Recreate the look of a tube TV.",
      "audio-layout": "Choose how this emulator outputs sound.",
      "psp-scale": "Choose the internal resolution for this PSP profile.",
      "texture-filter": "Choose whether enlarged textures look sharp or smooth.",
      "anisotropy": "Keep textures sharp on surfaces seen at an angle.",
      "starting-disc": "The disc the game starts from.",
    } as Record<string, string>)[currentId]
  ) : undefined;
  const focus = (id: string) => ({
    "data-emulation-focus": id, tabIndex: currentId === id ? 0 : -1, onFocus: () => select(id),
    "aria-describedby": help && id === currentId ? helpId : undefined,
  });
  useLayoutEffect(() => {
    const panel = frame.current;
    const hint = tooltip.current;
    const control = panel?.querySelector<HTMLElement>('[data-emulation-focus="' + currentId + '"]');
    const anchor = control?.closest(".emulation-graphics-choice") ?? control;
    if (!hint || !panel || !anchor) return;
    const scroller = viewport.current;
    const place = () => {
      const row = anchor.getBoundingClientRect();
      const bounds = panel.getBoundingClientRect();
      const visible = scroller?.getBoundingClientRect();
      hint.style.right = (bounds.right - row.right) + "px";
      hint.style.top = (row.top - bounds.top) + "px";
      hint.style.maxWidth = (row.width * .6) + "px";
      hint.style.visibility = visible && (row.top < visible.top || row.bottom > visible.bottom) ? "hidden" : "visible";
    };
    place();
    const observer = new ResizeObserver(place);
    observer.observe(panel);
    observer.observe(anchor);
    scroller?.addEventListener("scroll", place, { passive: true });
    return () => { observer.disconnect(); scroller?.removeEventListener("scroll", place); };
  }, [currentId, help, audioOnly]);
  useLayoutEffect(() => {
    if (!interactive || saving || popupOpen) return;
    const target = currentId ? frame.current?.querySelector<HTMLElement>(`[data-emulation-focus="${currentId}"]`) : frame.current;
    target?.focus({ preventScroll: true });
  }, [currentId, interactive, saving, popupOpen]);
  useScrollFocus(viewport, currentId, { enabled: interactive && !saving && !popupOpen });
  function changePspScale(position: number) {
    setPspScaleEdited(true);
    setPspScale(position === 0 ? undefined : position - 1);
  }
  useInput((action, repeat) => {
    if (saving || committing.current) return "silent";
    if (filterFocus !== undefined) {
      if (action === "b" && !repeat) { setFilterFocus(undefined); return "silent"; }
      if (action === "a" && !repeat) { chooseFilter(filterFocus); return "silent"; }
      if (action === "up" || action === "down") {
        const index = filterChoices.findIndex(choice => choice.id === filterFocus);
        const next = filterChoices[index + (action === "up" ? -1 : 1)];
        return next ? setFilterFocus(next.id) : "edge";
      }
      return "silent";
    }
    if (currentId === "anisotropy" && (action === "left" || action === "right")) {
      const next = Math.max(0, Math.min(anisotropyMax, anisotropyPosition + (action === "left" ? -1 : 1)));
      return next === anisotropyPosition ? "edge" : changeAnisotropy(next);
    }
    if (currentId === "psp-scale" && (action === "left" || action === "right")) {
      const current = pspScale === undefined ? 0 : pspScale + 1;
      const next = Math.max(0, Math.min(11, current + (action === "left" ? -1 : 1)));
      return next === current ? "edge" : changePspScale(next);
    }
    if ((action === "b" || (embedded && action === "left")) && !repeat) return leave();
    if (action === "a" && !repeat) {
      if (currentId === "texture-filter" || currentId === "audio-layout") {
        current?.run();
        return "silent";
      }
      return current ? current.run() : "silent";
    }
    if (action === "up" || action === "down" || action === "left" || action === "right") {
      const next = actions[index + (action === "up" || action === "left" ? -1 : 1)];
      return next ? select(next.id) : "edge";
    }
    return "silent";
  }, priority, interactive && !audioOpen);
  const idleHints: Hint[] = saving ? [] : [["b", "Back"]];
  if (!saving && (currentId === "psp-scale" || currentId === "anisotropy")) idleHints.unshift(["dpad", "Adjust"]);
  else if (!saving && currentId) idleHints.unshift(["a", "Select"]);
  useHints(filterOpen ? [["b", "Back"], ["a", "Select"]] : idleHints, priority, interactive && !audioOpen);

  const scaleLabel = pspScale === undefined ? t("Use the selected preset") : pspScale === 0 ? t("Automatic") :
    pspScale + "× · " + (480 * pspScale) + "×" + (272 * pspScale);
  const sliderRow = (id: string) => "aster-row emulation-graphics-choice emulation-graphics-slider" +
    (interactive && currentId === id ? " is-focused" : "");
  const pspScaleControl = canSetPspScale && <li className={sliderRow("psp-scale")}>
    <strong>{t("Internal resolution")}</strong>
    <span aria-hidden="true">{scaleLabel}</span>
    <VolumeSlider {...focus("psp-scale")} label={t("Internal resolution")} aria-valuetext={scaleLabel}
      focused={interactive && currentId === "psp-scale"} disabled={saving} max={11}
      value={pspScale === undefined ? 0 : pspScale + 1} onChange={changePspScale} />
  </li>;
  const anisotropyLabel = anisotropyPosition === 0 ? t(canSetDolphinAnisotropy ? "Use the selected preset" : "Use PPSSPP settings")
    : anisotropyPosition === 1 ? t(canSetDolphinAnisotropy ? "Use the game's filtering" : "Disabled")
    : (2 ** (anisotropyPosition - anisotropyOffset)) + "×";
  const textureLabel = t(canSetDuckstationFilter ? "3D texture filtering" : "Texture filtering");
  const textureControl = hasTextureFilter && (
    <li className="emulation-graphics-choice emulation-audio-choice">
      <PreferenceDropdown id="texture-filter" label={textureLabel} selected={filter}
        options={filterChoices.map(choice => ({ id: choice.id, label: t(choice.label) }))}
        open={filterOpen && interactive} focused={currentId === "texture-filter"} optionFocus={filterFocus ?? filter}
        onOpen={() => setFilterFocus(filter)} onDismiss={() => setFilterFocus(undefined)}
        onFocusOption={id => setFilterFocus(id as TextureFilterChoice)} onSelect={id => chooseFilter(id as TextureFilterChoice)}
        trigger={attributes => <button type="button" className={"aster-row emulation-audio-control emulation-texture-control" + (currentId === "texture-filter" && !filterOpen ? " is-focused" : "")}
          {...attributes} {...focus("texture-filter")} tabIndex={filterOpen ? -1 : focus("texture-filter").tabIndex} disabled={saving}>
          <span className="emulation-graphics-choice-text"><strong>{textureLabel}</strong></span>
          <span className="emulation-audio-value">{t(filterChoice.label)}</span>
          <svg width="16" height="16" viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true">
            <path d="m5 7 5 5 5-5" />
          </svg>
        </button>} />
    </li>
  );
  const anisotropyControl = hasAnisotropy && (
    <li className={sliderRow("anisotropy")}>
      <strong>{t("Anisotropic filtering")}</strong>
      <span aria-hidden="true">{anisotropyLabel}</span>
      <VolumeSlider {...focus("anisotropy")} label={t("Anisotropic filtering")} aria-valuetext={anisotropyLabel}
        data-aster-navigation focused={interactive && currentId === "anisotropy"} disabled={saving}
        max={anisotropyMax} value={anisotropyPosition} onChange={changeAnisotropy} />
    </li>
  );
  const audioControl = audioAvailable ? <EmulationAudio value={audio} layouts={audioLayouts}
    focus={focus("audio-layout")} open={audioOpen && interactive} onOpen={() => setAudioOpen(true)} onClose={() => setAudioOpen(false)}
    choose={choice => { setAudio(choice); setAudioEdited(true); }} priority={priority + 1} profile={!!profileId} disabled={saving} /> : undefined;

  const discControl = disc && <li className="emulation-graphics-choice">
    <PanelRowButton className="emulation-customize-link" row={{ label: t("Starting disc"), detail: embedded ? undefined : t("The disc the game starts from."), value: t("Disc {n}", { n: disc.number }) }}
      leading={<AsterIcon name="diskDrive" />} focused={currentId === "starting-disc"} {...focus("starting-disc")} onClick={() => setDiscOpen(true)} />
  </li>;

  return <>
    <motion.section ref={frame} className={embedded ? "emulation-graphics-settings is-embedded" : "aster-modal emulation-graphics-settings"}
    role={embedded ? "region" : "dialog"} tabIndex={-1} aria-modal={embedded ? undefined : true}
    onPointerDownCapture={embedded?.activate} aria-labelledby={heading} inert={!present || customizing || texturesOpen || discOpen || replacement !== undefined} data-emulation-graphics-scope={gameId ? "game" : profileId ? "profile" : "global"}
    initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: reduced ? 0 : screenEntryDuration, ease }}>
    <header className="aster-panel-heading">
      <div><h1 id={heading}>{embedded ? profile?.name : t(gameId ? "Game graphics" : withoutAudio ? "Emulation graphics" : "Emulation graphics and audio")}</h1>
        {!embedded && (game || profile) && <p>{game?.name ?? profile?.name}</p>}
      </div>
    </header>
    {loading && <AsterLoader variant="block" delay={200} />}
    {!loading && !available && !issue && <p className="emulation-graphics-description">{t("This profile uses the emulator's own graphics settings.")}</p>}
    {videoAvailable && <>
      <p className="emulation-graphics-description">{t(gameId ? "These changes apply to this game." : profileId ? "Some options depend on the emulator." : "Set the visual quality of your emulators.")}</p>
      <EmulationGraphicsControls preferences={inherited ? inheritedGraphics ?? draft : draft} focus={focus} viewport={viewport} select={preset} toggle={toggle}
        supportedOptions={options}
        trailing={<>{pspScaleControl}{textureControl}{anisotropyControl}{audioControl}{discControl}</>}
        showPreview={!embedded && (!inherited || !!inheritedGraphics)}
        afterOption={(id) => id === "widescreen" && widescreenPatchRow ? <li className="emulation-graphics-choice">
            <PanelRowButton className="emulation-customize-link" row={{ label: t("Download and apply the Widescreen Patch"), detail: t("Used when Fill the screen (16:9) is on.") }}
              leading={<AsterIcon name="download" />} focused={currentId === "widescreen-patch"} {...focus("widescreen-patch")} onClick={downloadPatch} />
          </li>
          : id === "crt" && game ? <li className="emulation-graphics-choice">
            <PanelRowButton className="emulation-customize-link" row={{ label: t("Texture Pack"), detail: t("New textures made by fans for this game.") }}
              leading={<AsterIcon name="photo" />} focused={currentId === "texture-pack"} {...focus("texture-pack")} onClick={() => setTexturesOpen(true)} />
          </li> : null}

        disabled={saving || inherited} leading={canInherit ? <EmulationGraphicsOption focus={focus("inherit")}
          // Andrea (E7): «Use emulator graphics» read as if the Original/Sharp/Max choice were ignored.
          selected={inherited} name={gameId ? "Same as the other games" : "Use default graphics"}
          detail={gameId ? "Uses the Original, Sharp or Maximum choice made for this emulator. Turn it off to choose for this game only." : "Follow the graphics preference shared by all emulator profiles."}
          icon="graphicsCard" checkbox data-emulation-option="inherit" disabled={saving} onClick={() => setInherited(value => !value)} /> : undefined} />
    </>}
    {audioOnly && <div className="emulation-graphics-audio-page">
      <SetupScroll viewportRef={viewport} frameClassName="emulation-graphics-scroll" label={t("Emulation audio")}>
        <ul className="emulation-graphics-choices">{audioControl}</ul>
      </SetupScroll>
      <aside className="emulation-graphics-audio-context" aria-labelledby={helpId}>
        <AsterIcon name="audioOutput" />
        <p id={helpId}>{t("Choose how this emulator outputs sound.")}</p>
      </aside>
    </div>}
    {help && !audioOnly && <p ref={tooltip} id={helpId} role="tooltip" className="emulation-option-help">{t(help)}</p>}
    {issue && <p role="alert" className="emulation-graphics-error">{issue}</p>}
    {saving && <div className="setup-actions setup-emulation-actions emulation-graphics-settings-actions"><AsterLoader decorative /></div>}
    </motion.section>
    {replacement && <ActionConfirmation title={t("Replace custom graphics?")}
      description={t("This will overwrite the current custom graphics settings. Are you sure you want to proceed?")}
      confirmLabel={t("Yes")} cancelLabel={t("No")} showCancel priority={Layer.modal + 2}
      close={() => setReplacement(undefined)} confirm={() => { setReplacement(undefined); void save(replacement); }} />}
    {/* Andrea, 9 Dec (130): closing Personalizza cut to Settings, then this window faded back in. It
        stays drawn under Personalizza (which is opaque) and Personalizza fades out over it. */}
    <AnimatePresence>{customizing && configure && <EmulationPersonalize key="customize" profiles={aster?.emulatorProfiles ?? noProfiles} present={present}
      close={() => setCustomizing(false)} configure={configure}
      renderEditor={(id, active, activate, back) => <EmulatorNativeSettings key={id} id={id} onClose={back} embedded={{ active, activate }} />} />}</AnimatePresence>
    {/* Andrea (E6): the Texture Pack opens from here, over the graphics, and B comes back to them. */}
    {texturesOpen && game && <EmulationEnhancements game={game} texturesOnly onClose={() => setTexturesOpen(false)} />}
    {discOpen && disc && <PanelList title={t("Starting disc")} themedScroll onClose={() => setDiscOpen(false)} initialId={disc.path}
      rows={discs.map((item) => ({ id: item.path, label: t("Disc {n}", { n: item.number }),
        value: item.path === disc.path ? t("Selected") : undefined, run: () => void chooseDisc(item.path) }))} />}
  </>;
}
