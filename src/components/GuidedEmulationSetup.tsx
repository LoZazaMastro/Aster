import { useEffect, useRef, useState } from "react";
import { api } from "../api";
import {
  canInstallPortableEmulator, checkEmulatorBios, createEmulatorProfile, discoverEmulators, emulatorPresets, emuPath, folderOf,
  importEmulatorBios, importEmulatorRoms, installEmulator, openEmulatorSetup, scanEmulatorRoms, usePortableEmulatorDownload,
  retroArchCorePath, withRetroArchCore,
  type DiscoveredEmulator, type DiscoveredRomPlatform, type EmulatorBiosStatus, type SavedEmulatorProfile,
} from "../emulator";
import { emulationPathKey as pathKey, reviewedEmulationPaths } from "../emulationCatalog";
import { errorText, t } from "../i18n";
import { Layer } from "../input";
import { useStore } from "../store";
import { AsterLoader } from "./AsterLoader";
import { EmulationConsoleMark, hasEmulationConsoleWordmark } from "./EmulationConsoleMark";
import { EmulatorBiosRequirements, firmwareIssueLabel } from "./EmulatorBiosRequirements";
import { FolderPicker } from "./FolderPicker";
import { PanelList, type PanelRow, PanelRowAction } from "./PanelList";
import { SettingsContext } from "./SettingsContext";

type Props = {
  root?: string;
  platforms: DiscoveredRomPlatform[];
  emulators: DiscoveredEmulator[];
  biosSourceFolder?: string;
  persist: (update: (profiles: SavedEmulatorProfile[]) => SavedEmulatorProfile[]) => Promise<void>;
  onClose: () => void;
  onFinish?: (profileIds: string[]) => void;
  firstGame?: { path: string; name: string };
  /** The player already chose these consoles on the screen before: they arrive included. */
  chosen?: boolean;
  preparationWarning?: string;
  onSkip?: () => void;
  onChooseAnother?: () => void;
  onChooseAnotherConsole?: () => void;
  /** Andrea (172): the onboarding shows its own loading screen while the consoles are set up; this
   * component draws nothing until a console needs him, then says so through onAttention. */
  background?: boolean;
  onStep?: (label: string) => void;
  onAttention?: () => void;
};

type Stage = "pending" | "discover" | "install" | "firmware" | "save" | "scan" | "import" | "complete" | "failed";
type Job = {
  source: DiscoveredRomPlatform;
  profile: SavedEmulatorProfile;
  selected: boolean;
  stage: Stage;
  issue?: string;
  firmware?: EmulatorBiosStatus;
  firmwareAutomatic?: boolean;
  firmwareIssue?: string;
  added?: number;
};

const consoleNames: Record<string, string> = {
  gc: "GameCube", wii: "Wii", wiiu: "Wii U", "3ds": "Nintendo 3DS", switch: "Nintendo Switch", vita: "PlayStation Vita",
  ps1: "PlayStation", ps2: "PlayStation 2", ps3: "PlayStation 3",
  psp: "PlayStation Portable", gb: "Game Boy", gbc: "Game Boy Color", gba: "Game Boy Advance",
  nes: "NES", fds: "Famicom Disk System", snes: "Super Nintendo", n64: "Nintendo 64", nds: "Nintendo DS",
  dreamcast: "Dreamcast", xbox: "Xbox", xbox360: "Xbox 360", arcade: "Arcade",
  fbneo: "FinalBurn Neo", dos: "MS-DOS", scummvm: "ScummVM", "sega-cd": "SEGA CD",
  "master-system": "Master System", "mega-drive": "Mega Drive",
};
const fullscreenFlags: Record<string, string> = {
  pcsx2: "-fullscreen", ppsspp: "--fullscreen", mupen64plus: "--fullscreen", melonds: "--fullscreen",
  duckstation: "-fullscreen",
};
const stageLabel: Record<Stage, string> = {
  pending: "Ready", discover: "Detecting emulator…", install: "Installing emulator…", firmware: "Checking BIOS and firmware…", save: "Saving…",
  scan: "Scanning…", import: "Importing games…", complete: "Library updated", failed: "Setup needs attention",
};
const formatKey = (format: string) => format.trim().replace(/^\.+/, "").toLowerCase();
const upsert = (items: SavedEmulatorProfile[], profile: SavedEmulatorProfile) =>
  items.some((item) => item.id === profile.id)
    ? items.map((item) => item.id === profile.id ? { ...profile, graphicsOverride: item.graphicsOverride } : item)
    : [...items, profile];

function guidedCoreName(args: readonly string[]) {
  return retroArchCorePath(args)?.toLowerCase().split(/[\\/]/).at(-1);
}

function compatiblePresets(source: DiscoveredRomPlatform) {
  if (source.extensions.includes("zip")) {
    if (source.platform === "gba") return ["retroarch"];
    if (source.platform === "snes") return ["snes9x"];
  }
  const presets = source.platform === "snes" ? ["snes9x", "mesen"] : [source.preset];
  return source.retroarchExtensions?.some(ext => source.extensions.includes(ext)) && !presets.includes("retroarch")
    ? ["retroarch", ...presets] : presets;
}

function detectedFor(emulators: DiscoveredEmulator[], preset: string, platform: string) {
  return emulators.filter(candidate => candidate.preset === preset && (preset !== "retroarch" || candidate.cores?.[platform]));
}

function vitaAppFolder(source: DiscoveredRomPlatform) {
  const folder = pathKey(source.folder);
  return source.platform === "vita" && source.extensions.includes("bin") && folder.endsWith("\\ux0\\app") ? folder : undefined;
}

function detectedForSource(emulators: DiscoveredEmulator[], preset: string, source: DiscoveredRomPlatform) {
  const folder = vitaAppFolder(source);
  return detectedFor(emulators, preset, source.platform).filter(candidate =>
    !folder || (candidate.vitaApps && pathKey(candidate.vitaApps) === folder));
}

function initialJobs({ platforms, emulators, firstGame, chosen }: Props): Job[] {
  const preferences = useStore.getState().settings?.aster;
  const current = preferences?.emulatorProfiles ?? [];
  const reused = new Set<string>();
  const grouped = new Map<string, DiscoveredRomPlatform>();
  for (const original of platforms) {
    const paths = firstGame ? original.paths : reviewedEmulationPaths(original.paths, original.platform, preferences?.emulation);
    if (original.paths.length && !paths.length) continue;
    const source = paths === original.paths ? original : { ...original, paths, count: paths.length,
      extensions: [...new Set(paths.flatMap(path => /\.([a-z0-9]+)$/i.exec(path)?.[1]?.toLowerCase() ?? []))] };
    const key = source.platform + "|" + pathKey(source.folder);
    const previous = grouped.get(key);
    if (!previous) { grouped.set(key, source); continue; }
    const combined = [...new Set([...previous.paths, ...source.paths])];
    grouped.set(key, { ...previous, paths: combined, count: combined.length,
      extensions: [...new Set([...previous.extensions, ...source.extensions])] });
  }
  return [...grouped.values()].flatMap((source) => {

    const presets = compatiblePresets(source);
    const gbaArchive = source.platform === "gba" && source.extensions.includes("zip");
    const inFolder = current.filter((profile) => pathKey(profile.discoveredFolder ?? profile.folder ?? "") === pathKey(source.folder) &&
      presets.includes(profile.preset) && !reused.has(profile.id) &&
      (!gbaArchive || guidedCoreName(profile.arguments) === source.retroarchCore));
    const saved = inFolder.find((profile) => profile.platform === source.platform) ??
      inFolder.find((profile) => !profile.platform && profile.extensions.some(ext => source.extensions.includes(formatKey(ext))));
    const detectedN64 = source.platform === "n64" && detectedFor(emulators, source.preset, source.platform).length > 0;
    const preferred = !detectedN64 && presets.includes("retroarch") && source.extensions.length &&
      source.extensions.every(ext => source.retroarchExtensions?.includes(ext))
      ? "retroarch" : presets.includes(source.preset) ? source.preset : presets[0];
    const installed = [preferred, ...presets].find((id) => (id !== "retroarch" ||
      source.extensions.every(ext => source.retroarchExtensions?.includes(ext))) && detectedFor(emulators, id, source.platform).length > 0);
    const preset = emulatorPresets.find(({ id }) => id === (saved?.preset ?? installed ?? preferred));
    if (!preset) return [];
    if (saved) reused.add(saved.id);
    const candidates = detectedForSource(emulators, preset.id, source);
    const match = candidates.length === 1 ? candidates[0] : undefined;
    const base = saved ?? createEmulatorProfile(preset);
    return [{
      source,
      selected: !!firstGame || !!chosen,
      stage: "pending" as const,
      profile: {
        ...base, platform: saved ? saved.platform : source.platform,
        // A profile saved while the emulator was only prepared (Eden, Mednafen) has no place for the game:
        // it takes the preset's launch arguments, so its games start like every other console's.
        arguments: base.arguments.some((arg) => /\{rom(Name|Dir)?\}/.test(arg)) ? base.arguments : [...preset.arguments],
        discoveredFolder: base.discoveredFolder ?? source.folder, folder: base.folder ?? source.folder,
        executable: (vitaAppFolder(source) && !candidates.some(candidate => candidate.executable === base.executable)
          ? match?.executable : base.executable || match?.executable) ?? "",
      },
    }];
  });
}

function firmwareContext(profile: SavedEmulatorProfile, platform: string, sourceFolder?: string) {
  const core = profile.preset === "retroarch" ? retroArchCorePath(profile.arguments) : undefined;
  return { platform, core, sourceFolder,
    arguments: profile.preset === "retroarch" ? profile.arguments : undefined };
}

const firmwareMissing = (status?: EmulatorBiosStatus) =>
  status?.requirements.some(({ found, need }) => !found && need === "required") ?? false;

export function GuidedEmulationSetup(props: Props) {
  const portableDownload = usePortableEmulatorDownload();
  const { root, biosSourceFolder, onClose, onFinish, persist, firstGame, onSkip, onChooseAnother } = props;
  const [jobs, setJobs] = useState(() => initialJobs(props));
  const [emulators, setEmulators] = useState(props.emulators);
  const [active, setActive] = useState<number>();
  const [returnTo, setReturnTo] = useState<string>();
  const [picker, setPicker] = useState<"folder" | "executable" | "biosFile" | "biosSource">();
  const [summary, setSummary] = useState(false);
  const [busy, setBusy] = useState(false);
  const [checkingFirmware, setCheckingFirmware] = useState(false);
  const [importingFirmware, setImportingFirmware] = useState(false);
  const [firmwareAttempt, setFirmwareAttempt] = useState(0);
  const running = useRef(false);
  const configured = useRef(new Set<string>());
  const finish = () => onFinish ? onFinish([...configured.current]) : onClose();
  const firstStarted = useRef(false);
  const completedInstalls = useRef(new Set<string>());
  const update = (index: number, changes: Partial<Job>) =>
    setJobs((items) => items.map((job, i) => i === index ? { ...job, ...changes } : job));
  const titleOf = (job: Job) => t(consoleNames[job.source.platform] ?? job.source.platform);
  const presetOf = (id: string) => emulatorPresets.find((preset) => preset.id === id)!;
  const job = active === undefined ? undefined : jobs[active];
  const profile = job?.profile;
  const platform = job?.source.platform;

  useEffect(() => {
    if (active === undefined || !profile?.executable || !platform) {
      setCheckingFirmware(false);
      return;
    }
    let current = true;
    setCheckingFirmware(true);
    void checkEmulatorBios(profile.preset, profile.executable, profile.biosFolder, firmwareContext(profile, platform, biosSourceFolder))
      .then((firmware) => {
        if (!current) return;
        setJobs((items) => items.map((item, index) => {
          if (index !== active) return item;
          const previous = item.firmware?.importState;
          const importState = firmware.importState ??
            (previous === "pendingEmulator" && firmwareMissing(firmware) ? previous : undefined);
          return { ...item, firmware: { ...firmware, importState } };
        }));
      }, (error) => {
        if (current) setJobs((items) => items.map((item, index) => index === active ? { ...item, firmwareIssue: errorText(error) } : item));
      }).finally(() => { if (current) setCheckingFirmware(false); });
    return () => { current = false; };
  }, [active, profile, platform, biosSourceFolder, firmwareAttempt]);

  const importFirmware = async (index: number, sourcePath: string) => {
    const { profile, source } = jobs[index];
    setImportingFirmware(true);
    update(index, { firmwareIssue: undefined });
    try {
      const firmware = await importEmulatorBios(profile.preset, profile.executable, profile.biosFolder,
        sourcePath, firmwareContext(profile, source.platform, biosSourceFolder));
      update(index, { firmware, firmwareAutomatic: false });
    } catch (error) {
      update(index, { firmwareIssue: errorText(error) });
    } finally {
      setImportingFirmware(false);
    }
  };

  const prepareFirmware = async (index: number, profile: SavedEmulatorProfile, platform: string) => {
    const context = firmwareContext(profile, platform, biosSourceFolder);
    update(index, { firmwareIssue: undefined });
    try {
      let firmware = await checkEmulatorBios(profile.preset, profile.executable, profile.biosFolder, context);
      update(index, { firmware });
      if (firmware.sourceFolder && firmware.canImport && !firmware.firmwareViaEmulator &&
          firmware.requirements.some(({ found, sourceAvailable }) => !found && sourceAvailable)) {
        firmware = await importEmulatorBios(profile.preset, profile.executable, profile.biosFolder, firmware.sourceFolder, context);
        update(index, { firmware, firmwareAutomatic: true });
      }
    } catch (error) {
      update(index, { firmwareIssue: errorText(error) });
    }
  };

  const run = async (indices: number[]) => {
    if (running.current || !indices.length) return;
    running.current = true;
    setActive(undefined);
    setSummary(true);
    setBusy(true);
    let discovered = emulators;
    let needsReview = false;
    try {
      for (const index of indices) {
        const { source, profile } = jobs[index];
        let value = profile;
        const folder = firstGame ? source.folder : value.folder ?? source.folder;
        const status = (stage: Stage) => {
          update(index, { stage, issue: undefined });
          props.onStep?.(`${t(consoleNames[source.platform] ?? source.platform)} · ${t(stageLabel[stage])}`);
        };
        try {
          if (!value.executable) {
            status("discover");
            const detect = async () => {
              discovered = (await discoverEmulators(root)).emulators;
              setEmulators(discovered);
              return detectedForSource(discovered, value.preset, source);
            };
            let matches = await detect();
            if (!matches.length && !vitaAppFolder(source) && canInstallPortableEmulator(value.preset) && !completedInstalls.current.has(value.preset)) {
              status("install");
              await installEmulator(value.preset, true);
              completedInstalls.current.add(value.preset);
              status("discover");
              matches = await detect();
            }
            // Two copies of the same emulator (EmuDeck's and one installed apart) are not an error: the first found is used.
            if (!matches.length) throw t("Choose emulator executable");
            value = { ...value, executable: matches[0].executable };
            update(index, { profile: value });
          }
          if (!emuPath(value.executable, "exe")) throw t("Choose emulator executable");
          if (value.preset === "retroarch") {
            const configuredCore = retroArchCorePath(value.arguments);
            const gbaArchive = source.platform === "gba" && source.extensions.includes("zip");
            if (!configuredCore || (gbaArchive && guidedCoreName(value.arguments) !== source.retroarchCore)) {
              const candidate = detectedFor(discovered, value.preset, source.platform)
                .find(item => pathKey(item.executable) === pathKey(value.executable));
              let core = candidate?.cores?.[source.platform];
              if (!core && source.retroarchCore) {
                const listing = await api.listDir(`${folderOf(value.executable)}\\cores`, false, false, true).catch(() => undefined);
                core = listing?.entries.find(entry => entry.kind === "file" && entry.name.toLowerCase() === source.retroarchCore)?.path;
              }
              if (!core) throw t("This emulator needs an additional file for this console.");
              value = { ...value, extensions: source.retroarchExtensions ?? [], arguments: withRetroArchCore(value.arguments, core) };
              update(index, { profile: value });
            }
            if (gbaArchive && !value.extensions.map(formatKey).includes("zip")) {
              value = { ...value, extensions: [...value.extensions, "zip"] };
              update(index, { profile: value });
            }
          }

          status("scan");
          const originalFolder = pathKey(folder) === pathKey(source.folder);
          // A profile saved by an older Aster keeps the formats of then: DuckStation's had no .m3u, so 99 of
          // Andrea's 100 PS1 games were left out. The emulator's current formats are added to it.
          const presetFormats = emulatorPresets.find(({ id }) => id === value.preset)?.extensions ?? [];
          const added = presetFormats.filter((ext) => !value.extensions.map(formatKey).includes(formatKey(ext)));
          if (added.length && value.kind === "files") {
            value = { ...value, extensions: [...value.extensions, ...added] };
            update(index, { profile: value });
          }
          const formats = new Set(value.extensions.map(formatKey));
          const unsupported = originalFolder && value.kind === "files" ? source.paths.filter(path =>
            !formats.has(path.slice(path.lastIndexOf(".") + 1).toLowerCase())).length : 0;
          const unsupportedMessage = unsupported ? t("Unsupported game formats: {n}", { n: unsupported }) : undefined;
          needsReview ||= !!unsupportedMessage;
          const compatibleFormats = originalFolder && value.kind === "files" && source.extensions.length
            ? source.extensions.filter(ext => formats.has(ext)) : undefined;
          if (compatibleFormats?.length === 0) throw unsupportedMessage ?? t("No matching ROMs");
          const scanProfile = compatibleFormats ? { ...value, extensions: compatibleFormats } : value;
          let paths = firstGame ? [firstGame.path] : [];
          if (!firstGame && originalFolder && (value.preset === "eden" || value.preset === "vita3k")) {
            // These profiles validate the reviewed paths in the native importer. A second walk also
            // counts the thousands of unrelated files in unpacked games and can truncate the folder.
            paths = reviewedEmulationPaths(source.paths.filter(path =>
              formats.has(path.slice(path.lastIndexOf(".") + 1).toLowerCase())),
              source.platform, useStore.getState().settings?.aster?.emulation);
          } else if (!firstGame) {
            const result = await scanEmulatorRoms(folder, scanProfile);
            if (result.truncated) throw t("Choose a smaller folder to review all matches.");
            const originalPaths = new Set(source.paths.map(pathKey));
            const missing = new Set(result.missingParts);
            paths = result.roms.map(({ path }) => path)
              .filter((path) => !missing.has(path) && (!originalFolder || originalPaths.has(pathKey(path))));
            paths = reviewedEmulationPaths(paths, source.platform, useStore.getState().settings?.aster?.emulation);
          }
          if (!paths.length) throw unsupportedMessage ?? t("No matching ROMs");

          status("firmware");
          await prepareFirmware(index, value, source.platform);

          status("save");
          await persist((items) => upsert(items, onFinish ? { ...value, autoSystemFiles: true } : value));
          configured.current.add(value.id);
          status("import");
          const before = new Set(useStore.getState().games.map(({ id }) => id));
          const games = await importEmulatorRoms(folder, scanProfile, paths, !!firstGame);
          useStore.setState({ games });
          update(index, { stage: "complete", added: games.filter(({ id }) => !before.has(id)).length,
            issue: unsupportedMessage });
        } catch (error) {
          needsReview = true;
          update(index, { stage: "failed", profile: value, issue: errorText(error) });
        }
      }
    } finally {
      running.current = false;
      setBusy(false);
    }
    if (onFinish && !firstGame && !needsReview) finish();
    else if (needsReview) props.onAttention?.();
  };

  useEffect(() => {
    if (firstStarted.current) return;
    if (firstGame && jobs.length) {
      firstStarted.current = true;
      void run([0]);
    } else if (props.chosen) {
      // Andrea (172): the consoles were already chosen in the review, so there is nothing to confirm here.
      // Aster finds or downloads each emulator, checks its files and imports the games straight away;
      // the screen shows only that progress, and stays only for a console that needs him.
      firstStarted.current = true;
      const selected = jobs.flatMap((item, index) => item.selected ? [index] : []);
      if (selected.length) void run(selected);
      else finish();
    }
  }, [firstGame, jobs.length, props.chosen]);

  const firstResult = firstGame ? jobs[0] : undefined;
  const firstNeedsReview = firstResult && (firstResult.stage === "failed" || firstResult.issue ||
    firstResult.firmwareIssue || firmwareMissing(firstResult.firmware));
  let title = firstGame?.name ?? t(summary ? "Console setup results" : props.chosen ? "Configure emulators" : "Choose detected consoles");
  let rows: PanelRow[];
  if (job && active !== undefined) {
    title = titleOf(job);
    const index = active;
    const { profile, source, firmware } = job;
    const preset = presetOf(profile.preset);
    const compatible = compatiblePresets(source);
    const candidates = detectedFor(emulators, profile.preset, source.platform);
    const flag = fullscreenFlags[profile.preset];
    const fullscreen = flag && profile.arguments.includes(flag);
    const changeProfile = (next: Partial<SavedEmulatorProfile>) => {
      const changedExecutable = next.executable !== undefined && next.executable !== profile.executable;
      const value = { ...profile, ...next };
      if (changedExecutable && value.preset === "retroarch") {
        value.arguments = withRetroArchCore(value.arguments, "");
      }
      update(index, {
        profile: value,
        ...(changedExecutable || next.preset !== undefined
          ? { firmware: undefined, firmwareAutomatic: false, firmwareIssue: undefined } : {}),
      });
    };
    const firmwareBusy = checkingFirmware || importingFirmware;
    const hasFirmware = !!firmware && firmware.need !== "none";
    const optionalMelonFiles = profile.preset === "melonds" && firmware?.need === "optional";
    const needsFirmwareFiles = firmware?.requirements.some((file) => !file.found) || optionalMelonFiles;
    rows = [
      ...(!summary && !props.chosen ? [{ id: "selected", label: t("Remove from setup"), disabled: importingFirmware,
        run: () => { update(index, { selected: false }); setActive(undefined); } }] : []),
      ...(compatible.length > 1 ? [{
        id: "emulator", label: t("Associated emulator"), choice: {
          value: profile.preset,
          options: compatible.map((id) => ({ id, label: presetOf(id).name })),
          onSelect: (id: string) => {
            if (id === profile.preset) return;
            const template = createEmulatorProfile(presetOf(id));
            const matches = detectedFor(emulators, id, source.platform);
            changeProfile({ ...template, id: profile.id, executable: matches.length === 1 ? matches[0].executable : "" });
          },
        },
        disabled: importingFirmware,
      }] : []),
      { id: "executable", label: t("Emulator executable"), detail: profile.executable || preset.name,
        value: <PanelRowAction label={t(profile.executable ? "Browse" : "Choose")} />, disabled: importingFirmware,
        run: () => setPicker("executable") },
      ...candidates.filter(({ executable }) => executable !== profile.executable).map((candidate) => ({
        id: candidate.executable, label: t("Use this executable"), detail: candidate.executable, disabled: importingFirmware,
        run: () => changeProfile({ executable: candidate.executable }),
      })),
      ...(!profile.executable && preset.download ? [{ id: "download", label: t("Official download"), run: () => {
        void api.openUrl(preset.download!).catch((error) => update(index, { issue: errorText(error) }));
      } }] : []),
      ...(!firstGame ? [{ id: "folder", label: t("ROM folder"), detail: profile.folder, value: <PanelRowAction label={t("Browse")} />,
        disabled: importingFirmware, run: () => setPicker("folder") }] : []),
      ...(flag ? [{ id: "fullscreen", label: t("Full screen"), value: t(fullscreen ? "On" : "Off"), pressed: !!fullscreen,
        disabled: importingFirmware,
        run: () => changeProfile({ arguments: fullscreen ? profile.arguments.filter((arg) => arg !== flag) : [flag, ...profile.arguments] }) }] : []),
      ...(hasFirmware && firmware.canImport && needsFirmwareFiles ? [{
        id: "bios-file", label: t("Choose a BIOS or firmware file"), disabled: firmwareBusy, run: () => setPicker("biosFile"),
      }] : []),
      ...(hasFirmware && firmware.canImport && needsFirmwareFiles &&
        (!firmware.firmwareViaEmulator || profile.preset === "melonds") ? [{
        id: "bios-source", label: t("Choose the folder containing the files"), disabled: firmwareBusy, run: () => setPicker("biosSource"),
      }] : []),
      ...(hasFirmware && firmware.firmwareViaEmulator ? [{
        id: "bios-settings", label: t("Open emulator settings"), disabled: firmwareBusy,
        run: () => void openEmulatorSetup(profile.executable)
          .catch((error) => update(index, { firmwareIssue: errorText(error) })),
      }] : []),
      ...(hasFirmware || job.firmwareIssue ? [{
        id: "bios-check", label: t("Check BIOS and firmware again"), disabled: firmwareBusy,
        run: () => { update(index, { firmwareIssue: undefined }); setFirmwareAttempt((value) => value + 1); },
      }] : []),
      ...(summary && job.stage === "failed" ? [{ id: "retry", label: t("Retry"), disabled: importingFirmware, run: () => void run([index]) }] : []),
    ];
  } else if (summary && firstGame) {
    rows = busy ? [] : [
      ...(firstNeedsReview ? [{ id: "result:0", label: t("Review setup"),
        detail: firstResult?.issue || firstResult?.firmwareIssue || firmwareIssueLabel(firstResult?.firmware),
        run: () => { setReturnTo("result:0"); setActive(0); } }] : []),
      { id: "finish", label: t("Continue setup"), run: finish },
      ...(onChooseAnother ? [{ id: "another", label: t("Choose another ROM"), run: onChooseAnother }] : []),
    ];
  } else if (summary) {
    rows = [
      ...jobs.flatMap((item, index) => item.selected ? [{
        id: "result:" + index, label: firstGame?.name ?? titleOf(item), detail: item.issue || item.firmwareIssue ||
          (firmwareIssueLabel(item.firmware) ?? item.profile.folder),
        value: item.stage === "complete" ? t("{n} new games", { n: item.added ?? 0 }) : t(stageLabel[item.stage]),
        disabled: busy || (item.stage !== "failed" && !item.firmwareIssue && (!item.firmware || item.firmware.need === "none")),
        run: () => { setReturnTo("result:" + index); setActive(index); },
      }] : []),
      { id: "finish", label: t(onFinish ? "Continue setup" : "Done"), disabled: busy, run: finish },
      ...(onFinish ? [{ id: "another", label: t("Set up another console"), disabled: busy, run: props.onChooseAnotherConsole ?? onClose }] : []),
    ];
  } else if (firstGame) {
    rows = [];
  } else {
    const selected = jobs.flatMap((item, index) => item.selected ? [index] : []);
    rows = [
      { id: "run", label: t(props.chosen ? "Continue" : "Set up and import selected consoles"),
        disabled: (!selected.length && !props.chosen) || importingFirmware,
        value: props.chosen ? undefined : selected.length,
        run: () => selected.length ? void run(selected) : finish() },
      ...jobs.flatMap((item, index): PanelRow[] => [...(props.chosen ? [] : [{
        id: "console:" + index, label: titleOf(item),
        detail: item.profile.folder, value: item.selected ? t("Included") : <PanelRowAction label={t("Select")} />, pressed: item.selected,
        run: () => update(index, { selected: !item.selected }),
      }]), ...(item.selected ? [{
        id: "options:" + index, label: t("Configure {name}", { name: titleOf(item) }),
        detail: presetOf(item.profile.preset).name,
        value: pathKey(item.profile.folder ?? "") === pathKey(item.source.folder) ? t("{n} ROMs found", { n: item.source.count }) : undefined, run: () => { setReturnTo("options:" + index); setActive(index); },
      }] : [])]),
    ];
  }
  const back = () => {
    if (running.current) return;
    if (active !== undefined) setActive(undefined);
    else onClose();
  };
  const helpId = (row: PanelRow) => {
    const [id] = row.id.split(":");
    switch (id) {
      case "run": return "emu-guided";
      case "console":
      case "selected": return "emu-guided-select";
      case "options":
      case "emulator": return "emu-preset";
      case "result":
      case "retry": return "emu-guided-retry";
      case "folder": return "emu-rom-folder";
      case "bios-file":
      case "bios-source":
      case "bios-settings":
      case "bios-check": return "emu-bios";
      case "download": return "emu-install";
      case "fullscreen": return "emu-guided-fullscreen";
      case "finish":
      case "another": return "emu-next";
      default: return "emu-executable";
    }
  };

  if (props.background) return null;
  return <>
    <div className={firstGame ? "emulation-first-rom-guide" : undefined} inert={!!picker} aria-hidden={picker ? true : undefined}>
      <PanelList key={job ? "console:" + active : summary ? "summary" : "selection"} title={title} rows={rows}
        titleContent={job && hasEmulationConsoleWordmark(job.source.platform) ? <EmulationConsoleMark consoleId={job.source.platform} /> : undefined}
        context={firstGame && !job ? undefined : (row, choice) => <SettingsContext item={{ id: helpId(row), label: row.label,
          description: undefined }}
          choice={choice} />}
        active={!picker} inputPriority={portableDownload ? Layer.modal - .5 : undefined}
        initialId={job ? undefined : returnTo ?? (firstGame && summary ? firstNeedsReview ? "result:0" : "finish"
          : props.chosen || jobs.some((item) => item.selected) ? "run" : "console:0")}
        syncFocus themedScroll onClose={firstGame && busy ? undefined : back} onSkip={firstGame && !busy ? onSkip : undefined}>
        {!job && !summary && !firstGame && <p className="emulator-status">{t("Aster can install supported emulators and add the games in the selected ROM folders.")}</p>}
        {!job && props.preparationWarning && <p className="emulator-status is-error" role="status">{props.preparationWarning}</p>}
        {busy && <AsterLoader label={t(firstGame ? "Setting up the game" : "Setting up consoles…")} />}
        {!job && summary && !busy && firstResult?.stage === "complete" && <p className="emulator-status" role="status">
          {t(firstResult.added ? "Added to your library" : "Already in your library")}
        </p>}
        {job && checkingFirmware && <p className="emulator-status" role="status">{t("Checking BIOS and firmware…")}</p>}
        {job && importingFirmware && <p className="emulator-status" role="status">{t("Importing BIOS…")}</p>}
        {job?.firmware && job.firmware.need !== "none" &&
          <EmulatorBiosRequirements status={job.firmware} />}
        {job?.firmwareIssue && <p className="emulator-status is-error" role="alert">{job.firmwareIssue}</p>}
        {job?.issue && <p className="emulator-status is-error" role="alert">{job.issue}</p>}
      </PanelList>
    </div>
    {picker && job && active !== undefined && <FolderPicker mode={picker === "biosSource" ? "folder" : picker === "biosFile" ? "file" : picker} cancelDirect
      title={t(picker === "biosSource" ? "Choose the folder containing the files" : picker === "biosFile" ? "Choose a BIOS or firmware file"
        : picker === "folder" ? "Choose a ROM folder" : "Choose emulator executable")}
      fileExtension={picker === "biosFile" && job.profile.preset === "rpcs3" ? ".pup" : undefined}
      initial={picker === "biosFile" ? job.firmware?.sourceFolder ?? job.profile.folder
        : picker === "biosSource" ? job.firmware?.sourceFolder ?? job.profile.folder
        : picker === "folder" ? job.profile.folder : folderOf(job.profile.executable)}
      onDone={(path) => {
        if (path) {
          if (picker === "biosFile" || picker === "biosSource") void importFirmware(active, path);
          else {
            const profile = { ...job.profile, [picker]: path };
            if (picker === "executable" && path !== job.profile.executable && profile.preset === "retroarch") {
              profile.arguments = withRetroArchCore(profile.arguments, "");
            }
            update(active, { profile, ...(picker === "executable"
              ? { firmware: undefined, firmwareAutomatic: false, firmwareIssue: undefined } : {}) });
          }
        }
        setPicker(undefined);
      }} />}
  </>;
}
