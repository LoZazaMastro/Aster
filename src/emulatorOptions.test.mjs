import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { runInNewContext } from "node:vm";
import test from "node:test";

const read = file => readFileSync(new URL(file, import.meta.url), "utf8");

test("every native setting has an accessible section, core and default choice", () => {
  const view = read("./components/EmulatorNativeSettings.tsx");
  const groups = new Set([...view.slice(view.indexOf("const sections ="), view.indexOf("type NativeSetting")).matchAll(/\["([^"]+)"/g)].map(m => m[1]));
  const cores = new Set([...view.matchAll(/^\s*(\w+_libretro):/gm)].map(m => m[1]));
  const ids = new Set();
  for (const row of JSON.parse(read("../src-tauri/src/emulator-native-settings.json"))) {
    const key = [row.preset, row.file, row.section, row.key].join("|");
    assert.ok(!ids.has(key), key);
    ids.add(key);
    assert.ok(groups.has(row.group), key);
    if (row.core) assert.ok(cores.has(row.core), key);
    const choices = new Set(row.options.map(([value]) => value));
    assert.equal(choices.size, row.options.length, key);
    if (!row.folder) assert.ok(choices.has(row.fallback), key);
    if (row.aster !== undefined) assert.ok(choices.has(row.aster), key);
  }
  assert.ok(ids.size);
});

test("all built-in emulator profiles and selectable cores have native settings", () => {
  const rows = JSON.parse(read("../src-tauri/src/emulator-native-settings.json"));
  const source = read("./emulator.ts").split("export const emulatorPresets:")[1].split("\n];")[0];
  const presets = new Set([...source.matchAll(/\{ id: "([^"]+)", name:/g)].map(m => m[1]));
  presets.delete("custom");
  assert.deepEqual(new Set(rows.map(r => r.preset)), presets);
  const cores = [...read("./components/EmulatorNativeSettings.tsx").matchAll(/^\s*(\w+_libretro):/gm)].map(m => m[1]);
  assert.deepEqual(new Set(rows.flatMap(r => r.core ?? [])), new Set(cores));
});

test("standalone controls and the additional cores have localized, explained choices", () => {
  const labels = read("./locales/native-emulator.ts");
  const descriptions = read("./locales/native-setting-help.ts");
  const data = JSON.parse(read("../src-tauri/src/emulator-native-settings.json"));
  const standalone = new Set(["mame", "mednafen", "mgba", "mesen", "mupen64plus", "melonds", "snes9x"]);
  const cores = new Map([
    ["genesis_plus_gx_libretro", ["Genesis Plus GX", "genesis_plus_gx_cd_latency"]],
    ["scummvm_libretro", ["ScummVM", "scummvm_gamepad_cursor_speed"]],
    ["fbneo_libretro", ["FinalBurn Neo", "fbneo-hiscores"]],
    ["dosbox_pure_libretro", ["DOSBox-pure", "dosbox_pure_mouse_speed_factor"]],
  ]);
  for (const [core, [directory, key]] of cores) {
    const row = data.find(item => item.core === core && item.key === key);
    assert.equal(row?.file, "config/" + directory + "/" + directory + ".opt", key);
  }
  for (const row of data.filter(r => standalone.has(r.preset) || cores.has(r.core))) {
    const label = JSON.stringify(row.label) + ":";
    assert.ok(labels.includes(label), label);
    assert.ok(descriptions.includes(label), label);
  }
});

test("every xbased option has a control or a reason not to have one", () => {
  // The options xbased 1.4.4 documents in config_doc.c. Update the list with the version.
  const each = (name, ends) => ends.map(end => name + end);
  const offered = [
    "scale", "aspect", "upscale", "fxaa", "aniso", "smooth2d", "downsample", "crt", "bfi", "signal", "overscan",
    ...each("crop", ["l", "r", "t", "b"]), ...each("cal.", ["range", "bright", "contrast", "sat", "gamma"]),
    "fsrate", "vsync", "maxfps", "uncap", "fpscap", "shaders", "prebuild", "devtime", "loadram", "audio", "volume", "hrtf",
    "mutebg", "soundtracks", "lang", "pal60", "ram", "avpack", "hdde", "cache.clear", "arcregion", "online", "net",
    ...each("pad.p", [1, 2, 3, 4]), ...each("kind.p", [1, 2, 3, 4]),
    ...["l", "r"].flatMap(side => each("stick." + side, ["deadzone", "antidz", "range", "shape", "curve", "cp1", "cp2", "cp3", "cp4", "invert"])),
    "trigger.deadzone", "trigger.full", "press.amount", "rumble", "pad.dcpause", "pad.face", "mouse.stick", "mouse.sens",
    "gun.sight", "gun.aim", "voice", "mu",
    ...each("hkpad.", ["menu", "save", "load", "turbo", "turbotoggle", "pause", "shot", "fps", "arctest", "arcservice"]),
    "showfps", "ui.lang", "ui.fx", "ui.sounds", "ui.43", "ui.clock12", "pointer",
    // Flags of `video`. A game's file calls them widescreen, p720 and i1080.
    ...each("video#", ["10000", "20000", "40000"]),
  ];
  const left = {
    "debug.*": "For xbased's developers.",
    "fullscreen, ui.quit, ui.quitask, update.check": "Aster decides them: games run full screen, quitting returns to Aster, and Aster updates xbased.",
    "pad.bgignore": "Aster sets it at launch, so its own menu does not move the game.",
    "video, widescreen, p720, i1080": "Offered as separate flags.",
    "p480": "Every game starts from 720p.",
    "brightness, shaders.reset": "Leftovers of older versions that xbased looks after.",
    "map.custom, map.p#.*, mode.p#.*, whl.p#.*, wheel.*, sbc.p#.*, gun.p#.*, hk.*": "Buttons and keys are recorded by pressing them, in xbased's own menu.",
    "mod, cheat, xcheat": "Switched on in the game's Improvements.",
    "hdd, clock, tz": "The hard disk folder holds the saves; the clock follows Windows.",
    "dns, kai, lanpeers, lanport, lanbcast": "Network addresses that only a few setups need to type.",
    "gamedir, gamefile, covers, disc.copyto, ui.browse, ui.anim, ui.showhidden, ui.favfirst, ui.lastfirst, ui.arcadelast, ui.sort, ui.view, ui.rows": "They belong to xbased's own library, which Aster replaces.",
    "touch, touch.*, gpu.driver, android.*": "Android only.",
  };
  const documented = `debug.nocache debug.interpreters debug.asyncbuild debug.caps debug.quirks debug.gpu debug.gamma debug.visible debug.dsprec
    debug.audiostats fullscreen fsrate vsync maxfps aspect overscan crop* cal.range cal.* brightness showfps scale fxaa aniso upscale smooth2d
    downsample crt bfi signal shaders prebuild shaders.reset audio volume hrtf mutebg soundtracks pad.p# kind.p# map.custom map.p#.* mode.p#.*
    whl.p#.* wheel.*.deg wheel.* sbc.p#.* gun.p#.* stick.*deadzone stick.*antidz stick.*range stick.*shape stick.*curve stick.*cp# stick.*invert
    trigger.deadzone trigger.full press.amount rumble pad.dcpause pad.bgignore pad.face touch gpu.driver touch.opacity touch.vibrate
    android.refresh android.sustained touch.layout mouse.stick mouse.sens gun.sight gun.aim voice mu hk.* hkpad.* lang video widescreen p480 p720
    i1080 pal60 ram avpack devtime hdde hdd loadram cache.clear arcregion clock tz online uncap fpscap mod cheat xcheat ui.lang ui.anim ui.fx
    ui.43 ui.sounds ui.quit ui.quitask update.check ui.clock12 gamedir gamefile covers ui.showhidden ui.favfirst ui.lastfirst ui.arcadelast
    ui.sort ui.view ui.rows ui.browse disc.copyto pointer net dns kai lanpeers lanport lanbcast`.split(/\s+/);
  const rows = JSON.parse(read("../src-tauri/src/emulator-native-settings.json")).filter(row => row.preset === "xbased");
  assert.deepEqual(rows.map(row => row.key).sort(), [...offered].sort());
  const pattern = name => new RegExp("^" + name.replaceAll(".", "[.]").replaceAll("#", "[0-9]").replaceAll("*", ".+") + "$");
  const reasons = Object.keys(left).flatMap(names => names.split(", "));
  const open = documented.filter(name => !offered.some(key => pattern(name).test(key))
    && !reasons.some(reason => reason === name || pattern(reason).test(name)));
  assert.deepEqual(open, []);
});

test("every native setting is named, explained and translated in all languages", () => {
  const files = (folder, end) => readdirSync(new URL(folder, import.meta.url)).filter(name => name.endsWith(end));
  const catalogs = files("./locales/", ".ts").map(name => read("./locales/" + name)).join("\n");
  const extra = files("./locales/translations/", ".json").map(name => [name, JSON.parse(read("./locales/translations/" + name))]);
  assert.equal(extra.length, 22);
  const [help, helpStrings] = read("./locales/native-setting-help.ts").split("export const nativeSettingHelpStrings");
  const texts = new Map([...help.matchAll(/^ {2}("(?:[^"\\]|\\.)*"): ("(?:[^"\\]|\\.)*"),/gm)].map(match => [JSON.parse(match[1]), JSON.parse(match[2])]));
  const missing = new Set();
  const check = (text, source = catalogs) => {
    if (!source.includes(JSON.stringify(text) + ":") && !source.includes("\n  " + text + ":")) missing.add(text);
    for (const [name, strings] of extra) if (!strings[text]) missing.add(name + ": " + text);
  };
  const names = new Set(["BIOS", "ParaLLEl-RDP upscaling"]);
  const products = new Set(["FSR", "FidelityFX Super Resolution", "CRT Guest Advanced", "CRT Lottes", "CRT Geom", "RGB", "NTSC (Composite)",
    "NTSC (S-Video)", "PAL (Composite)", "RF", "HDTV (Component)", "S-Video", "SCART (RGB)", "Insignia", "System Link", "XLink Kai", "Xbox",
    "Nintendo", "Guide", "Touchpad", "Share", "xbased", "Windows"]);
  for (const row of JSON.parse(read("../src-tauri/src/emulator-native-settings.json"))) {
    if (!names.has(row.label)) check(row.label);
    const text = texts.get(row.label);
    if (text) check(text, helpStrings);
    else missing.add("no help: " + row.label);
    if (row.preset !== "xbased" || row.key === "ui.lang" || row.key === "lang") continue;
    for (const [, choice] of row.options) {
      const same = /^[−+]?\d[^a-z]*(px|fps|p|i)?$/i.test(choice) || /^[−+]?\d+ (Hz|MB|GB)$/.test(choice)
        || /^[−+]?[\d.]+ (Hz|MB|GB)$/.test(choice) || /^(Guide|Back) [+] |^(Paddle P|Misc )\d/.test(choice) || products.has(choice);
      if (!same) check(choice);
    }
  }
  assert.deepEqual([...missing], []);
});

test("native precision between slider steps is displayed at the nearest position", () => {
  const view = read("./components/EmulatorNativeSettings.tsx");
  const code = view.slice(view.indexOf("function sliderPosition("), view.indexOf("// Native option IDs"));
  const position = runInNewContext(stripTypeScriptTypes(code) + "\nsliderPosition");
  const data = JSON.parse(read("../src-tauri/src/emulator-native-settings.json"));
  for (const [preset, key, effective, text, step] of [
    ["mgba", "volume", "192", "75%", "75%"],
    ["melonds", "Volume", "200", "78%", "80%"],
    ["mesen", "AudioLatency", "51", "51 ms", "50 ms"],
    ["mednafen", "sound.volume", "117", "117%", "115%"],
  ]) {
    const row = data.find(item => item.preset === preset && item.key === key);
    const result = position({ ...row, effective });
    assert.equal(result.text, text);
    assert.equal(row.options[result.at][1], step);
  }
});

test("scales with values below zero are sliders and take the long steps", () => {
  const view = read("./components/EmulatorNativeSettings.tsx");
  const kind = view.slice(view.indexOf("export function controlKind("), view.indexOf("// Native sliders can contain")).replace("export ", "");
  const jump = view.slice(view.indexOf("function nativeSliderJump("), view.indexOf("export function EmulatorNativeSettings("));
  const sliderJump = (action, value, min, max) => Math.min(max, Math.max(min, value + (action === "lb" ? -10 : 10)));
  const page = runInNewContext(stripTypeScriptTypes(kind + jump.slice(0, jump.lastIndexOf("}") + 1)) + "\n({ controlKind, nativeSliderJump })", { sliderJump });
  const data = JSON.parse(read("../src-tauri/src/emulator-native-settings.json"));
  for (const [preset, key, from, to] of [["xbased", "cal.bright", "0", "-10"], ["xbased", "overscan", "10", "0"], ["xbased", "cal.gamma", "-50", "-50"]]) {
    const row = data.find(item => item.preset === preset && item.key === key);
    assert.equal(page.controlKind({ ...row, folder: false }), "slider", key);
    const at = page.nativeSliderJump(row.options, row.options.findIndex(([id]) => id === from), "lb");
    assert.equal(row.options[at][0], to, key);
  }
  assert.equal(page.controlKind({ ...data.find(item => item.key === "audio_volume"), folder: false }), "slider");
});

test("one regional Sega CD BIOS is enough and missing files have a distinct status", () => {
  const source = read("./components/EmulatorBiosRequirements.tsx");
  const functions = source.slice(source.indexOf("function regionalSegaCd"), source.indexOf("export function EmulatorBiosRequirements"));
  const issue = runInNewContext(stripTypeScriptTypes(functions.replace("export ", "")) + "\nfirmwareIssueLabel", { t: value => value });
  const requirements = ["Europe", "North America", "Japan"].map(region => ({
    label: "Sega CD BIOS (" + region + ")", found: false, need: "conditional", validation: "missing",
  }));
  const status = { need: "conditional", requirements };
  assert.equal(issue(status), "Choose a Sega CD BIOS for your game’s region");
  requirements[0].validation = "unresolved";
  assert.equal(issue(status), "BIOS or firmware to check");
  requirements[0].validation = "verified";
  requirements[0].found = true;
  assert.equal(issue(status), undefined);
  assert.equal(issue({ need: "conditional", requirements: [] }), undefined);
});

test("per-console browser clears setup and leaves text input in front", () => {
  const styles = read("./styles.css");
  const setup = Number(/\.setup \{[^}]*z-index:\s*(\d+)/.exec(styles)[1]);
  const prompt = Number(/\.aster-text-prompt \{[^}]*z-index:\s*(\d+)/.exec(styles)[1]);
  const picker = Number(/\.app:is\(\[data-shows~="setup-emulation"\], \[data-shows~="emulation-first-rom-guide"\]\) > \.folder-picker-dialog \{ z-index: (\d+)/.exec(read("./components/setup-emulation.css"))[1]);
  assert.ok(setup < picker && picker < prompt);
});

test("an idle game viewer hides the whole footer and disables both interactive groups", () => {
  const styles = read("./styles.css");
  const hints = read("./components/Hints.tsx");
  assert.ok(hints.includes("singleLine || tutorial ? undefined : top?.viewer"));
  assert.ok(hints.includes('inert={viewer === "idle" || undefined}'));
  const active = styles.split(".app > .hintbar[data-viewer] {")[1].split("}")[0];
  const idle = styles.split('.app > .hintbar[data-viewer="idle"] {')[1].split("}")[0];
  assert.match(active, /animation:\s*none/);
  assert.match(active, /transition:\s*opacity[^;]*visibility/);
  assert.match(idle, /opacity:\s*0/);
  assert.match(idle, /visibility:\s*hidden/);
  assert.match(idle, /pointer-events:\s*none/);
  assert.match(idle, /--hint-pointer:\s*none/);
  assert.match(read("./components/controller-hints.css"), /\.is-pressable \{ pointer-events: var\(--hint-pointer, auto\)/);
  assert.doesNotMatch(styles, /\.app:has\(\.viewer\[data-idle\]\) > \.hintbar/);
});
